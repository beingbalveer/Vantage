//! Application state and the root view. Layout metrics follow the React app's
//! Tailwind classes: 256px sidebar, 56px top bar, 1440px content cap,
//! 576px inspector, 448px modal.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    deferred, div, ease_out_quint, point, prelude::*, px, rgba, Animation, AnimationExt, App,
    BoxShadow, ClipboardItem, Context, FocusHandle, IntoElement, KeyDownEvent, MouseButton,
    PathPromptOptions, ScrollHandle, Window, WindowAppearance,
};

use crate::backend::details::RepoDetails;
use crate::backend::{
    Backend, BranchDeleteOutcome, CherryPickOutcome, CherryPickTarget, ConflictEntry, ConflictSide,
    TagDeleteOutcome,
};
use crate::model::{
    ChangedFile, CommitEntry, DiffContext, DiffOptions, DiffView, FileChangeStatus, NavSection,
    PreviewLine, RepoSyncState, Repository,
};
use crate::settings::{
    CheckoutDefault, DateFormat, DefaultView, Diagnostics, SettingsSection, SortOrder, ThemeChoice,
    UiSettings,
};
use crate::theme::{
    alpha, Theme, REPOGLANCE_FONT_MONO, REPOGLANCE_FONT_SANS, W_BOLD, W_MEDIUM, W_SEMIBOLD,
};
use crate::ui::{apply_field_key, FieldKey, FieldState, Txt};
use crate::update_check::{UpdateOutcome, UpdateState};
use crate::views::diff_search::{diff_scroll_offset, next_match_index};
use crate::views::diff_view::split_scroll_offset;
use vantage_core::git::identity::{GitIdentity, IdentityScope};
use vantage_core::git::lfs::LfsInfo;
use vantage_core::git::ops::PartialAction;
use vantage_core::git::patch::SelectedLine;
use vantage_core::git::refs::{DirtyAction, PullStrategy, RebaseOutcome, SquashMergePlan, TagInfo};
use vantage_core::git::worktrees::{
    remote_short_name, suggested_worktree_path, WorktreeBranchSource,
};
use vantage_core::persist::StateBackup;
use vantage_core::state::{CheckoutResult, OperationKind};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InspectorTab {
    Changes,
    Commits,
    Branches,
}

/// Which section the repository details drawer is focused on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum RepoDrawerMode {
    Changes,
    Branches,
    Worktrees,
}

/// The git network operation a repository is currently running.
///
/// One per repository at a time, so the row and the detail pane can show which
/// action is in flight instead of guessing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RepoOp {
    Fetch,
    Discard,
    Amend,
    Pull,
    Push,
    Commit,
    Undo,
    Branch,
    Checkout,
    Stash,
    Revert,
    Merge,
    Rewrite,
    Tag,
    Resolve,
    CherryPick,
    Continue,
    Abort,
    Rebase,
    SquashMerge,
    ForcePush,
    /// Continue/abort of an in-progress merge, rebase, cherry-pick or revert.
    Operation,
    Worktree,
    /// A line-level stage, unstage or discard.
    Lines,
    Submodules,
    Lfs,
    Recover,
}

impl RepoOp {
    /// Button label while this operation runs: "Fetching…", "Pulling…",
    /// "Pushing…", "Committing…".
    pub fn in_progress_label(self) -> &'static str {
        match self {
            Self::Fetch => "Fetching…",
            Self::Discard => "Discarding…",
            Self::Amend => "Amending…",
            Self::Branch => "Updating branch…",
            Self::Checkout => "Checking out…",
            Self::Stash => "Stashing…",
            Self::Revert => "Reverting…",
            Self::Merge => "Merging…",
            Self::Rewrite => "Rewriting history…",
            Self::Tag => "Updating tags…",
            Self::Resolve => "Resolving…",
            Self::CherryPick => "Cherry-picking…",
            Self::Continue => "Continuing…",
            Self::Abort => "Aborting…",
            Self::Rebase => "Rebasing…",
            Self::SquashMerge => "Squash merging…",
            Self::ForcePush => "Force pushing…",
            Self::Operation => "Finishing operation…",
            Self::Recover => "Recovering…",
            Self::Pull => "Pulling…",
            Self::Push => "Pushing…",
            Self::Commit => "Committing…",
            Self::Undo => "Undoing…",
            Self::Worktree => "Updating worktrees…",
            Self::Lines => "Updating lines…",
            Self::Submodules => "Updating submodules…",
            Self::Lfs => "Initializing LFS…",
        }
    }
}

/// Where the branch of a new worktree comes from, as chosen in the dialog.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WorktreeSourceMode {
    New,
    Local,
    Remote,
}

impl WorktreeSourceMode {
    pub const ALL: [Self; 3] = [Self::New, Self::Local, Self::Remote];

    pub fn label(self) -> &'static str {
        match self {
            Self::New => "New branch",
            Self::Local => "Local branch",
            Self::Remote => "Remote branch",
        }
    }

    fn branch_placeholder(self) -> &'static str {
        match self {
            Self::New => "feature/my-change",
            Self::Local => "main",
            Self::Remote => "origin/feature",
        }
    }
}

/// Side effect to run on the UI thread once an operation succeeds, with the
/// value the operation produced (a commit's short SHA, or `()` for the rest).
type SuccessHook<T> = Box<dyn FnOnce(&mut VantageApp, T, &mut Context<VantageApp>)>;

/// Callback run on the UI thread when a repository operation fails.
type ErrorHook = Box<dyn FnOnce(&mut VantageApp, &anyhow::Error) + 'static>;

/// The git call a branch prompt runs once the user submits a name.
type BranchAction = Box<dyn FnOnce(&Backend, &str) -> anyhow::Result<()> + Send>;

/// What a finished repository operation says, and what it cleans up.
///
/// Grouping these keeps [`VantageApp::run_repo_op`] down to the arguments that
/// differ per call site.
pub struct RepoOpReport<T = ()> {
    ok_message: RepoOpMessage<T>,
    fail_message: String,
    on_success: Option<SuccessHook<T>>,
    /// Push the repository afterwards when it tracks an upstream. Set by the
    /// commit composer's per-repository auto-push option.
    auto_push: bool,
    on_error: Option<ErrorHook>,
    /// When a dirty-tree failure should offer to stash and retry this action.
    stash_retry: Option<StashOperation>,
}

/// The success toast of an operation: fixed, or derived from what it returned
/// (a rebase that paused on conflicts must not claim it finished).
enum RepoOpMessage<T> {
    Fixed(String),
    FromResult(Box<dyn FnOnce(&T) -> String>),
}

impl<T> RepoOpReport<T> {
    pub fn new(ok_message: String, fail_message: String) -> Self {
        Self {
            ok_message: RepoOpMessage::Fixed(ok_message),
            fail_message,
            on_success: None,
            auto_push: false,
            on_error: None,
            stash_retry: None,
        }
    }

    /// Replace the success toast with one computed from the operation's result.
    pub fn ok_message_with(mut self, message: impl FnOnce(&T) -> String + 'static) -> Self {
        self.ok_message = RepoOpMessage::FromResult(Box::new(message));
        self
    }

    /// Run `hook` on the UI thread when the operation returns successfully.
    pub fn on_success(
        mut self,
        hook: impl FnOnce(&mut VantageApp, T, &mut Context<VantageApp>) + 'static,
    ) -> Self {
        self.on_success = Some(Box::new(hook));
        self
    }

    /// Push this repository after the operation succeeds, when the branch
    /// tracks an upstream. A branch without one is left alone: publishing it
    /// stays an explicit action.
    pub fn auto_push(mut self, on: bool) -> Self {
        self.auto_push = on;
        self
    }
    /// Run `hook` on the UI thread when the operation fails, before the error
    /// toast is shown. Used to turn a hook rejection into an explicit retry
    /// confirmation.
    pub fn on_error(
        mut self,
        hook: impl FnOnce(&mut VantageApp, &anyhow::Error) + 'static,
    ) -> Self {
        self.on_error = Some(Box::new(hook));
        self
    }

    /// Offer "Stash changes and continue" when Git refuses this operation
    /// because the working tree is dirty.
    pub fn stash_retry(mut self, operation: StashOperation) -> Self {
        self.stash_retry = Some(operation);
        self
    }
}

/// A commit/amend request captured when the user submits the composer.
///
/// It survives a hook rejection so the bypass confirmation retries exactly the
/// same commit, even if the composer or selection changes while the dialog is
/// open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitRequest {
    pub repo_id: String,
    pub repo_name: String,
    pub paths: Vec<String>,
    pub summary: String,
    pub body: String,
    pub amending: bool,
    pub target: CommitTarget,
    pub co_authors: Vec<String>,
    pub trailers: Vec<String>,
    pub allow_empty: bool,
}

/// An operation that was stopped by a dirty working tree and can be retried
/// after stashing. Every variant maps to an operation the app actually runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StashOperation {
    #[allow(dead_code)]
    Checkout {
        branch: String,
    },
    #[allow(dead_code)]
    CreateBranch {
        name: String,
        base: String,
    },
    Pull {
        strategy: vantage_core::git::refs::PullStrategy,
    },
    Merge {
        target: String,
    },
    UpdateFromDefault,
    Reset {
        sha: String,
    },
    Revert {
        sha: String,
    },
}

impl StashOperation {
    pub fn label(&self) -> String {
        match self {
            Self::Checkout { branch } => format!("checkout {branch}"),
            Self::CreateBranch { name, .. } => format!("create branch {name}"),
            Self::Pull { .. } => "pull".to_string(),
            Self::Merge { target } => format!("merge {target}"),
            Self::UpdateFromDefault => "update from the default branch".to_string(),
            Self::Reset { sha } => format!("reset to {sha}"),
            Self::Revert { sha } => format!("revert {sha}"),
        }
    }

    fn prompt_title(&self) -> String {
        match self {
            Self::Checkout { branch } => format!("Stash changes and check out {branch}?"),
            Self::CreateBranch { name, .. } => format!("Stash changes and create {name}?"),
            Self::Pull { .. } => "Stash changes and pull?".to_string(),
            Self::Merge { target } => format!("Stash changes and merge {target}?"),
            Self::UpdateFromDefault => {
                "Stash changes and update from the default branch?".to_string()
            }
            Self::Reset { sha } => format!("Stash changes and reset to {sha}?"),
            Self::Revert { sha } => format!("Stash changes and revert {sha}?"),
        }
    }
}

/// Pull the typed [`vantage_core::AppError`] out of an `anyhow` chain.
fn find_app_error(error: &anyhow::Error) -> Option<&vantage_core::AppError> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<vantage_core::AppError>())
}

/// Render a failed operation for a toast: a clear "Hook failed" title with the
/// hook output, or the operation's message plus Git's stderr when it adds
/// detail the message does not already carry.
fn format_failure_message(prefix: &str, error: &anyhow::Error) -> String {
    let Some(app_error) = find_app_error(error) else {
        return format!("{prefix}: {error}");
    };
    let message = app_error.message.trim();
    let stderr = app_error
        .stderr
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if app_error.is_hook_failure() {
        let output = stderr.unwrap_or(message);
        return format!("Hook failed: {prefix}\n\n{output}");
    }
    match stderr {
        Some(output) if !message.contains(output) && !output.contains(message) => {
            format!("{prefix}: {message}\n\n{output}")
        }
        _ => format!("{prefix}: {message}"),
    }
}

/// Turn raw Git/backend error text into a short, user-readable message.
fn friendly_git_error(raw: &str) -> String {
    let cleaned = raw.replace('\r', "");
    let lower = cleaned.to_lowercase();
    if lower.contains("repository not found")
        || (lower.contains("repository") && lower.contains("not found"))
    {
        return "Repository not found. Check the remote URL or your access permissions."
            .to_string();
    }
    if lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("could not read password")
        || lower.contains("permission denied")
        || lower.contains("access denied")
        || lower.contains("support for password authentication was removed")
    {
        return "Git needs credentials. Run `git fetch` in a terminal once to sign in.".to_string();
    }
    if lower.contains("could not resolve host")
        || lower.contains("network is unreachable")
        || lower.contains("failed to connect")
        || lower.contains("connection timed out")
    {
        return "Could not reach the remote. Check your network connection.".to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    for line in cleaned.lines() {
        let mut line = line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            if let Some((_, after)) = rest.split_once("]: ") {
                line = after.trim();
            }
        }
        for prefix in ["remote:", "fatal:", "error:"] {
            if let Some(rest) = line.strip_prefix(prefix) {
                line = rest.trim();
            }
        }
        if line.is_empty() || parts.iter().any(|existing| existing == line) {
            continue;
        }
        parts.push(line.to_string());
    }
    if parts.is_empty() {
        "The fetch failed.".to_string()
    } else {
        parts.join(" ")
    }
}

/// How long a plain success toast stays up.
/// Subtle fade/slide used by popup menus and toasts.
const OVERLAY_ANIM_MS: u64 = if cfg!(test) { 1 } else { 150 };

fn anim_delta(delta: f32) -> f32 {
    if cfg!(test) {
        1.0
    } else {
        delta
    }
}

const TOAST_INFO_DURATION: Duration = Duration::from_millis(2600);
/// A short, single-line failure still clears itself, just not as quickly.
const TOAST_ERROR_DURATION: Duration = Duration::from_millis(6000);
/// A toast never grows wider than this, even on a large window.
const TOAST_MAX_WIDTH: f32 = 460.0;
/// Space between the toast and the window edge (also used for the fit test).
const TOAST_EDGE_MARGIN: f32 = 20.0;
/// Characters and lines shown in the compact toast before "Details" appears.
const TOAST_PREVIEW_CHARS: usize = 240;
const TOAST_PREVIEW_LINES: usize = 3;
/// Above this many worktrees the Branches tab shows a filter field.
const WORKTREE_FILTER_THRESHOLD: usize = 6;

/// What a toast is reporting. Errors stay longer, carry a copy action, and can
/// open a scrollable details dialog when Git's output is long.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Error,
}

/// A message shown at the bottom-right of the window.
#[derive(Clone, Debug)]
pub struct Toast {
    pub message: String,
    pub kind: ToastKind,
}

impl Toast {
    pub fn new(message: impl Into<String>, kind: ToastKind) -> Self {
        Self {
            message: message.into(),
            kind,
        }
    }

    pub fn info(message: impl Into<String>) -> Self {
        Self::new(message, ToastKind::Info)
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self::new(message, ToastKind::Error)
    }

    /// True when the full message needs more room than the toast should take.
    pub fn is_detailed(&self) -> bool {
        toast_needs_details(&self.message)
    }

    /// The compact form rendered in the toast; the full text stays in `message`.
    pub fn preview(&self) -> String {
        toast_preview(&self.message)
    }

    /// Copy always uses the full message, never the shortened preview.
    pub fn copy_text(&self) -> &str {
        &self.message
    }

    /// `None` means the toast stays until the user dismisses it.
    ///
    /// Multi-line and long failures are sticky: Git's stderr is the useful part
    /// of a failed operation and must not disappear after a couple of seconds.
    pub fn auto_hide_after(&self) -> Option<Duration> {
        if self.is_detailed() || self.message.trim_end().contains('\n') {
            return None;
        }
        match self.kind {
            ToastKind::Info => Some(TOAST_INFO_DURATION),
            ToastKind::Error => Some(TOAST_ERROR_DURATION),
        }
    }
}

/// The commit composer for one repository: the message, the optional body and
/// the amend mode with the tip it is allowed to rewrite.
#[derive(Clone, Default)]
pub struct ComposerState {
    pub message: FieldState,
    pub body: FieldState,
    /// Validated `Name <email>` co-author entries for this commit.
    pub co_authors: Vec<String>,
    /// The entry being typed before it is added to the list.
    pub co_author_input: FieldState,
    /// Why the last co-author entry was refused, shown under the field.
    pub co_author_error: Option<String>,
    /// Append a `Signed-off-by` trailer from the resolved identity.
    pub sign_off: bool,
    /// Create a commit even when no file is selected.
    pub allow_empty: bool,
    /// The next commit rewrites the tip instead of creating a new one.
    pub amending: bool,
    /// The tip captured when amend mode started; cleared with the mode.
    pub base_tip: Option<String>,
}

impl ComposerState {
    fn clear(&mut self) {
        self.message.clear();
        self.body.clear();
        self.co_authors.clear();
        self.co_author_input.clear();
        self.co_author_error = None;
        self.sign_off = false;
        self.allow_empty = false;
        self.cancel_amend();
    }

    /// Whether anything was typed that deserves to survive a repository
    /// switch as a draft.
    fn has_content(&self) -> bool {
        !self.message.value.is_empty() || !self.body.value.is_empty() || !self.co_authors.is_empty()
    }

    /// Amend mode belongs to the repository it started in and never moves.
    fn cancel_amend(&mut self) {
        self.amending = false;
        self.base_tip = None;
    }

    /// The repository and tip the next commit may write.
    fn commit_target(&self, repo: &Repository) -> CommitTarget {
        let row_tip = repo.recent_commits.first().map(|commit| commit.sha.clone());
        CommitTarget {
            repo_id: repo.id.clone(),
            expected_head: if self.amending {
                self.base_tip.clone().or(row_tip)
            } else {
                row_tip
            },
        }
    }
}

/// The active composer plus one unfinished draft per repository the user
/// typed into. The composer belongs to the selected repository, so a message
/// written for one repository can never be submitted for another.
#[derive(Default)]
pub struct ComposerStore {
    active_repo: Option<String>,
    active: ComposerState,
    drafts: std::collections::HashMap<String, ComposerState>,
}

impl ComposerStore {
    pub fn active(&self) -> &ComposerState {
        &self.active
    }

    pub fn active_mut(&mut self) -> &mut ComposerState {
        &mut self.active
    }

    /// Make `repo_id`'s composer active, saving the previous one as a draft.
    /// Amend mode is deliberately dropped instead of travelling with the
    /// selection.
    pub fn switch_to(&mut self, repo_id: &str) {
        if self.active_repo.as_deref() == Some(repo_id) {
            return;
        }
        self.leave();
        let mut composer = self.drafts.remove(repo_id).unwrap_or_default();
        composer.cancel_amend();
        self.active = composer;
        self.active_repo = Some(repo_id.to_string());
    }

    /// Put the active composer back into its draft slot and clear the pane.
    pub fn leave(&mut self) {
        let Some(repo_id) = self.active_repo.take() else {
            self.active = ComposerState::default();
            return;
        };
        let mut composer = std::mem::take(&mut self.active);
        composer.cancel_amend();
        if !composer.has_content() {
            self.drafts.remove(&repo_id);
        } else {
            self.drafts.insert(repo_id, composer);
        }
    }

    /// Spend only one repository's draft after its commit or amend succeeds.
    pub fn clear_for(&mut self, repo_id: &str) {
        self.drafts.remove(repo_id);
        if self.active_repo.as_deref() == Some(repo_id) {
            self.active.clear();
        }
    }

    /// Forget a repository that was removed from the workspace.
    pub fn forget(&mut self, repo_id: &str) {
        self.drafts.remove(repo_id);
        if self.active_repo.as_deref() == Some(repo_id) {
            self.active_repo = None;
            self.active = ComposerState::default();
        }
    }
}

/// The repository and tip a commit or amend was started against. The job
/// compares both with the world when it runs, so a queued write cannot land on
/// a repository or HEAD the user did not choose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitTarget {
    pub repo_id: String,
    pub expected_head: Option<String>,
}

impl CommitTarget {
    /// `Some(message)` when the job must not write: it was queued for another
    /// repository, or HEAD moved before the operation ran.
    fn refusal(&self, repo_id: &str, current_head: Option<&str>) -> Option<String> {
        if self.repo_id != repo_id {
            return Some(
                "The commit was started for a different repository. Refresh and try again."
                    .to_string(),
            );
        }
        if !same_tip(self.expected_head.as_deref(), current_head) {
            return Some(
                "The repository moved to a different commit while the commit was starting. \
                 Refresh and try again."
                    .to_string(),
            );
        }
        None
    }
}

/// Compare the tip captured from a row with git's current HEAD. Rows carry an
/// abbreviated SHA, so a prefix match in either direction counts.
fn same_tip(expected: Option<&str>, current: Option<&str>) -> bool {
    match (expected, current) {
        (None, None) => true,
        (Some(expected), Some(current)) => {
            !expected.is_empty()
                && !current.is_empty()
                && (current.starts_with(expected) || expected.starts_with(current))
        }
        _ => false,
    }
}

/// A detailed toast shows a bounded preview; its copy action and dialog keep
/// the complete text.
fn toast_needs_details(message: &str) -> bool {
    let message = message.trim_end();
    message.chars().count() > TOAST_PREVIEW_CHARS || message.lines().count() > TOAST_PREVIEW_LINES
}

/// Cap a message at [`TOAST_PREVIEW_LINES`] and [`TOAST_PREVIEW_CHARS`],
/// marking the cut with an ellipsis. The full string is never modified.
fn toast_preview(message: &str) -> String {
    let message = message.trim_end();
    if !toast_needs_details(message) {
        return message.to_string();
    }

    let mut preview = message
        .lines()
        .take(TOAST_PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n");

    // Keep one character of the budget for the ellipsis, so the preview itself
    // also stays inside `TOAST_PREVIEW_CHARS`.
    let mut chars = preview.chars();
    let head: String = chars.by_ref().take(TOAST_PREVIEW_CHARS - 1).collect();
    if chars.next().is_some() {
        preview = format!("{head}…");
    } else {
        preview.push_str("\n…");
    }
    preview
}

/// Width available to the toast, leaving the same margin on both sides so it
/// still fits at the 1040 px minimum window size.
fn toast_max_width(window_width: f32) -> f32 {
    (window_width - TOAST_EDGE_MARGIN * 2.0).clamp(0.0, TOAST_MAX_WIDTH)
}

/// A compact text action inside the toast, styled as a ghost chip on the dark
/// toast surface.
fn toast_action(theme: &Theme, label: &'static str) -> gpui::Div {
    let t = theme.repoglance;
    div()
        .flex()
        .items_center()
        .justify_center()
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(12.0))
        .font_weight(W_MEDIUM)
        .text_color(t.toast_fg)
        .hover(|s| s.bg(rgba(0xffffff14)))
        .child(label)
}

// ---- overlay design tokens ----------------------------------------------

/// Modal card corner radius, matching the RepoGlance v2 window chrome.
const OVERLAY_CARD_RADIUS: f32 = 13.0;
/// Menus, popovers and the toast card radius.
const OVERLAY_PANEL_RADIUS: f32 = 10.0;
/// Inline notices, progress boxes and detail surfaces inside overlays.
const OVERLAY_BOX_RADIUS: f32 = 10.0;
/// Hoverable menu/list row radius.
const OVERLAY_ROW_RADIUS: f32 = 8.0;
/// Context-menu row height.
const OVERLAY_ROW_HEIGHT: f32 = 34.0;
/// Padding of a dialog's header, body and footer bands.
const OVERLAY_CARD_PADDING: f32 = 18.0;
/// Context-menu panel width.
const CONTEXT_MENU_WIDTH: f32 = 240.0;

/// macOS-style elevation shared by the floating surfaces.
fn overlay_shadow(theme: &Theme) -> BoxShadow {
    BoxShadow {
        color: theme.repoglance.shadow.into(),
        offset: point(px(0.0), px(18.0)),
        blur_radius: px(48.0),
        spread_radius: px(0.0),
        inset: false,
    }
}

/// The window surface every overlay card sits on: 1 px border, 13 px radius
/// and an elevation shadow. Header, body and footer bands are added by the
/// caller.
fn overlay_card(theme: &Theme, width: f32) -> gpui::Div {
    let t = theme.repoglance;
    div()
        .w(px(width))
        .flex()
        .flex_col()
        .bg(t.win)
        .text_color(t.text)
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(13.0))
        .border_1()
        .border_color(t.line)
        .rounded(px(OVERLAY_CARD_RADIUS))
        .shadow(vec![overlay_shadow(theme)])
        .overflow_hidden()
}

/// Centred dimmed backdrop for a modal overlay. Callers attach their own
/// mouse-down dismissal handler.
fn overlay_backdrop(theme: &Theme) -> gpui::Div {
    div()
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme.repoglance.scrim)
}

/// Dialog header band on the toolbar surface.
fn overlay_header(theme: &Theme, text: impl Into<gpui::SharedString>) -> gpui::Div {
    let t = theme.repoglance;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(OVERLAY_CARD_PADDING))
        .py(px(12.0))
        .bg(t.tool)
        .border_b_1()
        .border_color(t.line)
        .child(overlay_title(theme, text))
}

/// Padded body band of a dialog.
fn overlay_content() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .p(px(OVERLAY_CARD_PADDING))
}

/// Dialog footer band holding its actions.
fn overlay_footer(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap(px(8.0))
        .px(px(OVERLAY_CARD_PADDING))
        .py(px(10.0))
        .border_t_1()
        .border_color(theme.repoglance.line)
}

/// Modal/card heading: 15 px semibold on the interface face.
fn overlay_title(theme: &Theme, text: impl Into<gpui::SharedString>) -> gpui::Div {
    let t = theme.repoglance;
    div()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(15.0))
        .line_height(px(20.0))
        .font_weight(W_SEMIBOLD)
        .text_color(t.text)
        .child(text.into())
}

/// Explanatory copy inside a dialog (12.5 px, secondary text).
fn overlay_body(theme: &Theme, text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(12.5))
        .line_height(px(17.0))
        .text_color(theme.repoglance.muted)
        .whitespace_normal()
        .child(text.into())
}

/// Tinted inline notice box (error/green/neutral surfaces).
fn overlay_notice(background: gpui::Rgba, border: gpui::Rgba, text: gpui::Rgba) -> gpui::Div {
    div()
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(OVERLAY_BOX_RADIUS))
        .border_1()
        .border_color(border)
        .bg(background)
        .font_family(REPOGLANCE_FONT_SANS)
        .text_size(px(12.5))
        .line_height(px(17.0))
        .text_color(text)
        .whitespace_normal()
}

/// A selectable row in a chooser dialog (branch/target pickers).
fn overlay_option_row(
    theme: &Theme,
    id: gpui::SharedString,
    label: String,
    selected: bool,
) -> gpui::Stateful<gpui::Div> {
    let t = theme.repoglance;
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .w_full()
        .min_h(px(34.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(OVERLAY_BOX_RADIUS))
        .border_1()
        .border_color(if selected { t.accent_primary } else { t.line })
        .bg(if selected { t.surface_subtle } else { t.tile })
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(W_MEDIUM)
        .text_color(t.text)
        .hover(move |s| s.bg(t.hover))
        .child(label)
        .when(selected, |d| {
            d.child(crate::ui::icon(
                "check",
                crate::ui::IconSize::Xs,
                t.accent_primary,
            ))
        })
}

/// Tinted status disc with its semantic glyph.
fn overlay_status_disc(
    theme: &Theme,
    is_error: bool,
    diameter: f32,
    icon_size: crate::ui::IconSize,
) -> gpui::Div {
    let t = theme.repoglance;
    let (icon_name, foreground, background) = if is_error {
        ("alert-circle", t.diverged.fg, t.diverged.bg)
    } else {
        ("circle-check-big", t.ok.fg, t.ok.bg)
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .w(px(diameter))
        .h(px(diameter))
        .rounded_full()
        .bg(background)
        .child(crate::ui::icon(icon_name, icon_size, foreground))
}

/// The commit this session most recently created, so the detail pane can offer
/// an Undo for a commit that has not been pushed (as GitHub Desktop does).
#[derive(Clone, Debug)]
pub struct LastCommit {
    pub repo_id: String,
    pub short: String,
    pub summary: String,
    /// The commit that was the branch tip before this one. The row list only
    /// catches up after the rescan, so this is what lets the Undo strip appear
    /// immediately instead of a beat later.
    pub previous_tip: Option<String>,
}

/// Keymap context for the repository list. Plain arrows and Enter only act
/// while the list itself owns the keyboard, never while a text field does.
pub const REPO_LIST_KEY_CONTEXT: &str = "RepoList";
/// Binding predicate for list navigation: the list owns the keyboard and no
/// editable field is in the focus chain. The dashboard's key context wraps its
/// search field too, so this keeps arrows and Enter from falling through there.
pub const REPO_LIST_BINDING_CONTEXT: &str = "RepoList && !TextField";
/// Every editable field carries this context, so a future global binding can
/// exclude text entry without knowing which field is focused.
pub const TEXT_FIELD_KEY_CONTEXT: &str = "TextField";
/// An open dialog. Escape and Tab are handled at this level, and because the
/// context is on the dialog card it also matches when a field inside it is
/// focused.
pub const MODAL_KEY_CONTEXT: &str = "Modal";

/// A patch preview loaded when the user expands one changed file.
#[derive(Clone, Debug)]
pub struct FilePreview {
    pub staged: bool,
    pub status: FileChangeStatus,
    pub additions: u32,
    pub deletions: u32,
    pub lines: Vec<PreviewLine>,
    pub truncated: bool,
    pub error: Option<String>,
    /// The diff options this patch was read with. A preview read with other
    /// options no longer describes what the viewer should show.
    pub options: DiffOptions,
}

impl FilePreview {
    /// Whether this preview still describes `file` under `options`. A rescan
    /// that changes the counts or staged state invalidates it, and so does a
    /// whitespace/context toggle, so the row can never show an old patch beside
    /// new numbers.
    fn matches(&self, file: &ChangedFile, options: DiffOptions) -> bool {
        self.options == options
            && self.staged == file.staged
            && self.status == file.status
            && self.additions == file.additions
            && self.deletions == file.deletions
    }
}

/// Scan requests that arrived while another scan was running.
///
/// Only one entry is kept: dirty roots are unioned and a full-workspace request
/// supersedes them, so a build that keeps touching files cannot grow a queue
/// of full scans.
#[derive(Clone, Debug, Default)]
struct PendingScans {
    full: bool,
    roots: std::collections::BTreeSet<PathBuf>,
    /// True only when every queued request asked for a silent scan.
    silent: bool,
    queued: bool,
}

/// What the inspector knows about a repository's lazily loaded details.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailsState {
    Loading,
    Error,
    Ready,
}

/// The status signals that make cached inspector details stale.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DetailsKey {
    head_sha: Option<String>,
    branch: String,
}

impl DetailsKey {
    fn of(repo: &Repository) -> Self {
        Self {
            head_sha: repo.head_sha.clone(),
            branch: repo.current_branch.clone(),
        }
    }

    fn matches(&self, repo: &Repository) -> bool {
        self.head_sha == repo.head_sha && self.branch == repo.current_branch
    }
}

#[derive(Clone, Debug)]
struct CachedRepoDetails {
    key: DetailsKey,
    details: RepoDetails,
}

#[derive(Clone, Debug)]
struct DetailsError {
    key: DetailsKey,
    message: String,
}

/// Per-repository cache for inspector details.
///
/// One request per repository runs at a time. A cache hit is reused until HEAD
/// or the checked-out branch changes, or an operation explicitly invalidates
/// it. Each invalidation bumps a per-repository version so a result that was
/// already in flight cannot fill the cache with pre-operation data.
#[derive(Default)]
struct DetailsStore {
    cache: std::collections::HashMap<String, CachedRepoDetails>,
    loading: std::collections::HashSet<String>,
    /// Details known to be stale after an operation, waiting for the overview
    /// scan that supplies the new HEAD before the next read starts.
    pending: std::collections::HashSet<String>,
    errors: std::collections::HashMap<String, DetailsError>,
    versions: std::collections::HashMap<String, u64>,
}

impl DetailsStore {
    fn cached(&self, repo: &Repository) -> Option<&RepoDetails> {
        self.cache
            .get(&repo.id)
            .filter(|entry| entry.key.matches(repo))
            .map(|entry| &entry.details)
    }

    fn is_loading(&self, repo_id: &str) -> bool {
        self.loading.contains(repo_id) || self.pending.contains(repo_id)
    }

    fn error(&self, repo_id: &str) -> Option<&str> {
        self.errors.get(repo_id).map(|error| error.message.as_str())
    }

    fn needs_load(&self, repo: &Repository) -> bool {
        !self.loading.contains(&repo.id)
            && !self.pending.contains(&repo.id)
            && !self
                .cache
                .get(&repo.id)
                .is_some_and(|entry| entry.key.matches(repo))
            && !self
                .errors
                .get(&repo.id)
                .is_some_and(|error| error.key.matches(repo))
    }

    fn begin(&mut self, repo: &Repository) -> Option<(DetailsKey, u64)> {
        if !self.needs_load(repo) {
            return None;
        }
        let key = DetailsKey::of(repo);
        let version = self.versions.get(&repo.id).copied().unwrap_or(0);
        self.pending.remove(&repo.id);
        self.loading.insert(repo.id.clone());
        self.errors.remove(&repo.id);
        Some((key, version))
    }

    fn finish(
        &mut self,
        repo_id: &str,
        key: DetailsKey,
        version: u64,
        result: Result<RepoDetails, String>,
    ) {
        self.loading.remove(repo_id);
        if self.versions.get(repo_id).copied().unwrap_or(0) != version {
            return;
        }
        self.pending.remove(repo_id);
        match result {
            Ok(details) => {
                self.errors.remove(repo_id);
                self.cache
                    .insert(repo_id.to_string(), CachedRepoDetails { key, details });
            }
            Err(message) => {
                self.errors
                    .insert(repo_id.to_string(), DetailsError { key, message });
            }
        }
    }

    fn invalidate(&mut self, repo_id: &str) {
        *self.versions.entry(repo_id.to_string()).or_insert(0) += 1;
        self.cache.remove(repo_id);
        self.errors.remove(repo_id);
        self.pending.insert(repo_id.to_string());
    }

    /// The overview now reports this repository's new HEAD, so a pending
    /// detail read can start.
    fn observed(&mut self, repo_ids: &[String]) {
        for repo_id in repo_ids {
            self.pending.remove(repo_id);
        }
    }

    /// Retry a failed read now, without waiting for another overview scan.
    fn retry(&mut self, repo_id: &str) {
        *self.versions.entry(repo_id.to_string()).or_insert(0) += 1;
        self.cache.remove(repo_id);
        self.errors.remove(repo_id);
        self.pending.remove(repo_id);
    }
}

impl PendingScans {
    fn push(&mut self, roots: Option<Vec<PathBuf>>, silent: bool) {
        if !self.queued {
            self.silent = true;
            self.queued = true;
        }
        self.silent &= silent;
        match roots {
            None => {
                self.full = true;
                self.roots.clear();
            }
            Some(roots) if !self.full => self.roots.extend(roots),
            Some(_) => {}
        }
    }

    fn take(&mut self) -> Option<(Option<Vec<PathBuf>>, bool)> {
        if !self.queued {
            return None;
        }
        let roots = if self.full {
            None
        } else {
            Some(self.roots.iter().cloned().collect())
        };
        let silent = self.silent;
        *self = Self::default();
        Some((roots, silent))
    }
}

/// One repository found by the Add Repository dialog's folder scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedRepo {
    pub path: String,
    pub name: String,
    pub selected: bool,
}

/// Preview of a scanned folder: the repositories that can be added, which of
/// them are ticked, and the raw scan count so the dialog can distinguish an
/// empty folder from one whose repositories are all already in the workspace.
#[derive(Clone, Debug)]
pub struct ScanPreview {
    pub folder: String,
    pub scanned: usize,
    pub candidates: Vec<ScannedRepo>,
}

impl ScanPreview {
    /// Build a preview from the paths a scan returned; every candidate starts
    /// ticked, so the common "add everything" case is one click.
    pub fn new(folder: &std::path::Path, scanned: usize, repositories: Vec<PathBuf>) -> Self {
        let candidates = repositories
            .into_iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "repository".to_string());
                ScannedRepo {
                    path: path.to_string_lossy().into_owned(),
                    name,
                    selected: true,
                }
            })
            .collect();
        Self {
            folder: folder.to_string_lossy().into_owned(),
            scanned,
            candidates,
        }
    }

    pub fn selected_count(&self) -> usize {
        self.candidates.iter().filter(|repo| repo.selected).count()
    }

    pub fn all_selected(&self) -> bool {
        !self.candidates.is_empty() && self.candidates.iter().all(|repo| repo.selected)
    }

    pub fn selected_paths(&self) -> Vec<String> {
        self.candidates
            .iter()
            .filter(|repo| repo.selected)
            .map(|repo| repo.path.clone())
            .collect()
    }

    pub fn toggle(&mut self, path: &str) {
        if let Some(repo) = self.candidates.iter_mut().find(|repo| repo.path == path) {
            repo.selected = !repo.selected;
        }
    }

    pub fn set_all(&mut self, selected: bool) {
        for repo in &mut self.candidates {
            repo.selected = selected;
        }
    }

    /// Keep only the paths that still need adding. Used after a partial batch
    /// add so a retry cannot submit a repository that is already in the
    /// workspace.
    pub fn retain_paths(&mut self, paths: &HashSet<String>) {
        self.candidates.retain(|repo| paths.contains(&repo.path));
        self.scanned = self.candidates.len();
    }
}

/// Which text field a keystroke belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldId {
    NewGroup,
    ModalPath,
    ModalCustomGroup,
    SettingsBranch,
    SettingsEditor,
    /// Second, one-off editor offered on files.
    SettingsAlternateEditor,
    SettingsIdentityName,
    SettingsIdentityEmail,
    SettingsRemoteUrl,
    SettingsProxy,
    SettingsShell,
    CommitMessage,
    CommitBody,
    BranchName,
    /// Display alias of the repository the rename dialog is for.
    RepoAlias,
    CherryBranch,
    CloneUrl,
    CloneParent,
    NewRepoName,
    NewRepoParent,
    /// The inventory search above the repository list.
    RepoSearch,
    /// In-diff search above the patch.
    DiffSearch,
    /// The Changes-tab file-list filter.
    ChangesFilter,
    /// Squash message fields in the squash dialog.
    SquashSummary,
    SquashBody,
    /// The tag dialog's name field (create).
    TagName,
    /// The tag dialog's message field (create; empty means lightweight).
    TagMessage,
    /// Branch to check out in a new worktree.
    WorktreeBranch,
    /// Target folder of a new worktree.
    WorktreePath,
    /// Search inside the Worktrees section of the Branches tab.
    WorktreeFilter,
    /// The co-author entry field under the commit composer.
    CoAuthor,
    /// Repository-local identity fields in the author dialog.
    AuthorName,
    AuthorEmail,
}

impl FieldId {
    /// Fields that live inside a dialog. Their widgets only exist while that
    /// dialog is open, so they are tab stops only for that lifetime.
    fn is_modal(self) -> bool {
        matches!(
            self,
            Self::ModalPath
                | Self::ModalCustomGroup
                | Self::SettingsBranch
                | Self::SettingsAlternateEditor
                | Self::SettingsIdentityName
                | Self::SettingsIdentityEmail
                | Self::SettingsRemoteUrl
                | Self::SettingsShell
                | Self::BranchName
                | Self::RepoAlias
                | Self::CherryBranch
                | Self::CloneUrl
                | Self::CloneParent
                | Self::NewRepoName
                | Self::NewRepoParent
                | Self::SquashSummary
                | Self::SquashBody
                | Self::TagName
                | Self::TagMessage
                | Self::WorktreeBranch
                | Self::WorktreePath
                | Self::AuthorName
                | Self::AuthorEmail
        )
    }
}

/// A focus destination the app can restore after a dialog closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusTarget {
    RepoList,
    Field(FieldId),
    Modal,
    /// One summary filter pill above the repository list.
    SummaryPill(SummaryFilter),
}

/// Minimum gap between focus-triggered catch-up fetches.
const FOCUS_FETCH_MIN_INTERVAL: Duration = Duration::from_secs(60);

/// Whether the periodic auto-fetch interval is due.
fn auto_fetch_due(minutes: u32, last_attempt: Option<Instant>, now: Instant) -> bool {
    if minutes == 0 {
        return false;
    }
    fetch_due(
        last_attempt,
        now,
        Duration::from_secs(u64::from(minutes) * 60),
    )
}

/// Whether focusing the window should start a quiet catch-up fetch.
fn focus_fetch_due(minutes: u32, last_attempt: Option<Instant>, now: Instant) -> bool {
    minutes > 0 && fetch_due(last_attempt, now, FOCUS_FETCH_MIN_INTERVAL)
}

fn fetch_due(last_attempt: Option<Instant>, now: Instant, min_elapsed: Duration) -> bool {
    match last_attempt {
        None => true,
        Some(last) => now.saturating_duration_since(last) >= min_elapsed,
    }
}

pub struct VantageApp {
    pub theme: Theme,
    pub settings: UiSettings,
    /// The settings last handed to the writer. A click that leaves preferences
    /// unchanged (opening the panel that is already open, say) must not queue a
    /// disk write at all.
    last_saved_settings: UiSettings,
    pub is_settings_open: bool,
    pub settings_section: SettingsSection,
    pub settings_reset_confirm: bool,
    pub diagnostics: Option<Diagnostics>,
    /// Result of the most recent GitHub Releases update check and install.
    pub update_state: UpdateState,
    /// The update dialog is open over the app (and over Settings if it is up).
    pub update_dialog_open: bool,
    /// Set just before launching the freshly installed app bundle; cleared if
    /// the relaunch command fails.
    pub update_relaunching: bool,
    /// Test seam: replaces the background download/install spawn.
    #[cfg(test)]
    pub(crate) update_install_hook: Option<fn(&mut VantageApp, &mut Context<VantageApp>)>,
    did_initial_update_check: bool,
    /// When the last automatic fetch (launch, focus or interval) was started.
    pub last_auto_fetch: Option<Instant>,
    /// A background fetch-all batch is running, preventing overlapping
    /// launch, focus and interval fetches.
    pub fetch_all_in_flight: bool,
    /// When the last fetch finished with at least one repository reached.
    /// Drives the "Last fetched: 4m ago" stamp in the status bar.
    pub last_fetch_at: Option<Instant>,
    /// When each repository last reached its remote (fetch, pull or push).
    /// The overview uses it for the per-card "Fetched 2 minutes ago" label.
    pub last_fetch_by_repo: std::collections::HashMap<String, Instant>,
    /// Most recent fetch failure per repository, shown as a small card icon
    /// instead of a global error toast.
    pub fetch_errors: std::collections::HashMap<String, String>,
    /// Repository card currently under the pointer while a tile is being
    /// dragged. Resolved on drop so reordering does not depend on a fresh
    /// hover hit-test at mouse-up.
    pub drag_over_repo: Option<String>,
    pub did_initial_fetch: bool,
    pub repos: Vec<Repository>,
    pub groups: Vec<String>,
    pub active_section: NavSection,
    /// "All" or a group name.
    pub active_group: String,
    /// Filter chosen from the summary strip above the repository list.
    pub summary_filter: Option<SummaryFilter>,
    pub selected_repo_id: Option<String>,
    /// The repository details drawer is open over the overview. It is
    /// transient view state (not persisted): clicking a tile opens it and the
    /// close button, the scrim or Escape dismisses it.
    pub repo_drawer_open: bool,
    /// Repository id kept painted while the close animation runs after
    /// `repo_drawer_open` drops.
    pub(crate) repo_drawer_closing: Option<String>,
    /// Which single section the drawer is showing: changes or branches.
    pub(crate) repo_drawer_mode: RepoDrawerMode,
    /// Guards the delayed close-animation timer against stale completions.
    repo_drawer_close_seq: u64,
    pub is_add_modal_open: bool,
    pub is_refreshing: bool,
    pub toast: Option<Toast>,
    toast_seq: u64,
    /// Load warning from startup (corrupt/unreadable state), kept after the
    /// banner is dismissed so Settings → Data can still show it.
    pub state_warning: Option<String>,
    /// The recovery banner was dismissed; the warning remains in Settings.
    pub state_warning_dismissed: bool,
    /// Recoverable files beside the live state file, refreshed when Settings
    /// opens.
    pub state_backups: Vec<StateBackup>,
    pub state_data_dir: PathBuf,
    toast_details_open: bool,
    toast_copied: bool,
    pub collapsed_groups: HashSet<String>,
    /// Left sidebar shrunk to its 56px icon rail.
    pub sidebar_collapsed: bool,
    /// `(pointer x, starting fraction)` while the right splitter is dragged.
    #[allow(dead_code)]
    pub right_panel_drag_start: Option<(f32, f32)>,
    /// Throttle activation-triggered background rescans.
    last_focus_refresh: Option<Instant>,

    // Sidebar: inline "new group" input
    pub is_adding_group: bool,
    pub group_field: FieldState,
    group_field_focus: FocusHandle,

    // Inspector
    pub inspector_tab: InspectorTab,
    /// The workbench's Pull Requests tab: no [`InspectorTab`] variant owns it,
    /// but the selection has to outlive a single render.
    pub workbench_prs_tab: bool,
    pub expanded_file: Option<String>,
    /// Lines picked in the expanded file's diff preview, if any.
    pub line_selection: Option<crate::partial::LineSelection>,
    pub group_menu_open: bool,
    /// In-diff search for the Changes-tab patch viewer. In memory only.
    pub diff_search: FieldState,
    diff_search_focus: FocusHandle,
    /// Index into the current diff's matches; wrapped by next/previous.
    pub diff_search_current: usize,
    /// Changes-tab file-list filter. In memory only.
    pub changes_filter: FieldState,
    changes_filter_focus: FocusHandle,
    /// The diff canvas scroller, used to reveal a search hit.
    pub diff_scroll: ScrollHandle,
    /// Commit message, body and amend mode for the selected repository.
    /// Inactive repositories keep their unfinished drafts here too.
    composers: ComposerStore,
    commit_focus: FocusHandle,

    // Add-repository modal
    pub modal_path: FieldState,
    pub modal_group_choice: String,
    pub modal_custom_group: FieldState,
    pub modal_error: Option<String>,
    pub modal_group_menu_open: bool,
    pub modal_is_adding: bool,
    /// Folder-scan preview; `Some` switches the modal from one path to a
    /// checkbox list of repositories.
    pub modal_scan: Option<ScanPreview>,
    pub modal_is_scanning: bool,
    /// Discards a scan/picker result that arrives after the modal moved on.
    modal_scan_seq: u64,

    // Settings modal
    pub settings_branch_field: FieldState,
    settings_branch_focus: FocusHandle,
    pub settings_editor_field: FieldState,
    settings_editor_focus: FocusHandle,
    pub settings_alternate_editor_field: FieldState,
    settings_alternate_editor_focus: FocusHandle,
    /// Last identity read for the selected repository (or global only).
    pub settings_identity: Option<GitIdentity>,
    /// Which config layer the identity fields edit.
    pub settings_identity_scope: IdentityScope,
    /// Scroll position of the Settings content pane, reset per section.
    pub settings_scroll: ScrollHandle,
    pub settings_identity_name: FieldState,
    settings_identity_name_focus: FocusHandle,
    pub settings_identity_email: FieldState,
    settings_identity_email_focus: FocusHandle,
    pub settings_remote_field: FieldState,
    settings_remote_focus: FocusHandle,
    pub settings_proxy_field: FieldState,
    settings_proxy_focus: FocusHandle,
    pub settings_shell_field: FieldState,
    settings_shell_focus: FocusHandle,

    pub backend: Option<std::sync::Arc<Backend>>,
    pub assignments: std::collections::BTreeMap<String, String>,
    pub is_scanning: bool,
    /// Repositories with a fetch/pull/push still running, and which one. Rows
    /// and the detail pane turn the running action into a spinner from this.
    pub busy_repos: std::collections::HashMap<String, RepoOp>,
    /// Repository id → branch to return to after a detached checkout. Session
    /// only: a restart keeps the detached HEAD but forgets the branch it came
    /// from, and the banner then offers the branch list instead.
    pub detached_from: HashMap<String, String>,
    /// Squash merges that stopped on conflicts, keyed by repository id, so the
    /// operation banner can still offer Continue and Abort. Session-only: a
    /// restart loses the banner, but the staged merge stays in the tree.
    pub pending_squash_merges: std::collections::HashMap<String, PendingSquashMerge>,
    /// Repositories whose rewritten history no longer contains the upstream
    /// tip, so a normal push is rejected and the banner offers a force push.
    pub force_push_hints: HashSet<String>,
    /// Right-click menu, at the pointer.
    pub context_menu: Option<ContextMenu>,
    commit_body_focus: FocusHandle,
    /// The co-author entry field under the commit composer.
    pub co_author_focus: FocusHandle,
    /// A branch action waiting for its name or confirmation.
    pub branch_prompt: Option<BranchPrompt>,
    /// A tag action waiting for its name/message or confirmation.
    pub tag_prompt: Option<TagPrompt>,
    /// A worktree-create dialog waiting for its branch source and folder.
    pub worktree_prompt: Option<WorktreePrompt>,
    pub worktree_source: WorktreeSourceMode,
    pub worktree_branch: FieldState,
    worktree_branch_focus: FocusHandle,
    pub worktree_path: FieldState,
    worktree_path_focus: FocusHandle,
    /// Search inside the Worktrees section, when the list is long enough.
    pub worktree_filter: FieldState,
    worktree_filter_focus: FocusHandle,
    /// Repository whose display alias is being edited, if any.
    pub alias_prompt: Option<AliasPrompt>,
    alias_field: FieldState,
    alias_focus: FocusHandle,
    /// The commit author dialog, open for one repository at a time.
    pub author_prompt: Option<AuthorPrompt>,
    pub author_name_focus: FocusHandle,
    pub author_email_focus: FocusHandle,
    /// A branch switch or creation waiting for the user to choose what happens
    /// to uncommitted changes.
    pub checkout_prompt: Option<CheckoutPrompt>,
    /// A destructive action waiting for its confirm.
    pub confirm: Option<ConfirmPrompt>,
    /// A Git LFS initialization offer shown after adding or cloning a repo.
    pub lfs_prompt: Option<LfsPrompt>,
    /// The squash dialog: which repository and range it will rewrite.
    pub squash_prompt: Option<SquashPrompt>,
    /// Editable squash message fields, prefilled from the selected commits.
    pub squash_summary: FieldState,
    pub squash_body: FieldState,
    squash_summary_focus: FocusHandle,
    squash_body_focus: FocusHandle,
    /// Stash list dialog: repository and its entries.
    pub stash_modal: Option<StashModal>,
    /// Conflict list dialog: unmerged paths of one repository with their
    /// per-file resolution actions.
    pub conflict_dialog: Option<ConflictDialog>,
    /// Recovery browser: backup refs and trashed untracked files.
    pub recovery_modal: Option<RecoveryModal>,
    /// Clone dialog: url, destination and whether git is running.
    pub is_clone_modal_open: bool,
    /// Create-repository dialog.
    pub is_new_repo_modal_open: bool,
    pub new_repo_name: FieldState,
    pub new_repo_parent: FieldState,
    pub new_repo_gitignore: bool,
    pub is_creating_repo: bool,
    new_repo_name_focus: FocusHandle,
    new_repo_parent_focus: FocusHandle,
    pub clone_url: FieldState,
    pub clone_parent: FieldState,
    pub is_cloning: bool,
    /// Latest `git clone --progress` line, shown under the clone form.
    pub clone_progress: Option<String>,
    /// Why the last clone attempt did not finish, shown until it is retried.
    pub clone_failure: Option<CloneFailure>,
    clone_cancel: Option<vantage_core::CancelToken>,
    clone_url_focus: FocusHandle,
    clone_parent_focus: FocusHandle,
    /// The commit opened in the Commits tab, if any.
    pub commit_view: Option<CommitView>,
    /// Ticked commits in the Commits list, shared by workbench and inspector.
    pub commit_selection: Option<CommitSelection>,
    /// The pane borrows width from the list while a commit diff is open.
    pub commit_wide: bool,
    /// `(pointer x, starting width)` while the sidebar divider is dragged.
    #[allow(dead_code)]
    pub sidebar_drag_start: Option<(f32, f32)>,
    /// Name typed for the pending create/rename.
    pub branch_field: FieldState,
    branch_focus: FocusHandle,
    /// Name and optional message typed for a pending tag create.
    pub tag_name_field: FieldState,
    pub tag_message_field: FieldState,
    tag_name_focus: FocusHandle,
    tag_message_focus: FocusHandle,
    /// Cherry-pick target dialog and its new-branch name field.
    pub cherry_prompt: Option<CherryPickPrompt>,
    pub cherry_field: FieldState,
    cherry_focus: FocusHandle,
    /// The commit created from this session, while it is still the branch tip.
    pub last_commit: Option<LastCommit>,
    /// Paths the user ticked in the detail pane, per repository, until a commit
    /// spends them. Kept separately from the scan's `staged` flag because a
    /// background rescan can arrive between a tick and the commit and would
    /// otherwise drop that file from the commit.
    selection: std::collections::HashMap<String, std::collections::HashMap<String, bool>>,
    /// GitHub profile photos keyed by commit email. `Some(None)` means the
    /// lookup finished without a photo, so we stop retrying it.
    avatars: std::collections::HashMap<String, Option<std::sync::Arc<gpui::Image>>>,
    avatars_pending: HashSet<String>,
    /// Set by a text field's press handler, read by the window-level press
    /// handler: a press that no field claimed clears focus.
    pub text_click_claimed: bool,
    pub scan_errors: Vec<String>,
    watcher: Option<crate::watcher::RepoWatcher>,
    scan_seq: u64,
    /// Monotonic identity for commit, comparison and stash loads. Every load
    /// carries the value it was started with, so a result that arrives after a
    /// newer load replaced it is discarded instead of populating the wrong
    /// view.
    load_seq: u64,
    /// A scan is running; new requests are coalesced into [`Self::pending_scans`].
    scan_in_flight: bool,
    pending_scans: PendingScans,
    details: DetailsStore,
    /// Patch previews loaded on demand, keyed by `(repository id, file path)`.
    file_previews: std::collections::HashMap<(String, String), FilePreview>,
    file_previews_pending: std::collections::HashSet<(String, String)>,
    modal_path_focus: FocusHandle,
    modal_custom_group_focus: FocusHandle,
    /// Owns the plain arrow/Enter bindings while the repository list is the
    /// active keyboard context. Clicking a row focuses it.
    repo_list_focus: FocusHandle,
    /// Holds the keyboard while the workbench owns the window, so Escape can
    /// reach the root handler even though the dashboard list is gone.
    workbench_focus: FocusHandle,
    /// Live inventory search. In memory only: restarting starts unfiltered.
    pub repo_search: FieldState,
    repo_search_focus: FocusHandle,
    /// One focus handle per summary pill, in [`SummaryFilter::ALL`] order, so
    /// the strip is keyboard reachable and shows a visible focus ring.
    summary_focus: [FocusHandle; 4],
    /// The viewport's scroll container, used to reveal the row Up/Down moved to.
    pub(crate) repo_list_scroll: ScrollHandle,
    /// Content-space boxes of the repository rows, keyed by id and recorded
    /// during prepaint, so list navigation can scroll a row into view.
    pub(crate) repo_row_bounds: std::rc::Rc<
        std::cell::RefCell<std::collections::HashMap<String, gpui::Bounds<gpui::Pixels>>>,
    >,
    /// Set by list navigation; consumed by the next render to scroll the
    /// selected row into view.
    pub(crate) repo_scroll_to_selection: bool,
    /// The dialog card itself: focused for dialogs without a field, and the
    /// ancestor key context that makes Escape/Tab work anywhere inside.
    pub(crate) modal_focus: FocusHandle,
    /// Where focus should return after the open dialog closes.
    last_main_focus: Option<FocusTarget>,
    /// One-shot focus request, used when the inline New Group row appears.
    pending_focus: Option<FocusTarget>,
    /// Set by dialog close paths; consumed by the next render.
    pub(crate) restore_focus: bool,
    /// Flushes queued preference writes before the process exits.
    _quit_subscription: gpui::Subscription,
}

impl VantageApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let backend = Backend::new().map(std::sync::Arc::new).ok();
        Self::build(cx, backend, None)
    }

    /// Build the app with a warning already obtained by the caller.
    ///
    /// `main` must read preferences before opening the window, which loads the
    /// state file before [`Backend`] exists; passing that first load's warning
    /// here keeps a corrupt-state notice from being lost.
    pub fn new_with_startup_warning(cx: &mut Context<Self>, state_warning: Option<String>) -> Self {
        let backend = Backend::new().map(std::sync::Arc::new).ok();
        Self::build(cx, backend, state_warning)
    }

    /// Build the app around an already-created backend. Tests use this to
    /// point persistence at a temporary state file.
    fn build(
        cx: &mut Context<Self>,
        backend: Option<std::sync::Arc<Backend>>,
        startup_warning: Option<String>,
    ) -> Self {
        let state_warning = startup_warning.or_else(|| {
            backend
                .as_ref()
                .and_then(|backend| backend.take_state_warning())
        });
        let state_backups = backend
            .as_ref()
            .map(|backend| backend.state_backups())
            .unwrap_or_default();
        let state_data_dir = backend
            .as_ref()
            .map(|backend| backend.state_data_dir())
            .unwrap_or_default();
        let (groups, assignments) = match backend.as_ref() {
            Some(backend) => backend.groups(),
            None => (Vec::new(), Default::default()),
        };
        let settings = backend
            .as_ref()
            .map(|backend| backend.ui_settings())
            .unwrap_or_default();
        crate::theme::set_font_sizes(settings.font_sizes());
        crate::theme::set_display_preferences(settings.link_underlines, settings.diff_markers);
        settings.date_format.install();
        let quit_subscription = cx.on_app_quit(|app, _cx| {
            app.flush_state();
            async {}
        });
        let repo_list_scroll = ScrollHandle::new();
        let repo_row_bounds =
            std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::new()));
        let summary_focus = std::array::from_fn(|_| cx.focus_handle());

        Self {
            theme: {
                let theme = if settings.theme == ThemeChoice::Dark {
                    Theme::dark()
                } else {
                    Theme::light()
                };
                if settings.high_contrast {
                    theme.with_high_contrast()
                } else {
                    theme
                }
            },
            settings: settings.clone(),
            last_saved_settings: settings.clone(),
            is_settings_open: false,
            settings_section: SettingsSection::General,
            settings_reset_confirm: false,
            diagnostics: None,
            update_state: UpdateState::Idle,
            update_dialog_open: false,
            update_relaunching: false,
            #[cfg(test)]
            update_install_hook: None,
            did_initial_update_check: false,
            last_auto_fetch: None,
            fetch_all_in_flight: false,
            last_fetch_at: None,
            last_fetch_by_repo: std::collections::HashMap::new(),
            fetch_errors: std::collections::HashMap::new(),
            drag_over_repo: None,
            did_initial_fetch: false,
            // Repositories come exclusively from the engine scan; a fresh
            // install starts empty so the viewport can render its empty state.
            repos: Vec::new(),
            groups,
            active_section: settings.default_view.nav_section(),
            active_group: "All".to_string(),
            summary_filter: None,
            selected_repo_id: None,
            repo_drawer_open: false,
            repo_drawer_closing: None,
            repo_drawer_mode: RepoDrawerMode::Changes,
            repo_drawer_close_seq: 0,
            is_add_modal_open: false,
            is_refreshing: false,
            toast: None,
            toast_seq: 0,
            state_warning,
            state_warning_dismissed: false,
            state_backups,
            state_data_dir,
            toast_details_open: false,
            toast_copied: false,
            collapsed_groups: HashSet::new(),
            sidebar_collapsed: settings.sidebar_collapsed,
            right_panel_drag_start: None,
            last_focus_refresh: Some(Instant::now()),

            is_adding_group: false,
            group_field: FieldState::new(),
            group_field_focus: cx.focus_handle(),

            inspector_tab: InspectorTab::Changes,
            workbench_prs_tab: false,
            expanded_file: None,
            line_selection: None,
            group_menu_open: false,
            diff_search: FieldState::new(),
            diff_search_focus: cx.focus_handle(),
            diff_search_current: 0,
            changes_filter: FieldState::new(),
            changes_filter_focus: cx.focus_handle(),
            diff_scroll: ScrollHandle::new(),
            composers: ComposerStore::default(),
            commit_focus: cx.focus_handle(),

            modal_path: FieldState::new(),
            modal_group_choice: "Ungrouped".to_string(),
            modal_custom_group: FieldState::new(),
            modal_error: None,
            modal_group_menu_open: false,
            modal_is_adding: false,
            modal_scan: None,
            modal_is_scanning: false,
            modal_scan_seq: 0,

            settings_branch_field: FieldState::new(),
            settings_branch_focus: cx.focus_handle(),
            settings_editor_field: FieldState::new(),
            settings_editor_focus: cx.focus_handle(),
            settings_alternate_editor_field: FieldState::new(),
            settings_alternate_editor_focus: cx.focus_handle(),
            settings_identity: None,
            settings_identity_scope: IdentityScope::Global,
            settings_scroll: ScrollHandle::new(),
            settings_identity_name: FieldState::new(),
            settings_identity_name_focus: cx.focus_handle(),
            settings_identity_email: FieldState::new(),
            settings_identity_email_focus: cx.focus_handle(),
            settings_remote_field: FieldState::new(),
            settings_remote_focus: cx.focus_handle(),
            settings_proxy_field: FieldState::new(),
            settings_proxy_focus: cx.focus_handle(),
            settings_shell_field: FieldState::new(),
            settings_shell_focus: cx.focus_handle(),

            backend,
            assignments,
            is_scanning: false,
            busy_repos: std::collections::HashMap::new(),
            detached_from: HashMap::new(),
            pending_squash_merges: std::collections::HashMap::new(),
            force_push_hints: HashSet::new(),
            last_commit: None,
            context_menu: None,
            commit_body_focus: cx.focus_handle(),
            co_author_focus: cx.focus_handle(),
            branch_prompt: None,
            tag_prompt: None,
            worktree_prompt: None,
            worktree_source: WorktreeSourceMode::New,
            worktree_branch: FieldState::new(),
            worktree_branch_focus: cx.focus_handle(),
            worktree_path: FieldState::new(),
            worktree_path_focus: cx.focus_handle(),
            worktree_filter: FieldState::new(),
            worktree_filter_focus: cx.focus_handle(),
            alias_prompt: None,
            alias_field: FieldState::new(),
            alias_focus: cx.focus_handle(),
            author_prompt: None,
            author_name_focus: cx.focus_handle(),
            author_email_focus: cx.focus_handle(),
            checkout_prompt: None,
            confirm: None,
            lfs_prompt: None,
            squash_prompt: None,
            squash_summary: FieldState::new(),
            squash_body: FieldState::new(),
            squash_summary_focus: cx.focus_handle(),
            squash_body_focus: cx.focus_handle(),
            stash_modal: None,
            conflict_dialog: None,
            recovery_modal: None,
            is_clone_modal_open: false,
            is_new_repo_modal_open: false,
            new_repo_name: FieldState::new(),
            new_repo_parent: FieldState::new(),
            new_repo_gitignore: true,
            is_creating_repo: false,
            new_repo_name_focus: cx.focus_handle(),
            new_repo_parent_focus: cx.focus_handle(),
            clone_url: FieldState::new(),
            clone_parent: FieldState::new(),
            is_cloning: false,
            clone_progress: None,
            clone_failure: None,
            clone_cancel: None,
            clone_url_focus: cx.focus_handle(),
            clone_parent_focus: cx.focus_handle(),
            commit_view: None,
            commit_selection: None,
            commit_wide: false,
            sidebar_drag_start: None,
            branch_field: FieldState::new(),
            branch_focus: cx.focus_handle(),
            tag_name_field: FieldState::new(),
            tag_message_field: FieldState::new(),
            tag_name_focus: cx.focus_handle(),
            tag_message_focus: cx.focus_handle(),
            cherry_prompt: None,
            cherry_field: FieldState::new(),
            cherry_focus: cx.focus_handle(),
            selection: std::collections::HashMap::new(),
            avatars: std::collections::HashMap::new(),
            avatars_pending: HashSet::new(),
            text_click_claimed: false,
            scan_errors: Vec::new(),
            watcher: None,
            scan_seq: 0,
            load_seq: 0,
            scan_in_flight: false,
            pending_scans: PendingScans::default(),
            details: DetailsStore::default(),
            file_previews: std::collections::HashMap::new(),
            file_previews_pending: std::collections::HashSet::new(),
            modal_path_focus: cx.focus_handle(),
            modal_custom_group_focus: cx.focus_handle(),
            repo_list_focus: cx.focus_handle(),
            workbench_focus: cx.focus_handle(),
            repo_search: FieldState::new(),
            repo_search_focus: cx.focus_handle(),
            summary_focus,
            repo_list_scroll,
            repo_row_bounds,
            repo_scroll_to_selection: false,
            modal_focus: cx.focus_handle(),
            last_main_focus: None,
            pending_focus: None,
            restore_focus: false,
            _quit_subscription: quit_subscription,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_backend(cx: &mut Context<Self>, backend: Backend) -> Self {
        Self::build(cx, Some(std::sync::Arc::new(backend)), None)
    }

    #[cfg(test)]
    pub(crate) fn with_backend_and_warning(
        cx: &mut Context<Self>,
        backend: Backend,
        warning: String,
    ) -> Self {
        Self::build(cx, Some(std::sync::Arc::new(backend)), Some(warning))
    }

    // ---- scanning & persistence -----------------------------------------

    /// Re-read every repo through Vantage's git engine (background thread).
    pub fn start_scan(&mut self, cx: &mut Context<Self>) {
        self.begin_scan(None, false, cx);
    }

    /// Re-read every repo without surfacing the scanning state.
    pub fn start_scan_silent(&mut self, cx: &mut Context<Self>) {
        self.begin_scan(None, true, cx);
    }

    /// Refresh whenever the app becomes active. This is deliberately silent:
    /// the current rows remain visible until the fresh snapshot arrives.
    /// When auto-fetch is enabled, focus also starts a quiet catch-up fetch
    /// once the last automatic attempt is at least a minute old.
    pub fn refresh_on_focus(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        if focus_fetch_due(self.settings.auto_fetch_minutes, self.last_auto_fetch, now) {
            self.fetch_all_quiet(cx);
        }
        if !self.settings.background_refresh {
            return;
        }
        // The running scan already reads the workspace; queueing a second full
        // scan behind it would only repeat that work.
        if self.scan_in_flight {
            self.last_focus_refresh = Some(now);
            return;
        }
        if self
            .last_focus_refresh
            .is_some_and(|last| now.duration_since(last) < Duration::from_secs(2))
        {
            return;
        }
        self.last_focus_refresh = Some(now);
        self.start_scan_silent(cx);
    }

    /// Re-read only the working trees the watcher reported as changed, leaving
    /// every other row untouched.
    pub fn start_scan_dirty(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.begin_scan(Some(roots), false, cx);
    }

    /// Queue a scan, or remember it while another one is already running.
    ///
    /// Watchers can report dirty roots many times a second during a build.
    /// Coalescing them keeps at most one follow-up scan pending, and a
    /// full-workspace request supersedes the collected roots instead of being
    /// queued behind them.
    fn begin_scan(&mut self, roots: Option<Vec<PathBuf>>, silent: bool, cx: &mut Context<Self>) {
        if self.scan_in_flight {
            self.pending_scans.push(roots, silent);
            if !silent {
                self.is_scanning = true;
                cx.notify();
            }
            return;
        }
        self.launch_scan(roots, silent, cx);
    }

    fn launch_scan(&mut self, roots: Option<Vec<PathBuf>>, silent: bool, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.scan_errors = vec!["vantage-core engine unavailable".to_string()];
            cx.notify();
            return;
        };

        self.scan_in_flight = true;
        self.scan_seq = self.scan_seq.wrapping_add(1);
        let seq = self.scan_seq;
        if !silent {
            self.is_scanning = true;
            cx.notify();
        }

        let dirty = roots.is_some();
        cx.spawn(async move |this, cx| {
            let (repositories, errors) = cx
                .background_executor()
                .spawn(async move {
                    match roots {
                        Some(roots) => backend.snapshot_subset(&roots),
                        None => backend.snapshot(),
                    }
                })
                .await;

            this.update(cx, |app, cx| {
                // A newer scan owns the state; leave it in flight for that one.
                if app.scan_seq != seq {
                    return;
                }
                app.scan_in_flight = false;
                app.is_scanning = false;
                app.scan_errors = errors;
                let updated_ids: Vec<String> =
                    repositories.iter().map(|repo| repo.id.clone()).collect();

                if dirty {
                    for repository in repositories {
                        match app.repos.iter().position(|repo| repo.id == repository.id) {
                            Some(index) => app.repos[index] = repository,
                            None => app.repos.push(repository),
                        }
                    }
                } else {
                    app.repos = repositories;

                    // Keep the configured order, then append groups only found
                    // on disk.
                    app.bind_watcher(cx);
                    app.maybe_fetch_on_launch(cx);
                }

                for repo in &app.repos {
                    if !app.groups.contains(&repo.workspace) {
                        app.groups.push(repo.workspace.clone());
                    }
                }

                if !dirty {
                    if app.active_group != "All" && !app.groups.contains(&app.active_group) {
                        app.active_group = "All".to_string();
                    }
                    if let Some(id) = app.selected_repo_id.clone() {
                        if !app.repos.iter().any(|repo| repo.id == id) {
                            app.composers.leave();
                            app.selected_repo_id = None;
                        }
                    }
                }

                app.prune_selection();
                app.details.observed(&updated_ids);
                app.refresh_selected_details(cx);
                app.invalidate_file_previews_for(&updated_ids);
                app.refresh_expanded_preview(cx);

                if let Some((roots, silent)) = app.pending_scans.take() {
                    app.launch_scan(roots, silent, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Watch every scanned working tree; a debounced poll rescans on change.
    fn bind_watcher(&mut self, cx: &mut Context<Self>) {
        if !self.settings.background_refresh {
            return;
        }
        let roots: Vec<std::path::PathBuf> = self
            .repos
            .iter()
            .filter_map(|repo| self.repo_path_opt(repo))
            .filter(|path| path.is_dir())
            .collect();

        if self.watcher.is_none() {
            match crate::watcher::RepoWatcher::new() {
                Ok(watcher) => {
                    self.watcher = Some(watcher);
                    self.poll_working_trees(cx);
                }
                Err(error) => {
                    self.show_toast(
                        format!(
                            "File watching is unavailable, so external Git changes may \
                             not refresh: {error}"
                        ),
                        cx,
                    );
                    return;
                }
            }
        }

        let errors = match self.watcher.as_mut() {
            Some(watcher) => {
                watcher.set_roots(roots);
                watcher.registration_errors().to_vec()
            }
            None => Vec::new(),
        };
        if let Some(first) = errors.first() {
            let more = errors.len().saturating_sub(1);
            let suffix = if more > 0 {
                format!(" (+{more} more)")
            } else {
                String::new()
            };
            self.show_toast(
                format!(
                    "Could not watch every repository, so external Git changes may not \
                     refresh: {first}{suffix}"
                ),
                cx,
            );
        }
    }

    fn poll_working_trees(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(700))
                .await;

            let dirty = this
                .update(cx, |app, _| {
                    let dirty = app
                        .watcher
                        .as_ref()
                        .map(|watcher| watcher.take_dirty())
                        .unwrap_or_default();
                    // Drain the queue even while background refresh is off, so
                    // old events do not replay as a burst when it is turned
                    // back on.
                    if app.settings.background_refresh {
                        dirty
                    } else {
                        Vec::new()
                    }
                })
                .unwrap_or_default();

            if dirty.is_empty() {
                continue;
            }
            let _ = this.update(cx, |app, cx| app.start_scan_dirty(dirty, cx));
        })
        .detach();
    }

    /// Persist groups and assignments into Vantage's own state file.
    ///
    /// Only rows backed by the engine are merged in: repositories that failed to
    /// scan must not overwrite the assignments already on disk, and rows that
    /// are not on screen keep their stored group.
    ///
    /// Returns whether the write landed. Failures are shown as a toast and the
    /// return value lets a caller skip its own success message.
    pub fn persist(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(backend) = self.backend.clone() else {
            self.show_toast(
                "Workspace state is unavailable; the change was not saved",
                cx,
            );
            return false;
        };
        let known = backend.repo_ids();
        sync_assignments(&self.repos, &known, &mut self.assignments);
        let result = backend.set_groups(&self.groups, &self.assignments);
        if let Some(warning) = backend.take_state_warning() {
            self.state_warning = Some(warning);
            self.state_warning_dismissed = false;
        }
        match result {
            Ok(()) => true,
            Err(error) => {
                self.show_toast(format!("Workspace changes were not saved: {error}"), cx);
                false
            }
        }
    }

    fn repo_path_opt(&self, repo: &Repository) -> Option<std::path::PathBuf> {
        if let Some(backend) = &self.backend {
            if let Some(path) = backend.repo_path(&repo.id) {
                return Some(path);
            }
        }
        let expanded = expand_home(&repo.local_path);
        expanded.is_absolute().then_some(expanded)
    }

    // ---- toasts ----------------------------------------------------------

    /// Show a short-lived informational message. Successes and hints keep the
    /// original 2.6 s lifetime.
    pub fn show_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.set_toast(Toast::info(message), cx);
    }

    /// Show a failure. Single-line errors stay for 6 s; long or multi-line Git
    /// output stays until dismissed, with copy and details actions.
    pub fn show_error_toast(&mut self, message: impl Into<String>, cx: &mut Context<Self>) {
        self.set_toast(Toast::error(message), cx);
    }

    fn set_toast(&mut self, toast: Toast, cx: &mut Context<Self>) {
        let auto_hide = toast.auto_hide_after();
        self.toast = Some(toast);
        self.toast_details_open = false;
        self.toast_copied = false;
        self.toast_seq = self.toast_seq.wrapping_add(1);
        let seq = self.toast_seq;
        cx.notify();

        let Some(duration) = auto_hide else {
            return;
        };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            this.update(cx, |this, cx| {
                // A newer toast owns the slot now; its timer must not be
                // cancelled by this older one.
                if this.toast_seq == seq {
                    this.toast = None;
                    this.toast_details_open = false;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        self.toast_seq = self.toast_seq.wrapping_add(1);
        self.toast = None;
        self.toast_details_open = false;
        self.toast_copied = false;
        cx.notify();
    }

    /// Copy the complete toast text. Long errors show a preview in the toast,
    /// so this must use the stored message rather than the clipped rendering.
    pub fn copy_toast(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self
            .toast
            .as_ref()
            .map(|toast| toast.copy_text().to_string())
        else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(message));
        self.toast_copied = true;
        cx.notify();
    }

    pub fn open_toast_details(&mut self, cx: &mut Context<Self>) {
        let Some(toast) = self.toast.as_ref() else {
            return;
        };
        if toast.is_detailed() {
            self.toast_details_open = true;
            cx.notify();
        }
    }

    pub fn close_toast_details(&mut self, cx: &mut Context<Self>) {
        self.toast_details_open = false;
        cx.notify();
    }

    // ---- derived data ----------------------------------------------------

    /// `groupedRepos` in App.tsx
    pub fn grouped_repos(&self) -> Vec<&Repository> {
        if self.active_group == "All" {
            self.repos.iter().collect()
        } else {
            self.repos
                .iter()
                .filter(|r| r.workspace == self.active_group)
                .collect()
        }
    }

    /// Visible repositories, newest activity first.
    pub fn filtered_repos(&self) -> Vec<&Repository> {
        let mut list: Vec<&Repository> = self.grouped_repos();

        if self.active_section == NavSection::Attention {
            list.retain(|r| r.needs_attention());
        }

        // The search box narrows the inventory itself, so it survives section
        // switches but never gets persisted.
        let query = self.repo_search.value.trim().to_lowercase();
        if !query.is_empty() {
            list.retain(|repo| repo_matches_search(repo, &query));
        }

        if let Some(filter) = self.summary_filter {
            list.retain(|repo| match filter {
                SummaryFilter::All => true,
                SummaryFilter::Uncommitted => !repo.uncommitted_files.is_empty(),
                SummaryFilter::Unpushed => {
                    repo.ahead_count > 0
                        || repo.behind_count > 0
                        || !repo.has_upstream
                        || repo.sync_state == RepoSyncState::Conflict
                }
                SummaryFilter::Clean => {
                    repo.uncommitted_files.is_empty()
                        && repo.ahead_count <= 0
                        && repo.behind_count <= 0
                        && repo.has_upstream
                        && repo.sync_state != RepoSyncState::Conflict
                }
                SummaryFilter::NeedsAction => !repo_is_clean(repo),
                SummaryFilter::Behind => repo.behind_count > 0,
                SummaryFilter::Ahead => repo.ahead_count > 0,
            });
        }

        match self.settings.sort {
            // Keep the scan order (persisted manual drag order).
            SortOrder::Manual => {}
            // Most recently opened first; repositories never opened fall back
            // to their newest commit activity.
            SortOrder::Recent => list.sort_by(|a, b| {
                recent_key(a)
                    .cmp(&recent_key(b))
                    .then_with(|| a.name.cmp(&b.name))
            }),
            SortOrder::Name => list.sort_by(|a, b| a.name.cmp(&b.name)),
            SortOrder::Attention => list.sort_by(|a, b| {
                attention_rank(a)
                    .cmp(&attention_rank(b))
                    .then(a.last_activity_minutes.cmp(&b.last_activity_minutes))
                    .then(a.name.cmp(&b.name))
            }),
            SortOrder::Changes => list.sort_by(|a, b| {
                let count = |repo: &Repository| {
                    let files = repo.uncommitted_files.len();
                    let churn: u32 = repo
                        .uncommitted_files
                        .iter()
                        .map(|file| file.additions.saturating_add(file.deletions))
                        .sum();
                    (files, churn)
                };
                count(b).cmp(&count(a))
            }),
        }
        list
    }

    pub fn selected_repo(&self) -> Option<&Repository> {
        self.selected_repo_id
            .as_ref()
            .and_then(|id| self.repos.iter().find(|r| &r.id == id))
    }

    /// The composer for the selected repository.
    pub fn composer(&self) -> &ComposerState {
        self.composers.active()
    }

    /// Mutable access to the selected repository's composer.
    pub fn composer_mut(&mut self) -> &mut ComposerState {
        self.composers.active_mut()
    }

    /// Whether the selected repository's inspector details are loading,
    /// failed, or ready.
    pub fn details_state(&self, repo_id: &str) -> DetailsState {
        if self.details.is_loading(repo_id) {
            DetailsState::Loading
        } else if self.details.error(repo_id).is_some() {
            DetailsState::Error
        } else {
            DetailsState::Ready
        }
    }

    /// The message from the last failed detail load for this repository.
    pub fn details_error(&self, repo_id: &str) -> Option<&str> {
        self.details.error(repo_id)
    }

    /// Retry a failed detail load for the selected repository.
    pub fn retry_details(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.selected_repo().cloned() else {
            return;
        };
        self.details.retry(&repo.id);
        self.ensure_details_for(&repo, cx);
        cx.notify();
    }

    fn apply_details_for(&mut self, repo_id: &str, details: &RepoDetails) {
        if let Some(repo) = self.repos.iter_mut().find(|repo| repo.id == repo_id) {
            repo.has_remote = details.has_remote;
            repo.stash_count = details.stash_count;
            repo.author = details.author.clone();
            repo.branches = details.branches.clone();
            repo.recent_commits = details.recent_commits.clone();
            repo.tags = details.tags.clone();
            repo.worktrees = details.worktrees.clone();
            repo.local_only_commits = details.local_only_commits.clone();
            repo.submodules = details.submodules.clone();
            repo.uses_lfs = details.lfs.uses_lfs || repo.uses_lfs;
            repo.lfs = Some(details.lfs.clone());
        }
    }

    fn clear_details_for(&mut self, repo_id: &str) {
        if let Some(repo) = self.repos.iter_mut().find(|repo| repo.id == repo_id) {
            repo.has_remote = false;
            repo.stash_count = 0;
            repo.author = None;
            repo.branches.clear();
            repo.recent_commits.clear();
            repo.tags.clear();
            repo.worktrees.clear();
            repo.submodules.clear();
            repo.lfs = None;
        }
    }

    /// Load the inspector details for `repo` once per HEAD/branch, or apply
    /// the cached copy. A request already running for this repository is not
    /// duplicated; its completion re-checks the row and starts a new load only
    /// when HEAD or the branch moved while it ran.
    fn ensure_details_for(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        if let Some(details) = self.details.cached(repo).cloned() {
            self.apply_details_for(&repo.id, &details);
            if let Some(current) = self.selected_repo().cloned() {
                self.warm_avatars_for(&current, cx);
            }
            return;
        }

        let Some((key, version)) = self.details.begin(repo) else {
            return;
        };
        let Some(backend) = self.backend.clone() else {
            self.details.finish(
                &repo.id,
                key,
                version,
                Err("Git engine unavailable".to_string()),
            );
            return;
        };

        let repo_id = repo.id.clone();
        let branch = repo.current_branch.clone();
        let has_head = repo.head_sha.is_some();
        self.clear_details_for(&repo_id);
        cx.spawn(async move |this, cx| {
            let load_id = repo_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.details(&load_id, &branch, has_head) })
                .await
                .map_err(|error| error.to_string());

            this.update(cx, |app, cx| {
                app.details.finish(&repo_id, key, version, result);
                if let Some(repo) = app.selected_repo().cloned() {
                    if repo.id == repo_id {
                        if let Some(details) = app.details.cached(&repo).cloned() {
                            app.apply_details_for(&repo.id, &details);
                            app.warm_avatars_for(&repo, cx);
                        } else {
                            // HEAD or the branch changed while the read ran;
                            // load again for the row now on screen.
                            app.ensure_details_for(&repo, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn refresh_selected_details(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.selected_repo().cloned() else {
            return;
        };
        self.ensure_details_for(&repo, cx);
    }

    /// Drop the cached details so the next scan/selection reads them again.
    pub(crate) fn invalidate_details(&mut self, repo_id: &str) {
        self.details.invalidate(repo_id);
        self.clear_details_for(repo_id);
    }

    fn warm_avatars_for(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        self.ensure_avatars(repo, cx);
    }

    /// The loaded preview for `file`, when it still matches the row's numbers
    /// and the current diff options.
    pub fn file_preview(&self, repo_id: &str, file: &ChangedFile) -> Option<&FilePreview> {
        self.file_previews
            .get(&(repo_id.to_string(), file.path.clone()))
            .filter(|preview| preview.matches(file, self.diff_options()))
    }

    /// Whether a preview request for this row is still running.
    pub fn file_preview_pending(&self, repo_id: &str, path: &str) -> bool {
        self.file_previews_pending
            .contains(&(repo_id.to_string(), path.to_string()))
    }

    /// Read one file's patch because its row was just expanded.
    ///
    /// The scan deliberately carries no patches; this is the only place a
    /// changed-file diff is read. Requests are keyed by repository and path so
    /// a second click while the first read runs does not start a duplicate.
    pub(crate) fn request_file_preview(
        &mut self,
        repo_id: String,
        file: &ChangedFile,
        cx: &mut Context<Self>,
    ) {
        if crate::views::inspector::is_image_path(&file.path) {
            return;
        }

        let key = (repo_id.clone(), file.path.clone());
        let options = self.diff_options();
        if self.file_previews_pending.contains(&key)
            || self
                .file_previews
                .get(&key)
                .is_some_and(|preview| preview.error.is_none() && preview.matches(file, options))
        {
            return;
        }

        let Some(backend) = self.backend.clone() else {
            return;
        };
        let path = file.path.clone();
        let staged = file.staged;
        let status = file.status;
        let additions = file.additions;
        let deletions = file.deletions;
        let orig_path = file.orig_path.clone();

        self.file_previews_pending.insert(key.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    backend.file_preview(
                        &repo_id,
                        &path,
                        staged,
                        status,
                        orig_path.as_deref(),
                        options,
                    )
                })
                .await;

            this.update(cx, |app, cx| {
                app.file_previews_pending.remove(&key);
                let (lines, truncated, error) = match result {
                    Ok((lines, truncated)) => (lines, truncated, None),
                    Err(error) => (Vec::new(), false, Some(error.to_string())),
                };
                let failed = error.is_some();
                app.file_previews.insert(
                    key,
                    FilePreview {
                        staged,
                        status,
                        additions,
                        deletions,
                        lines,
                        truncated,
                        error,
                        options,
                    },
                );
                // A scan may have replaced the row while this read ran; reload
                // only when the preview no longer describes the expanded file.
                // A failed read waits for the next scan or a fresh expand, so
                // one bad patch cannot spin retries.
                if !failed {
                    app.refresh_expanded_preview(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Drop previews for rows the scan just re-read. The expanded row reloads
    /// through [`Self::refresh_expanded_preview`]; every other row will load
    /// again if the user opens it.
    fn invalidate_file_previews_for(&mut self, repo_ids: &[String]) {
        if repo_ids.is_empty() {
            return;
        }
        let updated: HashSet<&str> = repo_ids.iter().map(String::as_str).collect();
        self.file_previews
            .retain(|(repo_id, _), _| !updated.contains(repo_id.as_str()));
        // Requests already running are kept: removing their key would start a
        // duplicate read, and their completion re-checks the new row anyway.
    }

    /// Reload the expanded row's preview after a scan replaced its file list.
    fn refresh_expanded_preview(&mut self, cx: &mut Context<Self>) {
        // The preview is about to be replaced, so stored line positions would
        // point at different lines. Drop them before asking for the new one.
        self.line_selection = None;
        let Some(path) = self.expanded_file.clone() else {
            return;
        };
        let Some(repo) = self.selected_repo() else {
            return;
        };
        let Some(file) = repo
            .uncommitted_files
            .iter()
            .find(|file| file.path == path)
            .cloned()
        else {
            return;
        };
        let repo_id = repo.id.clone();
        self.request_file_preview(repo_id, &file, cx);
    }

    // ---- diff viewer controls -------------------------------------------

    /// The diff options the viewer should show right now.
    pub fn diff_options(&self) -> DiffOptions {
        DiffOptions {
            ignore_whitespace: self.settings.diff_ignore_whitespace,
            context: self.settings.diff_context,
        }
    }

    /// The lines the Changes-tab patch viewer is showing for the expanded file.
    ///
    /// Uses the on-demand preview once it matches the current options, and the
    /// scan's own preview otherwise, so search always sees what the canvas
    /// paints.
    pub fn visible_diff_lines(&self) -> Option<&[PreviewLine]> {
        let repo = self.selected_repo()?;
        let path = self.expanded_file.as_deref()?;
        let file = repo
            .uncommitted_files
            .iter()
            .find(|file| file.path == path)?;
        if let Some(preview) = self.file_preview(&repo.id, file) {
            return Some(&preview.lines);
        }
        Some(&file.diff_preview)
    }

    /// Whether the in-diff search field is on screen.
    pub fn diff_search_visible(&self) -> bool {
        self.workbench_open()
            && self.inspector_tab == InspectorTab::Changes
            && !self.workbench_prs_tab
            && self.expanded_file.as_deref().is_some_and(|path| {
                self.selected_repo()
                    .and_then(|repo| repo.uncommitted_files.iter().find(|file| file.path == path))
                    .is_some_and(|file| !crate::views::inspector::is_image_path(&file.path))
            })
    }

    /// Whether the Changes-tab file filter is on screen.
    pub fn changes_filter_visible(&self) -> bool {
        self.workbench_open()
            && self.inspector_tab == InspectorTab::Changes
            && !self.workbench_prs_tab
    }

    /// Toggle `git diff -w` for the viewer and re-read the expanded patch.
    pub fn toggle_diff_ignore_whitespace(&mut self, cx: &mut Context<Self>) {
        self.settings.diff_ignore_whitespace = !self.settings.diff_ignore_whitespace;
        self.diff_search_current = 0;
        self.save_settings(cx);
        self.refresh_expanded_preview(cx);
        cx.notify();
    }

    /// Pick how much context the viewer keeps around each hunk.
    pub fn set_diff_context(&mut self, context: DiffContext, cx: &mut Context<Self>) {
        if self.settings.diff_context == context {
            return;
        }
        self.settings.diff_context = context;
        self.diff_search_current = 0;
        self.save_settings(cx);
        self.refresh_expanded_preview(cx);
        cx.notify();
    }

    /// Switch between one-column and side-by-side diff rendering.
    pub fn set_diff_view(&mut self, view: DiffView, cx: &mut Context<Self>) {
        if self.settings.diff_view == view {
            return;
        }
        self.settings.diff_view = view;
        self.diff_search_current = 0;
        self.save_settings(cx);
        cx.notify();
    }

    /// Choose how many spaces each tab expands to in the diff viewer.
    pub fn set_diff_tab_width(&mut self, width: u32, cx: &mut Context<Self>) {
        let width = if matches!(width, 2 | 4 | 8) { width } else { 4 };
        if self.settings.diff_tab_width == width {
            return;
        }
        self.settings.diff_tab_width = width;
        self.diff_search_current = 0;
        self.save_settings(cx);
        cx.notify();
    }

    /// ⌘F: put the caret in the in-diff search without disturbing its text.
    pub fn focus_diff_search(&mut self, cx: &mut Context<Self>) {
        if self.has_modal_open() || !self.diff_search_visible() {
            return;
        }
        self.pending_focus = Some(FocusTarget::Field(FieldId::DiffSearch));
        cx.notify();
    }

    pub fn clear_diff_search(&mut self, cx: &mut Context<Self>) {
        self.diff_search.clear();
        self.diff_search_current = 0;
        cx.notify();
    }

    pub fn clear_changes_filter(&mut self, cx: &mut Context<Self>) {
        self.changes_filter.clear();
        cx.notify();
    }

    /// Every occurrence of the current query in the visible patch.
    pub fn diff_matches(&self) -> Vec<crate::views::diff_search::DiffMatch> {
        self.visible_diff_lines()
            .map(|lines| {
                crate::views::diff_search::find_diff_matches_expanded(
                    lines,
                    &self.diff_search.value,
                    self.settings.diff_tab_width,
                )
            })
            .unwrap_or_default()
    }

    /// Move to the next/previous search hit, wrapping, and scroll it into view.
    pub fn step_diff_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        let matches = self.diff_matches();
        let current =
            (self.diff_search_current < matches.len()).then_some(self.diff_search_current);
        let Some(next) = next_match_index(current, matches.len(), forward) else {
            self.diff_search_current = 0;
            cx.notify();
            return;
        };
        self.diff_search_current = next;

        // The scroll handle's viewport is known after the first paint; the
        // fallback keeps keyboard navigation useful before that.
        let viewport = f32::from(self.diff_scroll.bounds().size.height);
        let viewport = if viewport > 0.0 { viewport } else { 600.0 };
        let row_height = f32::from(crate::theme::scaled_px(22.0, crate::theme::TextArea::Code));
        let view = self.settings.diff_view;
        let offset = self.visible_diff_lines().map(|lines| match view {
            DiffView::Unified => {
                diff_scroll_offset(lines, matches[next].line, row_height, viewport)
            }
            DiffView::Split => split_scroll_offset(lines, matches[next].line, row_height, viewport),
        });
        if let Some(offset) = offset {
            self.diff_scroll.set_offset(point(px(0.0), px(-offset)));
        }
        cx.notify();
    }

    // ---- actions ---------------------------------------------------------

    pub fn select_section(&mut self, section: NavSection, cx: &mut Context<Self>) {
        self.active_section = section;
        // Leaving the workbench for a dashboard section drops the workspace
        // selection, so the inventory is not drawn behind a stale repo header.
        if section != NavSection::Changes {
            self.selected_repo_id = None;
            self.expanded_file = None;
            self.line_selection = None;
            self.workbench_prs_tab = false;
            // The details drawer belongs to the overview; switching sections
            // must not leave it floating over a different view.
            self.repo_drawer_open = false;
            self.repo_drawer_mode = RepoDrawerMode::Changes;
            self.repo_drawer_closing = None;
            self.repo_drawer_close_seq = self.repo_drawer_close_seq.wrapping_add(1);
        }
        cx.notify();
    }

    /// The full-screen workspace workbench replaces the dashboard whenever a
    /// repository is open in the Changes section.
    pub fn workbench_open(&self) -> bool {
        self.active_section == NavSection::Changes && self.selected_repo().is_some()
    }

    /// Whether the filesystem watcher is running. The overview uses this for
    /// its "Live" indicator, so the label reflects a real service rather than
    /// being decorative.
    pub fn is_watching(&self) -> bool {
        self.watcher.is_some()
    }

    /// Show the repository dashboard with no filter applied.
    pub fn show_overview(&mut self, cx: &mut Context<Self>) {
        self.summary_filter = None;
        self.select_section(NavSection::Overview, cx);
    }

    /// Show the dashboard's attention view. `filtered_repos` narrows the list
    /// to repositories that need attention; the summary filter is cleared so
    /// it cannot hide those repositories.
    pub fn show_attention(&mut self, cx: &mut Context<Self>) {
        self.summary_filter = None;
        self.select_section(NavSection::Attention, cx);
    }

    /// Open the workbench for the selected repository, or fall back to the
    /// dashboard filtered to repositories with uncommitted changes.
    pub fn show_changes(&mut self, cx: &mut Context<Self>) {
        if self.selected_repo().is_none() {
            self.summary_filter = Some(SummaryFilter::Uncommitted);
        }
        self.select_section(NavSection::Changes, cx);
    }

    pub fn select_group(&mut self, group: impl Into<String>, cx: &mut Context<Self>) {
        self.active_group = group.into();
        cx.notify();
    }

    pub fn open_add_modal(&mut self, cx: &mut Context<Self>) {
        self.is_add_modal_open = true;
        self.modal_group_choice = default_group_for_new_repo(&self.active_group);
        self.modal_path.clear();
        self.modal_custom_group.clear();
        self.modal_error = None;
        self.modal_group_menu_open = false;
        self.modal_is_adding = false;
        self.reset_modal_scan();
        cx.notify();
    }

    pub fn close_add_modal(&mut self, cx: &mut Context<Self>) {
        if self.modal_is_adding {
            return;
        }
        self.is_add_modal_open = false;
        self.modal_group_menu_open = false;
        self.restore_focus = true;
        self.reset_modal_scan();
        cx.notify();
    }

    /// Drop a folder preview and invalidate any scan or picker still running.
    fn reset_modal_scan(&mut self) {
        self.modal_scan = None;
        self.modal_is_scanning = false;
        self.modal_scan_seq = self.modal_scan_seq.wrapping_add(1);
    }

    pub fn select_repo(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected_repo_id.as_deref() != Some(id.as_str()) {
            self.expanded_file = None;
            self.line_selection = None;
            self.context_menu = None;
            self.group_menu_open = false;
            self.commit_selection = None;
        }
        // Load this repository's own draft before the pane renders. Amend mode
        // is dropped for the repository we are leaving.
        self.composers.switch_to(&id);
        self.selected_repo_id = Some(id);
        if !self.settings.right_panel_open {
            self.settings.right_panel_open = true;
            self.save_settings(cx);
        }
        if let Some(repo) = self.selected_repo().cloned() {
            self.ensure_details_for(&repo, cx);
            self.ensure_avatars(&repo, cx);
        }
        cx.notify();
    }

    /// Open the repository details drawer over the overview for `id`.
    pub fn open_repo_drawer(&mut self, id: String, cx: &mut Context<Self>) {
        self.open_repo_drawer_mode(id, RepoDrawerMode::Changes, cx);
    }

    /// Open the details drawer focused on the repository's branch list.
    pub fn open_repo_branches(&mut self, id: String, cx: &mut Context<Self>) {
        self.open_repo_drawer_mode(id, RepoDrawerMode::Branches, cx);
    }

    /// Open the details drawer focused on the repository's worktrees.
    pub fn open_repo_worktrees(&mut self, id: String, cx: &mut Context<Self>) {
        self.open_repo_drawer_mode(id, RepoDrawerMode::Worktrees, cx);
    }

    fn open_repo_drawer_mode(&mut self, id: String, mode: RepoDrawerMode, cx: &mut Context<Self>) {
        self.select_repo(id, cx);
        self.repo_drawer_open = true;
        self.repo_drawer_mode = mode;
        self.repo_drawer_closing = None;
        self.repo_drawer_close_seq = self.repo_drawer_close_seq.wrapping_add(1);
        cx.notify();
    }

    /// Dismiss the details drawer and clear the tile selection ring. The
    /// overlay stays mounted for the close animation and unmounts afterwards.
    pub fn close_repo_drawer(&mut self, cx: &mut Context<Self>) {
        let was_open = self.repo_drawer_open;
        self.repo_drawer_open = false;
        let closing_id = if was_open {
            self.selected_repo_id.clone()
        } else {
            None
        };
        self.composers.leave();
        self.selected_repo_id = None;
        self.group_menu_open = false;
        self.expanded_file = None;
        self.line_selection = None;
        if let Some(id) = closing_id {
            self.repo_drawer_closing = Some(id);
            self.repo_drawer_close_seq = self.repo_drawer_close_seq.wrapping_add(1);
            let seq = self.repo_drawer_close_seq;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(
                        crate::views::dashboard::DRAWER_ANIM_MS,
                    ))
                    .await;
                this.update(cx, |app, cx| {
                    if app.repo_drawer_close_seq == seq {
                        app.repo_drawer_closing = None;
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Open a repository from the workspace rail: select it and switch the
    /// canvas to its workbench (changes column plus diff).
    pub fn open_workspace(&mut self, id: String, cx: &mut Context<Self>) {
        // The workbench already shows the working tree, so opening a
        // workspace must not also force the details panel over the canvas.
        let panel_was_open = self.settings.right_panel_open;
        let opened = id.clone();
        self.select_repo(id, cx);
        if !panel_was_open {
            self.settings.right_panel_open = false;
            self.save_settings(cx);
        }
        self.active_section = NavSection::Changes;
        self.mark_repo_opened(opened);
        cx.notify();
    }

    /// Record an open for the Recent sort: the row moves to the front now and
    /// the timestamp is persisted in the background.
    fn mark_repo_opened(&mut self, repo_id: String) {
        if let Some(repo) = self.repos.iter_mut().find(|repo| repo.id == repo_id) {
            repo.last_opened_minutes = Some(0);
        }
        if let Some(backend) = &self.backend {
            if let Err(error) = backend.touch_repo_opened(&repo_id) {
                eprintln!("failed to record the last-opened time: {error:#}");
            }
        }
    }

    /// Paths a commit from this pane would include, in list order.
    pub fn ticked_paths(&self, repo: &Repository) -> Vec<String> {
        ticked_paths(self.selection.get(&repo.id), repo)
    }

    /// How many files a commit would include, for the button and the header.
    pub fn ticked_count(&self, repo: &Repository) -> usize {
        self.ticked_paths(repo).len()
    }

    fn set_selected(&mut self, repo_id: &str, path: &str, staged: bool) {
        self.selection
            .entry(repo_id.to_string())
            .or_default()
            .insert(path.to_string(), staged);
    }

    /// Forget overrides the last scan has caught up with, so the map only ever
    /// holds choices git has not applied yet.
    fn prune_selection(&mut self) {
        for repo in &self.repos {
            let Some(overrides) = self.selection.get_mut(&repo.id) else {
                continue;
            };
            overrides.retain(|path, staged| {
                repo.uncommitted_files
                    .iter()
                    .find(|file| &file.path == path)
                    .is_some_and(|file| file.staged != *staged)
            });
        }
        self.selection.retain(|_, overrides| !overrides.is_empty());
    }

    /// The fetched GitHub photo for a commit email, when one is available.
    pub fn avatar_for(&self, email: &str) -> Option<std::sync::Arc<gpui::Image>> {
        self.avatars.get(email).cloned().flatten()
    }

    /// Load the commit-bar face and any history faces already on disk.
    ///
    /// The commit bar may resolve the machine's `gh` account because it names
    /// the identity a commit from here will use. History rows must not: their
    /// faces come from the cache and only when the commit email proves a login,
    /// so one repository selection cannot start a download per author.
    fn ensure_avatars(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        self.ensure_commit_bar_avatar(repo, cx);
        self.ensure_history_avatars(repo, cx);
    }

    /// Fetch the photo for the identity this repository will commit as.
    fn ensure_commit_bar_avatar(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        let Some(author) = repo.author.clone() else {
            return;
        };
        let Some(email) = self.claim_avatar_lookup(author.email) else {
            return;
        };
        let path = expand_home(&repo.local_path);
        let load_email = email.clone();
        cx.spawn(async move |this, cx| {
            let avatar = cx
                .background_executor()
                .spawn(async move { crate::avatar_cache::load_current(&load_email, &path) })
                .await;
            this.update(cx, |app, cx| {
                app.avatars_pending.remove(&email);
                app.avatars.insert(email, Self::avatar_image(avatar));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Read photos already cached for this repository's commit authors.
    ///
    /// This never downloads. An unproven email keeps the initials tile, and a
    /// cache miss is not retried: the fallback `gh` account belongs to this
    /// machine, not necessarily to the person who wrote the commit.
    fn ensure_history_avatars(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        let mut emails = Vec::new();
        for email in repo
            .recent_commits
            .iter()
            .map(|commit| commit.author_email.clone())
        {
            if let Some(email) = self.claim_avatar_lookup(email) {
                emails.push(email);
            }
        }
        if emails.is_empty() {
            return;
        }

        let path = expand_home(&repo.local_path);
        cx.spawn(async move |this, cx| {
            let avatars = cx
                .background_executor()
                .spawn(async move {
                    // `github.user` is repository-wide, so read it once rather
                    // than once per author.
                    let explicit = crate::avatar_cache::explicit_github_user(&path);
                    emails
                        .into_iter()
                        .map(|email| {
                            let avatar = crate::avatar_cache::cached(&email, explicit.as_deref());
                            (email, avatar)
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |app, cx| {
                for (email, avatar) in avatars {
                    app.avatars_pending.remove(&email);
                    app.avatars.insert(email, Self::avatar_image(avatar));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Mark an email as being looked up, unless it has already been handled.
    fn claim_avatar_lookup(&mut self, email: String) -> Option<String> {
        if email.trim().is_empty()
            || self.avatars.contains_key(&email)
            || self.avatars_pending.contains(&email)
        {
            return None;
        }
        self.avatars_pending.insert(email.clone());
        Some(email)
    }

    fn avatar_image(
        avatar: Option<crate::avatar_cache::Avatar>,
    ) -> Option<std::sync::Arc<gpui::Image>> {
        avatar.map(|avatar| {
            // GitHub serves PNG or JPEG depending on the uploaded avatar, so
            // the detected format is what we decode with.
            let format = match avatar.format {
                crate::avatar_cache::AvatarFormat::Png => gpui::ImageFormat::Png,
                crate::avatar_cache::AvatarFormat::Jpeg => gpui::ImageFormat::Jpeg,
                crate::avatar_cache::AvatarFormat::Gif => gpui::ImageFormat::Gif,
                crate::avatar_cache::AvatarFormat::Webp => gpui::ImageFormat::Webp,
            };
            std::sync::Arc::new(gpui::Image::from_bytes(format, avatar.bytes))
        })
    }

    pub fn toggle_right_panel(&mut self, cx: &mut Context<Self>) {
        self.settings.right_panel_open = !self.settings.right_panel_open;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn close_right_panel(&mut self, cx: &mut Context<Self>) {
        self.settings.right_panel_open = false;
        self.group_menu_open = false;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.settings.right_panel_open = false;
        self.composers.leave();
        self.selected_repo_id = None;
        self.group_menu_open = false;
        self.expanded_file = None;
        self.line_selection = None;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_refreshing {
            return;
        }
        self.is_refreshing = true;
        self.start_scan(cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(550))
                .await;
            this.update(cx, |this, cx| {
                this.is_refreshing = false;
                this.show_toast("Repository status refreshed", cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.settings.theme = if self.theme.is_dark {
            ThemeChoice::Light
        } else {
            ThemeChoice::Dark
        };
        self.theme = if self.settings.theme == ThemeChoice::Dark {
            Theme::dark()
        } else {
            Theme::light()
        };
        if self.settings.high_contrast {
            self.theme = self.theme.with_high_contrast();
        }
        self.save_settings(cx);
        cx.notify();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        self.settings.sidebar_collapsed = self.sidebar_collapsed;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.is_add_modal_open = false;
        self.modal_group_menu_open = false;
        self.is_settings_open = true;
        self.settings_section = SettingsSection::General;
        self.settings_reset_confirm = false;
        self.settings_branch_field
            .set(self.settings.default_branch.clone());
        self.settings_editor_field
            .set(self.settings.editor_command.clone());
        self.settings_alternate_editor_field
            .set(self.settings.alternate_editor_command.clone());
        self.settings_proxy_field
            .set(self.settings.git_proxy.clone());
        self.settings_shell_field
            .set(self.settings.shell_path.clone());
        self.diagnostics = Some(Diagnostics::collect(&self.state_path()));
        self.refresh_state_backups();
        self.settings_identity_scope = IdentityScope::Global;
        self.reload_settings_identity(cx);
        if self.selected_repo().is_some()
            && self.settings_identity.as_ref().is_some_and(|identity| {
                identity.local_name.is_some() || identity.local_email.is_some()
            })
        {
            self.settings_identity_scope = IdentityScope::Repo;
            self.fill_identity_fields();
        }
        cx.notify();
    }

    /// Refresh the recoverable-backup list from the state directory.
    pub fn refresh_state_backups(&mut self) {
        let Some(backend) = &self.backend else {
            self.state_backups.clear();
            return;
        };
        self.state_backups = backend.state_backups();
        self.state_data_dir = backend.state_data_dir();
    }

    /// Open Settings on the Data section, where backups are listed.
    pub fn open_data_settings(&mut self, cx: &mut Context<Self>) {
        self.open_settings(cx);
        self.settings_section = SettingsSection::Data;
        cx.notify();
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.is_settings_open = false;
        self.settings_reset_confirm = false;
        self.restore_focus = true;
        cx.notify();
    }

    pub fn state_path(&self) -> std::path::PathBuf {
        self.backend
            .as_ref()
            .map(|backend| backend.state_path())
            .unwrap_or_default()
    }

    pub fn set_theme_choice(
        &mut self,
        choice: ThemeChoice,
        appearance: WindowAppearance,
        cx: &mut Context<Self>,
    ) {
        self.settings.theme = choice;
        self.apply_theme(appearance);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn apply_theme(&mut self, appearance: WindowAppearance) {
        let theme = if self.settings.theme.is_dark(appearance) {
            Theme::dark()
        } else {
            Theme::light()
        };
        self.theme = if self.settings.high_contrast {
            theme.with_high_contrast()
        } else {
            theme
        };
    }

    /// Install the process-wide display switches (link underlines, diff
    /// markers, date format) from the current settings.
    pub fn apply_display_preferences(&mut self) {
        crate::theme::set_display_preferences(
            self.settings.link_underlines,
            self.settings.diff_markers,
        );
        self.settings.date_format.install();
    }

    /// Install the current interface, commit-list and code text sizes.
    pub fn apply_font_sizes(&mut self) {
        crate::theme::set_font_sizes(self.settings.font_sizes());
    }

    pub fn set_interface_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.settings.interface_font_size = size;
        self.apply_font_sizes();
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_commit_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.settings.commit_font_size = size;
        self.apply_font_sizes();
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_code_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        self.settings.code_font_size = size;
        self.apply_font_sizes();
        self.save_settings(cx);
        cx.notify();
    }

    pub fn on_appearance_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.apply_theme(window.appearance());
        cx.notify();
    }

    pub fn set_default_view(&mut self, view: DefaultView, cx: &mut Context<Self>) {
        self.settings.default_view = view;
        self.save_settings(cx);
        cx.notify();
    }

    /// Move one repository in the manual overview order and persist the new
    /// sequence. Dragging a card switches the sort back to Manual so the
    /// chosen arrangement stays put.
    pub fn reorder_repo(&mut self, dragged_id: &str, target_id: &str, cx: &mut Context<Self>) {
        if dragged_id == target_id {
            return;
        }
        let Some(from) = self.repos.iter().position(|repo| repo.id == dragged_id) else {
            return;
        };
        let Some(to) = self.repos.iter().position(|repo| repo.id == target_id) else {
            return;
        };
        let repo = self.repos.remove(from);
        self.repos.insert(to, repo);
        let ordered_ids: Vec<String> = self.repos.iter().map(|repo| repo.id.clone()).collect();
        if self.settings.sort != SortOrder::Manual {
            self.settings.sort = SortOrder::Manual;
            self.save_settings(cx);
        }
        if let Some(backend) = self.backend.clone() {
            let ids = ordered_ids.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { backend.reorder_repos(&ids) })
                    .await;
                this.update(cx, |app, cx| {
                    if let Err(error) = result {
                        app.show_error_toast(
                            format!("Could not save repository order: {error}"),
                            cx,
                        );
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    pub fn set_sort(&mut self, sort: SortOrder, cx: &mut Context<Self>) {
        self.settings.sort = sort;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_auto_fetch_minutes(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.settings.auto_fetch_minutes = minutes;
        self.last_auto_fetch = None;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_fetch_on_launch(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.fetch_on_launch = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_check_for_updates_on_launch(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.check_for_updates_on_launch = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_background_refresh(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.background_refresh = enabled;
        if enabled {
            self.bind_watcher(cx);
        }
        self.save_settings(cx);
        cx.notify();
    }

    /// Manual "Check for Updates" from the app menu or Settings -> About.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_state, UpdateState::Checking)
            || self.update_state.is_installing()
            || matches!(self.update_state, UpdateState::ReadyToRestart { .. })
        {
            return;
        }
        self.start_update_check(true, cx);
    }

    fn start_update_check(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.update_state = UpdateState::Checking;
        self.update_dialog_open = false;
        if manual {
            self.show_toast("Checking for updates…", cx);
        } else {
            cx.notify();
        }
        let current = crate::settings::current_version();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { crate::update_check::check_for_update(&current) })
                .await;
            this.update(cx, |app, cx| {
                app.apply_update_check_result(result, manual, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Apply a finished background check. Kept separate so tests can exercise
    /// the dialog, toast and timestamp paths without touching the network.
    pub(crate) fn apply_update_check_result(
        &mut self,
        result: Result<UpdateOutcome, String>,
        manual: bool,
        cx: &mut Context<Self>,
    ) {
        let checked_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        self.settings.last_update_check = Some(checked_at);
        self.save_settings(cx);
        match result {
            Ok(UpdateOutcome::UpToDate { latest, .. }) => {
                self.update_state = UpdateState::UpToDate {
                    latest_version: latest.version.to_string(),
                };
                self.update_dialog_open = false;
                if manual {
                    self.show_toast(
                        format!(
                            "Vantage {} is up to date",
                            crate::settings::current_version()
                        ),
                        cx,
                    );
                }
            }
            Ok(UpdateOutcome::Available { release, .. }) => {
                self.update_state = UpdateState::Available(release);
                if self.toast.is_some() {
                    self.dismiss_toast(cx);
                }
                self.update_dialog_open = true;
            }
            Err(error) => {
                self.update_state = UpdateState::Failed(error.clone());
                self.update_dialog_open = false;
                if manual {
                    self.show_error_toast(format!("Could not check for updates: {error}"), cx);
                }
            }
        }
        cx.notify();
    }

    fn maybe_check_for_updates_on_launch(&mut self, cx: &mut Context<Self>) {
        if self.did_initial_update_check {
            return;
        }
        self.did_initial_update_check = true;
        crate::updater::cleanup_stale_update_artifacts();
        if self.settings.check_for_updates_on_launch {
            self.start_update_check(false, cx);
        }
    }

    /// Start the in-app download, verification and install for the release in
    /// `update_state`. Unavailable in the release-page-only fallback.
    pub fn start_update_install(&mut self, cx: &mut Context<Self>) {
        let release = match &self.update_state {
            UpdateState::Available(release) | UpdateState::InstallFailed { release, .. } => {
                release.clone()
            }
            _ => return,
        };
        let Some(manifest) = release.update.clone() else {
            self.open_update_download(cx);
            return;
        };
        self.update_state = UpdateState::Downloading(release.clone());
        self.update_dialog_open = true;
        if self.toast.is_some() {
            self.dismiss_toast(cx);
        }
        cx.notify();

        #[cfg(test)]
        if let Some(hook) = self.update_install_hook {
            hook(self, cx);
            return;
        }

        self.spawn_update_install(release, manifest, cx);
    }

    fn spawn_update_install(
        &mut self,
        release: crate::update_check::ReleaseInfo,
        manifest: crate::updater::UpdateManifest,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let manifest_for_download = manifest.clone();
            let download = cx
                .background_executor()
                .spawn(async move {
                    crate::updater::preflight_install()?;
                    crate::updater::download_update(&manifest_for_download)
                })
                .await;
            let downloaded = match download {
                Ok(downloaded) => downloaded,
                Err(error) => {
                    this.update(cx, |app, cx| {
                        app.apply_update_install_failed(&release, error, cx)
                    })
                    .ok();
                    return;
                }
            };

            if this
                .update(cx, |app, cx| {
                    app.apply_update_install_state(UpdateState::Verifying(release.clone()), cx)
                })
                .is_err()
            {
                return;
            }

            let manifest_for_verify = manifest.clone();
            let verify = cx
                .background_executor()
                .spawn(async move {
                    let current_app = crate::updater::current_app_bundle()?;
                    crate::updater::install_archive(
                        &manifest_for_verify,
                        downloaded.archive_path(),
                        &current_app,
                        &crate::updater::SystemCommandRunner,
                    )
                })
                .await;
            let prepared = match verify {
                Ok(prepared) => prepared,
                Err(error) => {
                    this.update(cx, |app, cx| {
                        app.apply_update_install_failed(&release, error, cx)
                    })
                    .ok();
                    return;
                }
            };

            if this
                .update(cx, |app, cx| {
                    app.apply_update_install_state(UpdateState::Installing(release.clone()), cx)
                })
                .is_err()
            {
                return;
            }

            let install = cx
                .background_executor()
                .spawn(async move { crate::updater::install_prepared(prepared) })
                .await;
            match install {
                Ok(installed) => {
                    this.update(cx, |app, cx| {
                        app.apply_update_installed(release, installed.app_path, cx)
                    })
                    .ok();
                }
                Err(error) => {
                    this.update(cx, |app, cx| {
                        app.apply_update_install_failed(&release, error, cx)
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    pub(crate) fn apply_update_install_state(
        &mut self,
        state: UpdateState,
        cx: &mut Context<Self>,
    ) {
        self.update_state = state;
        self.update_dialog_open = true;
        cx.notify();
    }

    pub(crate) fn apply_update_install_failed(
        &mut self,
        release: &crate::update_check::ReleaseInfo,
        error: String,
        cx: &mut Context<Self>,
    ) {
        self.update_state = UpdateState::InstallFailed {
            release: release.clone(),
            error: error.clone(),
        };
        self.update_dialog_open = true;
        self.show_error_toast(format!("Could not install the update: {error}"), cx);
        cx.notify();
    }

    pub(crate) fn apply_update_installed(
        &mut self,
        release: crate::update_check::ReleaseInfo,
        app_path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.update_state = UpdateState::ReadyToRestart { release, app_path };
        self.update_dialog_open = true;
        if self.toast.is_some() {
            self.dismiss_toast(cx);
        }
        cx.notify();
    }

    /// Flush persisted state and launch the freshly installed bundle, then quit
    /// the running instance.
    pub fn restart_to_apply_update(&mut self, cx: &mut Context<Self>) {
        let UpdateState::ReadyToRestart { app_path, .. } = &self.update_state else {
            return;
        };
        let app_path = app_path.clone();
        self.update_relaunching = true;
        self.flush_state();
        match crate::updater::relaunch_app(&app_path) {
            Ok(()) => cx.quit(),
            Err(error) => {
                self.update_relaunching = false;
                self.show_error_toast(format!("Could not relaunch Vantage: {error}"), cx);
                cx.notify();
            }
        }
    }

    pub fn open_update_dialog(&mut self, cx: &mut Context<Self>) {
        if self.update_state.release().is_some() {
            self.update_dialog_open = true;
            cx.notify();
        }
    }

    pub fn close_update_dialog(&mut self, cx: &mut Context<Self>) {
        self.update_dialog_open = false;
        cx.notify();
    }

    pub fn open_update_download(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.update_state.release().cloned() else {
            return;
        };
        let url = release.html_url.clone();
        self.update_dialog_open = false;
        self.open_url(&url, cx);
        cx.notify();
    }

    pub fn set_confirm_discard(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.confirm_discard = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_confirm_reset(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.confirm_reset = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_confirm_branch_delete(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.confirm_branch_delete = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_link_underlines(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.link_underlines = enabled;
        self.apply_display_preferences();
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_high_contrast(
        &mut self,
        enabled: bool,
        appearance: WindowAppearance,
        cx: &mut Context<Self>,
    ) {
        self.settings.high_contrast = enabled;
        self.apply_theme(appearance);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_diff_markers(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.diff_markers = enabled;
        self.apply_display_preferences();
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_date_format(&mut self, format: DateFormat, cx: &mut Context<Self>) {
        self.settings.date_format = format;
        self.apply_display_preferences();
        // Every stored label was formatted with the old choice, so drop the
        // cached details and rescan the rows.
        let ids: Vec<String> = self.repos.iter().map(|repo| repo.id.clone()).collect();
        for id in ids {
            self.details.invalidate(&id);
        }
        self.start_scan(cx);
        self.refresh_selected_details(cx);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_sidebar_width_setting(&mut self, width: f32, cx: &mut Context<Self>) {
        self.settings.sidebar_width = width.clamp(200.0, 360.0);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_right_panel_fraction(&mut self, fraction: f32, cx: &mut Context<Self>) {
        self.settings.right_panel_fraction = fraction.clamp(0.3, 0.8);
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_pull_strategy(
        &mut self,
        strategy: vantage_core::git::refs::PullStrategy,
        cx: &mut Context<Self>,
    ) {
        self.settings.pull_strategy = strategy;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_checkout_default(&mut self, choice: CheckoutDefault, cx: &mut Context<Self>) {
        self.settings.checkout_default = choice;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_use_git_credential_manager(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.use_git_credential_manager = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_update_submodules_on_sync(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.update_submodules_on_sync = enabled;
        self.save_settings(cx);
        cx.notify();
    }

    pub fn set_remember_window(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.remember_window = enabled;
        if !enabled {
            self.settings.window_bounds = None;
        }
        self.save_settings(cx);
        cx.notify();
    }

    pub fn commit_settings_branch(&mut self, cx: &mut Context<Self>) {
        let branch = self.settings_branch_field.value.trim().to_string();
        if let Err(error) = vantage_core::state::validate_branch_name(&branch) {
            self.show_error_toast(error, cx);
            return;
        }
        self.settings.default_branch = branch;
        if self.save_settings(cx) {
            self.show_toast("Default branch saved", cx);
        }
    }

    pub fn commit_settings_editor(&mut self, cx: &mut Context<Self>) {
        let command = self.settings_editor_field.value.trim().to_string();
        if let Err(error) = vantage_core::detect::validate_editor_command(&command) {
            self.show_toast(format!("Could not save the editor: {error}"), cx);
            return;
        }
        self.settings.editor_command = command;
        self.save_settings(cx);
        self.show_toast("Editor saved", cx);
    }

    pub fn commit_settings_alternate_editor(&mut self, cx: &mut Context<Self>) {
        let command = self
            .settings_alternate_editor_field
            .value
            .trim()
            .to_string();
        if let Err(error) = vantage_core::detect::validate_editor_command(&command) {
            self.show_toast(format!("Could not save the alternate editor: {error}"), cx);
            return;
        }
        self.settings.alternate_editor_command = command;
        self.save_settings(cx);
        self.show_toast("Alternate editor saved", cx);
    }

    pub fn commit_settings_proxy(&mut self, cx: &mut Context<Self>) {
        let proxy = self.settings_proxy_field.value.trim().to_string();
        if proxy.chars().any(|c| c.is_control()) {
            self.show_toast("Could not save the proxy: remove control characters", cx);
            return;
        }
        self.settings.git_proxy = proxy;
        self.save_settings(cx);
        self.show_toast("Proxy saved", cx);
    }

    pub fn set_skip_commit_hooks(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.skip_commit_hooks = enabled;
        if self.save_settings(cx) {
            self.show_toast(
                if enabled {
                    "Commit hooks will be skipped (--no-verify)"
                } else {
                    "Commit hooks are enforced again"
                },
                cx,
            );
        }
        cx.notify();
    }

    pub fn set_load_shell_env(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.settings.load_shell_env = enabled;
        if self.save_settings(cx) {
            let loaded = self
                .backend
                .as_ref()
                .map(|backend| backend.hook_env().len())
                .unwrap_or(0);
            if enabled && loaded == 0 {
                self.show_error_toast(
                    "Could not load the shell environment; Git keeps its inherited environment",
                    cx,
                );
            } else if enabled {
                self.show_toast(
                    format!("Loaded {loaded} variables from the login shell"),
                    cx,
                );
            } else {
                self.show_toast("Shell environment loading is off", cx);
            }
        }
        cx.notify();
    }

    pub fn commit_settings_shell(&mut self, cx: &mut Context<Self>) {
        let shell = self.settings_shell_field.value.trim().to_string();
        if shell.chars().any(char::is_control) {
            self.show_error_toast("Shell path cannot contain control characters", cx);
            return;
        }
        self.settings.shell_path = shell;
        if self.save_settings(cx) {
            if self.settings.load_shell_env
                && self
                    .backend
                    .as_ref()
                    .is_some_and(|backend| backend.hook_env().is_empty())
            {
                self.show_error_toast(
                    "Could not load the shell environment from that shell; Git keeps its \
                     inherited environment",
                    cx,
                );
            } else {
                self.show_toast("Shell setting saved", cx);
            }
        }
        cx.notify();
    }

    pub fn reset_settings(&mut self, appearance: WindowAppearance, cx: &mut Context<Self>) {
        self.settings = UiSettings::default();
        self.sidebar_collapsed = false;
        self.settings_branch_field
            .set(self.settings.default_branch.clone());
        self.settings_editor_field
            .set(self.settings.editor_command.clone());
        self.settings_alternate_editor_field
            .set(self.settings.alternate_editor_command.clone());
        self.settings_proxy_field
            .set(self.settings.git_proxy.clone());
        self.settings_shell_field
            .set(self.settings.shell_path.clone());
        self.settings_reset_confirm = false;
        self.apply_theme(appearance);
        self.apply_font_sizes();
        self.apply_display_preferences();
        self.settings_identity_scope = IdentityScope::Global;
        self.reload_settings_identity(cx);
        if self.save_settings(cx) {
            self.show_toast("Preferences reset", cx);
        }
    }

    /// Re-read the Git identity and origin URL for the Settings → Git rows.
    ///
    /// Failures leave the rows empty instead of interrupting the dialog: the
    /// values may simply not exist yet (a repository with no origin).
    pub fn reload_settings_identity(&mut self, cx: &mut Context<Self>) {
        self.settings_identity = None;
        self.settings_remote_field.clear();
        let Some(backend) = self.backend.clone() else {
            self.fill_identity_fields();
            return;
        };
        let repo_id = self.selected_repo().map(|repo| repo.id.clone());
        if repo_id.is_none() {
            self.settings_identity_scope = IdentityScope::Global;
        }

        let identity = match backend.read_identity(repo_id.as_deref()) {
            Ok(identity) => Ok(identity),
            // The backend may not know a repository that only exists in the
            // view (tests, or a row whose scan failed); fall back to global.
            Err(_) if repo_id.is_some() => backend.read_identity(None),
            Err(error) => Err(error),
        };
        if let Ok(identity) = identity {
            self.settings_identity = Some(identity);
        }
        self.fill_identity_fields();

        if let Some(repo_id) = repo_id {
            if let Ok(url) = backend.remote_url(&repo_id) {
                self.settings_remote_field.set(url.unwrap_or_default());
            }
        }
        cx.notify();
    }

    /// Put the chosen scope's values into the identity fields.
    fn fill_identity_fields(&mut self) {
        let (name, email) = match (
            self.settings_identity.as_ref(),
            self.settings_identity_scope,
        ) {
            (Some(identity), IdentityScope::Repo) => {
                (identity.local_name.clone(), identity.local_email.clone())
            }
            (Some(identity), IdentityScope::Global) => {
                (identity.global_name.clone(), identity.global_email.clone())
            }
            _ => (None, None),
        };
        self.settings_identity_name.set(name.unwrap_or_default());
        self.settings_identity_email.set(email.unwrap_or_default());
    }

    pub fn set_settings_identity_scope(&mut self, scope: IdentityScope, cx: &mut Context<Self>) {
        self.settings_identity_scope = scope;
        self.fill_identity_fields();
        cx.notify();
    }

    /// Save the identity fields at the chosen scope. An empty field unsets
    /// that key, which for the repository scope restores the global value.
    pub fn commit_settings_identity(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let repo_id = self.selected_repo().map(|repo| repo.id.clone());
        if self.settings_identity_scope == IdentityScope::Repo && repo_id.is_none() {
            self.show_toast("Select a repository first", cx);
            return;
        }
        let name = self.settings_identity_name.value.trim().to_string();
        let email = self.settings_identity_email.value.trim().to_string();
        let name = (!name.is_empty()).then_some(name.as_str());
        let email = (!email.is_empty()).then_some(email.as_str());
        match backend.write_identity(
            repo_id.as_deref(),
            self.settings_identity_scope,
            name,
            email,
        ) {
            Ok(()) => {
                self.show_toast("Git author saved", cx);
                if let Some(repo_id) = repo_id {
                    self.details.invalidate(&repo_id);
                    self.refresh_selected_details(cx);
                }
                self.reload_settings_identity(cx);
            }
            Err(error) => self.show_toast(format!("Could not save the Git author: {error}"), cx),
        }
    }

    /// Drop the repository's `user.name` / `user.email` override.
    pub fn clear_settings_identity_override(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(repo_id) = self.selected_repo().map(|repo| repo.id.clone()) else {
            self.show_toast("Select a repository first", cx);
            return;
        };
        match backend.write_identity(Some(&repo_id), IdentityScope::Repo, None, None) {
            Ok(()) => {
                self.show_toast("Repository author override cleared", cx);
                self.details.invalidate(&repo_id);
                self.refresh_selected_details(cx);
                self.settings_identity_scope = IdentityScope::Global;
                self.reload_settings_identity(cx);
            }
            Err(error) => self.show_toast(format!("Could not clear the override: {error}"), cx),
        }
    }

    /// Save the origin URL for the selected repository.
    pub fn commit_settings_remote(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(repo_id) = self.selected_repo().map(|repo| repo.id.clone()) else {
            self.show_toast("Select a repository first", cx);
            return;
        };
        let url = self.settings_remote_field.value.trim().to_string();
        match backend.set_remote_url(&repo_id, &url) {
            Ok(()) => {
                self.show_toast("Remote URL saved", cx);
                self.details.invalidate(&repo_id);
                self.refresh_selected_details(cx);
                self.start_scan(cx);
                self.reload_settings_identity(cx);
            }
            Err(error) => self.show_toast(format!("Could not save the remote: {error}"), cx),
        }
    }

    pub fn save_settings(&mut self, cx: &mut Context<Self>) -> bool {
        if self.settings == self.last_saved_settings {
            return true;
        }
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        match backend.set_ui_settings(&self.settings) {
            Ok(()) => {
                self.last_saved_settings = self.settings.clone();
                true
            }
            Err(error) => {
                self.show_toast(format!("Could not save settings: {error}"), cx);
                false
            }
        }
    }

    /// Commit queued preference writes. Called on quit; a failure here has no
    /// window left to toast in, so it goes to stderr as a last resort.
    pub fn flush_state(&mut self) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if let Err(error) = backend.flush_state() {
            eprintln!("failed to save state while quitting: {error}");
        }
    }

    /// Poll the writer for problems that happen after a debounced save
    /// returned. Without this a read-only state directory would look like a
    /// successful toggle until the next launch.
    pub fn watch_state_notices(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(900))
                .await;

            let notice = this.update(cx, |app, _| {
                app.backend
                    .as_ref()
                    .and_then(|backend| backend.take_state_notice())
            });
            match notice {
                Ok(Some(message)) => {
                    if this
                        .update(cx, |app, cx| app.show_toast(message, cx))
                        .is_err()
                    {
                        break;
                    }
                }
                Ok(None) => {}
                Err(_) => break,
            }
        })
        .detach();
    }

    pub fn save_window_bounds(
        &mut self,
        bounds: gpui::Bounds<gpui::Pixels>,
        is_fullscreen: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.settings.remember_window || is_fullscreen {
            return;
        }
        self.settings.window_bounds = Some(vantage_core::state::WindowBounds {
            x: f32::from(bounds.origin.x).round() as i32,
            y: f32::from(bounds.origin.y).round() as i32,
            width: f32::from(bounds.size.width).round().max(0.0) as u32,
            height: f32::from(bounds.size.height).round().max(0.0) as u32,
        });
        self.save_settings(cx);
    }

    pub fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let Some(diagnostics) = self.diagnostics.clone() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(diagnostics.text()));
        self.show_toast("Diagnostics copied", cx);
    }

    /// Open the folder that holds `state.json` and its backups.
    pub fn open_state_data_folder(&mut self, cx: &mut Context<Self>) {
        let path = self.state_data_dir.clone();
        if path.as_os_str().is_empty() {
            self.show_toast("The data folder is unavailable", cx);
            return;
        }
        match spawn_external(vantage_core::detect::reveal_in_file_manager(&path)) {
            Ok(()) => cx.notify(),
            Err(error) => {
                self.show_error_toast(format!("Could not open the data folder: {error}"), cx)
            }
        }
    }

    /// Reveal one state backup in the platform file manager.
    pub fn reveal_state_backup(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        match spawn_external(vantage_core::detect::reveal_in_file_manager(&path)) {
            Ok(()) => cx.notify(),
            Err(error) => {
                self.show_error_toast(format!("Could not reveal the backup: {error}"), cx)
            }
        }
    }

    pub fn open_url(&mut self, url: &str, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        let result = std::process::Command::new("open").arg(url).spawn();
        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let result = std::process::Command::new("xdg-open").arg(url).spawn();

        if let Err(error) = result {
            self.show_error_toast(format!("Could not open link: {error}"), cx);
        }
    }

    /// Pull every repository that is behind its upstream, one after another.
    /// Each pull goes through [`Self::pull_repo`], so the per-repository busy
    /// guard, toast and rescan behave exactly like a single tile action.
    pub fn pull_all_repos(&mut self, cx: &mut Context<Self>) {
        let behind: Vec<Repository> = self
            .repos
            .iter()
            .filter(|repo| repo.behind_count > 0)
            .cloned()
            .collect();
        for repo in behind {
            self.pull_repo(&repo, cx);
        }
    }

    pub fn fetch_all_quiet(&mut self, cx: &mut Context<Self>) {
        if self.fetch_all_in_flight {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let ids: Vec<String> = self.repos.iter().map(|repo| repo.id.clone()).collect();
        if ids.is_empty() {
            return;
        }
        self.fetch_all_in_flight = true;
        self.last_auto_fetch = Some(Instant::now());
        let attempted = ids.len();
        let stamp_ids = ids.clone();
        cx.spawn(async move |this, cx| {
            let failures = cx
                .background_executor()
                .spawn(async move { backend.fetch_all(&ids) })
                .await;
            this.update(cx, |app, cx| {
                app.fetch_all_in_flight = false;
                // Reaching at least one remote is a real fetch; stamping when
                // every remote failed (offline, auth) would claim freshness
                // the branches do not have.
                let now = Instant::now();
                if failures.len() < attempted {
                    app.last_fetch_at = Some(now);
                }
                let failed_ids: std::collections::HashSet<String> =
                    failures.iter().map(|(id, _)| id.clone()).collect();
                // Only repositories the batch actually reached are fresh, and
                // a successful fetch clears an earlier failure marker.
                for id in &stamp_ids {
                    if !failed_ids.contains(id) {
                        app.last_fetch_by_repo.insert(id.clone(), now);
                        app.fetch_errors.remove(id);
                    }
                }
                // Background failures stay quiet on the card: a small icon
                // carries the message until the user clicks it.
                for (id, error) in failures {
                    app.fetch_errors.insert(id, friendly_git_error(&error));
                }
                app.start_scan_silent(cx);
            })
            .ok();
        })
        .detach();
    }

    pub fn start_auto_fetch(&mut self, cx: &mut Context<Self>) {
        self.start_relative_clock(cx);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(60))
                .await;

            let due = this
                .update(cx, |app, _| {
                    !app.fetch_all_in_flight
                        && auto_fetch_due(
                            app.settings.auto_fetch_minutes,
                            app.last_auto_fetch,
                            Instant::now(),
                        )
                })
                .unwrap_or(false);

            if due {
                let _ = this.update(cx, |app, cx| app.fetch_all_quiet(cx));
            }
        })
        .detach();
    }

    /// Repaint every 30 s while the overview is on screen, so relative fetch
    /// labels ("2 minutes ago") stay true without any other activity.
    pub fn start_relative_clock(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.active_section == NavSection::Overview || app.repo_drawer_open {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn maybe_fetch_on_launch(&mut self, cx: &mut Context<Self>) {
        if self.did_initial_fetch {
            return;
        }
        self.did_initial_fetch = true;
        if self.settings.fetch_on_launch {
            self.fetch_all_quiet(cx);
        }
        self.maybe_check_for_updates_on_launch(cx);
        // `fetch_all_quiet` records the launch attempt so a focus event in the
        // next minute does not start a duplicate fetch.
    }

    #[cfg(not(target_os = "macos"))]
    pub fn show_about(&mut self, cx: &mut Context<Self>) {
        self.show_toast(
            "Vantage — every repository, every branch, one dashboard",
            cx,
        );
    }

    /// Fetch the repository currently open in the inspector.
    pub fn fetch_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected_repo().cloned() {
            Some(repo) => self.fetch_repo(&repo, cx),
            None => self.show_toast("Select a repository first", cx),
        }
    }

    /// Pull the repository currently open in the inspector.
    pub fn pull_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected_repo().cloned() {
            Some(repo) => self.pull_repo(&repo, cx),
            None => self.show_toast("Select a repository first", cx),
        }
    }

    /// Pull the selected repository with an explicit rebase, regardless of the
    /// default pull strategy in Settings.
    pub fn pull_selected_with_rebase(&mut self, cx: &mut Context<Self>) {
        match self.selected_repo().cloned() {
            Some(repo) => self.pull_repo_with_strategy(&repo, PullStrategy::Rebase, cx),
            None => self.show_toast("Select a repository first", cx),
        }
    }

    /// Push the repository currently open in the inspector.
    pub fn push_selected(&mut self, cx: &mut Context<Self>) {
        match self.selected_repo().cloned() {
            Some(repo) => self.push_repo(&repo, cx),
            None => self.show_toast("Select a repository first", cx),
        }
    }

    pub fn toggle_group_collapsed(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.collapsed_groups.remove(&key) {
            self.collapsed_groups.insert(key);
        }
        cx.notify();
    }

    pub fn create_group(&mut self, name: String, cx: &mut Context<Self>) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if self
            .groups
            .iter()
            .any(|g| g.to_lowercase() == trimmed.to_lowercase())
        {
            self.show_toast(format!("Group \"{trimmed}\" already exists"), cx);
            return;
        }
        self.groups.push(trimmed.clone());
        self.active_group = trimmed.clone();
        if self.persist(cx) {
            self.show_toast(format!("Created group \"{trimmed}\""), cx);
        }
    }

    pub fn delete_group(&mut self, name: String, cx: &mut Context<Self>) {
        self.groups.retain(|g| g != &name);
        if self.repos.iter().any(|r| r.workspace == name)
            && !self.groups.iter().any(|g| g == "Ungrouped")
        {
            self.groups.push("Ungrouped".to_string());
        }
        for repo in &mut self.repos {
            if repo.workspace == name {
                repo.workspace = "Ungrouped".to_string();
            }
        }
        if self.active_group == name {
            self.active_group = "All".to_string();
        }
        if self.persist(cx) {
            self.show_toast(format!("Removed group \"{name}\""), cx);
        }
    }

    pub fn move_repo_group(&mut self, repo_id: &str, group: String, cx: &mut Context<Self>) {
        add_group_if_missing(&mut self.groups, &group);
        let mut moved = None;
        for repo in &mut self.repos {
            if repo.id == repo_id {
                repo.workspace = group.clone();
                moved = Some(repo.name.clone());
            }
        }
        if let Some(name) = moved {
            if self.persist(cx) {
                self.show_toast(format!("Moved {name} to {group}"), cx);
            }
        }
    }

    pub fn toggle_file_stage(&mut self, repo_id: &str, path: &str, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(index) = self.repos.iter().position(|repo| repo.id == repo_id) else {
            return;
        };
        let Some(target) = self.repos[index]
            .uncommitted_files
            .iter()
            .find(|file| file.path == path)
            .map(|file| !file.staged)
        else {
            return;
        };
        let root = expand_home(&self.repos[index].local_path);

        // The expanded preview no longer describes this file once its staged
        // state flips; drop any line selection in it.
        if self.expanded_file.as_deref() == Some(path) {
            self.line_selection = None;
        }

        // Apply the tick before asking git, so a checkbox never waits on a
        // process. The rescan below confirms (or corrects) it.
        if let Some(file) = self.repos[index]
            .uncommitted_files
            .iter_mut()
            .find(|file| file.path == path)
        {
            file.staged = target;
        }
        cx.notify();

        self.set_selected(repo_id, path, target);

        let id = repo_id.to_string();
        let file_path = path.to_string();
        let toast_path = file_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.set_staged(&id, &file_path, target) })
                .await;
            this.update(cx, |app, cx| {
                // A failed write is the only case that needs a re-read: the tick
                // is otherwise the user's answer and survives later scans.
                if let Err(error) = result {
                    app.show_error_toast(format!("Could not update {toast_path}: {error}"), cx);
                    app.start_scan_dirty(vec![root], cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Stage or unstage every changed file of one repository.
    ///
    /// The checkbox is "all staged"; clicking a partially staged list stages
    /// the rest, so one control both fills and clears the index.
    pub fn toggle_all_staged(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(index) = self.repos.iter().position(|repo| repo.id == repo_id) else {
            return;
        };
        let total = self.repos[index].uncommitted_files.len();
        if total == 0 {
            return;
        }
        let target = !self.repos[index]
            .uncommitted_files
            .iter()
            .all(|file| file.staged);
        let root = expand_home(&self.repos[index].local_path);

        // Every row flips side below, so any line selection drawn from the
        // expanded file is stale even if it is about to be drawn again.
        if self.repos[index]
            .uncommitted_files
            .iter()
            .any(|file| Some(file.path.as_str()) == self.expanded_file.as_deref())
        {
            self.line_selection = None;
        }

        let paths: Vec<String> = self.repos[index]
            .uncommitted_files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        for file in self.repos[index].uncommitted_files.iter_mut() {
            file.staged = target;
        }
        for path in &paths {
            self.set_selected(repo_id, path, target);
        }
        cx.notify();

        let id = repo_id.to_string();
        let verb = if target { "stage" } else { "unstage" };
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.set_all_staged(&id, target) })
                .await;
            this.update(cx, |app, cx| {
                if let Err(error) = result {
                    app.show_error_toast(format!("Could not {verb} {total} files: {error}"), cx);
                    app.start_scan_dirty(vec![root], cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn switch_branch(&mut self, repo_id: &str, branch_name: &str, cx: &mut Context<Self>) {
        self.request_checkout(
            repo_id,
            CheckoutKind::Checkout {
                branch: branch_name.to_string(),
            },
            cx,
        );
    }

    /// Begin checking out a branch or creating one from a ref, asking about
    /// uncommitted changes according to the saved default.
    fn request_checkout(&mut self, repo_id: &str, kind: CheckoutKind, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            self.show_toast(
                "The repository for this switch is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };
        match plan_checkout(&repo, self.settings.checkout_default) {
            CheckoutDecision::Direct {
                action,
                include_untracked,
            } => self.run_checkout(&repo, kind, action, include_untracked, cx),
            CheckoutDecision::Ask => {
                let choice = self
                    .settings
                    .checkout_default
                    .action()
                    .unwrap_or(DirtyAction::Leave);
                self.open_checkout_prompt(&repo, kind, None, choice, cx);
            }
        }
    }

    fn open_checkout_prompt(
        &mut self,
        repo: &Repository,
        kind: CheckoutKind,
        error: Option<String>,
        choice: DirtyAction,
        cx: &mut Context<Self>,
    ) {
        let source_branch = if repo.is_detached {
            "detached HEAD".to_string()
        } else {
            repo.current_branch.clone()
        };
        self.checkout_prompt = Some(CheckoutPrompt {
            repo_id: repo.id.clone(),
            source_branch,
            kind,
            choice,
            include_untracked: repo_has_untracked(repo),
            error,
        });
        cx.notify();
    }

    pub fn cancel_checkout_prompt(&mut self, cx: &mut Context<Self>) {
        self.checkout_prompt = None;
        self.restore_focus = true;
        cx.notify();
    }

    pub fn select_checkout_choice(&mut self, choice: DirtyAction, cx: &mut Context<Self>) {
        if let Some(prompt) = self.checkout_prompt.as_mut() {
            prompt.choice = choice;
            prompt.error = None;
        }
        cx.notify();
    }

    pub fn toggle_checkout_include_untracked(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.checkout_prompt.as_mut() {
            prompt.include_untracked = !prompt.include_untracked;
        }
        cx.notify();
    }

    pub fn submit_checkout_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.checkout_prompt.take() else {
            return;
        };
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            self.show_toast(
                "The repository for this switch is no longer in the workspace. Nothing was changed.",
                cx,
            );
            cx.notify();
            return;
        };
        self.run_checkout(
            &repo,
            prompt.kind,
            prompt.choice,
            prompt.include_untracked,
            cx,
        );
    }

    fn run_checkout(
        &mut self,
        repo: &Repository,
        kind: CheckoutKind,
        action: DirtyAction,
        include_untracked: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self.busy_repos.contains_key(&repo.id) {
            return;
        }
        self.busy_repos.insert(repo.id.clone(), RepoOp::Branch);
        self.checkout_prompt = None;
        cx.notify();

        let id = repo.id.clone();
        let repo_name = repo.name.clone();
        let source = if repo.is_detached {
            "detached HEAD".to_string()
        } else {
            repo.current_branch.clone()
        };
        let root = Some(expand_home(&repo.local_path));
        let kind_for_task = kind.clone();
        let kind_for_update = kind.clone();
        cx.spawn(async move |this, cx| {
            let task_id = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    match kind_for_task {
                        CheckoutKind::Checkout { branch } => {
                            backend.checkout_with(&task_id, &branch, action, include_untracked)
                        }
                        CheckoutKind::CreateBranch {
                            name,
                            base,
                            base_is_commit,
                        } => {
                            if base_is_commit {
                                // The SHA may have vanished while the prompt was
                                // open, so it is re-checked before the write.
                                if !backend.commit_exists(&task_id, &base)? {
                                    let short: String = base.chars().take(7).collect();
                                    return Err(anyhow::anyhow!(
                                        "Commit {short} no longer exists, so nothing was created."
                                    ));
                                }
                            } else {
                                let check = BranchPromptKind::Create { base: base.clone() };
                                validate_branch_prompt(&check, &backend.local_branches(&task_id)?)
                                    .map_err(anyhow::Error::msg)?;
                            }
                            backend.create_branch_with(
                                &task_id,
                                &name,
                                &base,
                                action,
                                include_untracked,
                            )
                        }
                    }
                })
                .await;
            this.update(cx, |app, cx| {
                app.busy_repos.remove(&id);
                match result {
                    Ok(outcome) => {
                        // The branch that detach started from is no longer the
                        // way back once the user checked something else out.
                        app.detached_from.remove(&id);
                        // The force-push hint belongs to the branch that was
                        // rewritten, not to whatever is checked out next.
                        app.force_push_hints.remove(&id);
                        app.invalidate_details(&id);
                        let message =
                            checkout_success_message(&kind_for_update, action, &source, &outcome);
                        app.show_toast(message, cx);
                    }
                    Err(error) => {
                        if action == DirtyAction::Bring && is_dirty_checkout_error(&error) {
                            if let Some(repo_now) =
                                app.repos.iter().find(|repo| repo.id == id).cloned()
                            {
                                app.open_checkout_prompt(
                                    &repo_now,
                                    kind_for_update.clone(),
                                    Some(error.to_string()),
                                    DirtyAction::Stash,
                                    cx,
                                );
                            } else {
                                app.show_error_toast(
                                    format!("Could not switch {repo_name}: {error}"),
                                    cx,
                                );
                            }
                        } else {
                            app.show_error_toast(
                                format!("Could not switch {repo_name}: {error}"),
                                cx,
                            );
                        }
                    }
                }
                match root {
                    Some(root) => app.start_scan_dirty(vec![root], cx),
                    None => app.start_scan(cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Phase 2: actually fetch, then rescan the tree.
    pub fn fetch_repo(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        let name = repo.name.clone();
        self.run_repo_op(
            repo,
            cx,
            RepoOp::Fetch,
            RepoOpReport::new(
                format!("Fetched origin for {name}"),
                format!("Fetch failed for {name}"),
            ),
            |backend, repo_id| backend.fetch(repo_id),
        );
    }

    /// `git pull` the branch this repository has checked out, reconciled with
    /// the strategy chosen in Settings → Git.
    pub fn pull_repo(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        let strategy = self.settings.pull_strategy;
        self.pull_repo_with_strategy(repo, strategy, cx);
    }

    /// `git pull` with an explicit strategy. Used by Pull and the Pull with
    /// rebase convenience action.
    pub fn pull_repo_with_strategy(
        &mut self,
        repo: &Repository,
        strategy: PullStrategy,
        cx: &mut Context<Self>,
    ) {
        let name = repo.name.clone();
        let (ok_message, fail_message) = match strategy {
            PullStrategy::Rebase => (
                format!("Pulled {} into {name} with rebase", repo.current_branch),
                format!("Pull with rebase failed for {name}"),
            ),
            PullStrategy::FastForward | PullStrategy::Merge => (
                format!("Pulled {} into {name}", repo.current_branch),
                format!("Pull failed for {name}"),
            ),
        };
        self.run_repo_op(
            repo,
            cx,
            RepoOp::Pull,
            RepoOpReport::new(ok_message, fail_message)
                .stash_retry(StashOperation::Pull { strategy }),
            move |backend, repo_id| backend.pull(repo_id, strategy),
        );
    }

    /// `git push` the branch this repository has checked out. The backend
    /// publishes the branch when it tracks nothing yet.
    pub fn push_repo(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        if let Some(reason) = repo.push_blocked_reason() {
            self.show_toast(reason, cx);
            return;
        }
        let name = repo.name.clone();
        let branch = repo.current_branch.clone();
        let publishing = !repo.has_upstream;
        let ok_message = if publishing {
            format!("Published {branch} to origin from {name}")
        } else {
            format!("Pushed {branch} to origin from {name}")
        };
        let repo_for_hint = repo.id.clone();
        self.run_repo_op(
            repo,
            cx,
            RepoOp::Push,
            RepoOpReport::new(ok_message, format!("Push failed for {name}")).on_success(
                move |app, (), _cx| {
                    // A normal push only succeeds when no force push was
                    // needed, so a stale hint can go.
                    app.force_push_hints.remove(&repo_for_hint);
                },
            ),
            |backend, repo_id| backend.push(repo_id),
        );
    }

    /// Initialize LFS for one repository from the details panel.
    pub fn initialize_lfs_for_repo(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let name = repo.name.clone();
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Lfs,
            RepoOpReport::new(
                format!("Initialized Git LFS for {name}"),
                format!("Could not initialize Git LFS for {name}"),
            ),
            |backend, id| backend.initialize_lfs(id),
        );
    }

    /// Run `git submodule update --init --recursive` for one repository.
    pub fn update_submodules(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let name = repo.name.clone();
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Submodules,
            RepoOpReport::new(
                format!("Updated submodules for {name}"),
                format!("Could not update submodules for {name}"),
            ),
            |backend, id| backend.update_submodules(id),
        );
    }

    /// Check whether a just added/cloned repository uses LFS and offer to
    /// initialize it. Repositories without LFS do nothing.
    pub fn maybe_prompt_lfs(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        if self.lfs_prompt.is_some() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let repo_id = repo.id.clone();
        let repo_name = repo.name.clone();
        cx.spawn(async move |this, cx| {
            let status_id = repo_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.lfs_status(&status_id) })
                .await;
            let Ok(info) = result else {
                return;
            };
            if !info.uses_lfs {
                return;
            }
            this.update(cx, |app, cx| {
                if app.lfs_prompt.is_some() {
                    return;
                }
                if info.missing_tool() {
                    app.show_toast(
                        format!("{repo_name} uses Git LFS, but git-lfs is not installed"),
                        cx,
                    );
                } else if info.needs_initialization() {
                    app.lfs_prompt = Some(LfsPrompt {
                        repo_id,
                        repo_name,
                        info,
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn dismiss_lfs_prompt(&mut self, cx: &mut Context<Self>) {
        self.lfs_prompt = None;
        self.restore_focus = true;
        cx.notify();
    }

    /// Initialize LFS for the repository in the prompt and pull its objects.
    pub fn confirm_lfs_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.lfs_prompt.take() else {
            return;
        };
        self.restore_focus = true;
        cx.notify();
        if let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        {
            self.run_repo_op(
                &repo,
                cx,
                RepoOp::Lfs,
                RepoOpReport::new(
                    format!("Initialized Git LFS for {}", prompt.repo_name),
                    format!("Could not initialize Git LFS for {}", prompt.repo_name),
                ),
                |backend, id| backend.initialize_lfs(id),
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let repo_id = prompt.repo_id;
        let repo_name = prompt.repo_name;
        cx.spawn(async move |this, cx| {
            let id = repo_id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.initialize_lfs(&id) })
                .await;
            this.update(cx, |app, cx| match result {
                Ok(()) => {
                    app.show_toast(format!("Initialized Git LFS for {repo_name}"), cx);
                    app.start_scan(cx);
                }
                Err(error) => app.show_error_toast(
                    format!("Could not initialize Git LFS for {repo_name}: {error}"),
                    cx,
                ),
            })
            .ok();
        })
        .detach();
    }

    /// Commit the staged files of the focused repository with the message in
    /// the composer.
    ///
    /// Only staged paths are committed, so ticking a file stays the explicit
    /// decision it is in any other git client.
    /// Whether the commit composer is on screen and can submit. The old
    /// inspector pane and the full-screen workbench both host it.
    fn composer_visible(&self) -> bool {
        if self.inspector_tab != InspectorTab::Changes {
            return false;
        }
        if self.workbench_open() {
            !self.workbench_prs_tab
        } else {
            self.settings.right_panel_open
        }
    }

    pub fn commit_selected(&mut self, cx: &mut Context<Self>) {
        self.commit_selected_inner(false, cx);
    }

    /// Commit with `confirmed_empty` set once the empty-commit confirmation
    /// was accepted.
    fn commit_selected_inner(&mut self, confirmed_empty: bool, cx: &mut Context<Self>) {
        // The composer only exists on the Changes tab of an open pane or the
        // workbench; committing from anywhere else would be an invisible action.
        if !self.composer_visible() {
            self.show_toast("Open a repository's Changes tab to commit", cx);
            return;
        }
        let Some(repo) = self.selected_repo().cloned() else {
            self.show_toast("Select a repository first", cx);
            return;
        };
        // A merge is finished by committing the resolved result; the other
        // operations are driven through the banner. While one of those owns
        // the tree, committing would build on an unfinished history.
        if repo
            .operation
            .is_some_and(|kind| kind != OperationKind::Merge)
        {
            self.show_toast(
                "Finish or abort the operation in progress before committing",
                cx,
            );
            return;
        }
        // Read this repository's own composer. The message/body captured here
        // are what the job submits, even if the selection moves on meanwhile.
        let composer = self.composer().clone();
        let message = composer.message.value.trim().to_string();
        let body = composer.body.value.trim().to_string();
        if message.is_empty() {
            self.show_toast("Write a commit message first", cx);
            return;
        }
        let paths = self.ticked_paths(&repo);
        // An amend may rewrite only the message, so a clean tree is valid
        // there. A normal commit needs a selected path unless the composer
        // explicitly opted into an empty commit.
        if paths.is_empty() && commit_needs_selected_paths(composer.amending, composer.allow_empty)
        {
            self.show_toast("Stage the files you want to commit", cx);
            return;
        }
        if paths.is_empty() && !composer.amending && !confirmed_empty {
            self.confirm = Some(ConfirmPrompt {
                title: "Create an empty commit?".to_string(),
                body: "No file is selected, so this commit records only the message. It is \
                       useful as a marker or to re-run CI, but it changes nothing in the \
                       working tree."
                    .to_string(),
                label: "Create commit",
                action: ConfirmAction::EmptyCommit {
                    repo_id: repo.id.clone(),
                },
            });
            cx.notify();
            return;
        }
        let target = composer.commit_target(&repo);

        // Trailers: a sign-off uses the identity the commit will carry. Both
        // are validated here so a bad entry never spends the composer.
        let trailers: Vec<String> = if composer.sign_off {
            match repo.author.as_ref() {
                Some(author) => vec![vantage_core::git::identity::sign_off_trailer(
                    &author.name,
                    &author.email,
                )],
                None => {
                    self.show_toast("Set your Git identity before signing off", cx);
                    return;
                }
            }
        } else {
            Vec::new()
        };
        let co_authors = composer.co_authors.clone();
        for entry in &co_authors {
            if let Err(error) = vantage_core::git::coauthors::validate_co_author(entry) {
                self.show_toast(error.message, cx);
                return;
            }
        }

        let request = CommitRequest {
            repo_id: repo.id.clone(),
            repo_name: repo.name.clone(),
            paths,
            summary: message,
            body,
            amending: composer.amending,
            target,
            co_authors,
            trailers,
            allow_empty: composer.allow_empty,
        };
        let no_verify = self.settings.skip_commit_hooks;
        self.run_commit_request(&repo, request, no_verify, cx);
    }

    /// Run a captured commit/amend request, optionally bypassing hooks.
    ///
    /// `no_verify` is only true when the user pre-enabled skipping hooks in
    /// Settings or explicitly confirmed "Commit anyway (--no-verify)" after a
    /// hook rejection. A rejected hook opens that confirmation instead of
    /// retrying automatically.
    fn run_commit_request(
        &mut self,
        repo: &Repository,
        request: CommitRequest,
        no_verify: bool,
        cx: &mut Context<Self>,
    ) {
        let name = request.repo_name.clone();
        let (op_kind, ok_message, fail_message) = if request.amending {
            (
                RepoOp::Amend,
                format!("Amended the last commit in {name}"),
                format!("Could not amend the last commit in {name}"),
            )
        } else {
            let count = request.paths.len();
            let ok = if count == 1 {
                format!("Committed 1 file to {name}")
            } else {
                format!("Committed {count} files to {name}")
            };
            (RepoOp::Commit, ok, format!("Commit failed for {name}"))
        };
        let record_repo = request.repo_id.clone();
        let record_summary = request.summary.clone();
        let previous_tip = repo.recent_commits.first().map(|commit| commit.sha.clone());
        let target_for_op = request.target.clone();
        let hook_request = request.clone();
        let auto_push = self.settings.auto_push_repos.contains(&repo.id) && repo.has_upstream;
        let report = RepoOpReport::new(ok_message, fail_message)
            .auto_push(auto_push)
            // The message is only spent once git accepted it, so a failed
            // commit leaves the composer intact for a retry.
            .on_success(move |app, short: String, _cx| {
                app.composers.clear_for(&record_repo);
                // The commit spent these ticks; the rescan reports the real
                // index state from here on.
                app.selection.remove(&record_repo);
                // A commit made from the composer also finishes a paused
                // squash merge, so its banner must not linger.
                app.pending_squash_merges.remove(&record_repo);
                app.last_commit = Some(LastCommit {
                    repo_id: record_repo,
                    short,
                    summary: record_summary,
                    previous_tip,
                });
            })
            .on_error(move |app, error| {
                if no_verify || app.confirm.is_some() {
                    return;
                }
                let Some(app_error) = find_app_error(error) else {
                    return;
                };
                if !app_error.is_hook_failure() {
                    return;
                }
                let output = app_error.output().unwrap_or_default().trim();
                let preview = prompt_output(output);
                let (title, label, kind_label) = if hook_request.amending {
                    (
                        "Hook failed — amend anyway?".to_string(),
                        "Amend anyway (--no-verify)",
                        "amend",
                    )
                } else {
                    (
                        "Hook failed — commit anyway?".to_string(),
                        "Commit anyway (--no-verify)",
                        "commit",
                    )
                };
                let body = format!(
                    "Git's {kind_label} hooks rejected this change.\n\n{preview}\n\n\
                     Continuing runs Git with --no-verify for this action only, skipping \
                     pre-commit and commit-msg hooks; signing and other checks still run. \
                     Only continue if you understand why the hook failed."
                );
                app.confirm = Some(ConfirmPrompt {
                    title,
                    body,
                    label,
                    action: ConfirmAction::BypassHook {
                        request: hook_request.clone(),
                    },
                });
            });
        let paths = request.paths.clone();
        let summary = request.summary.clone();
        let body = request.body.clone();
        let co_authors = request.co_authors.clone();
        let trailers = request.trailers.clone();
        let allow_empty = request.allow_empty;
        let amending = request.amending;
        self.run_repo_op(repo, cx, op_kind, report, move |backend, id| {
            // Refuse a job whose repository or HEAD moved after the button
            // was pressed rather than writing to a different target.
            let head = backend.head_sha(id)?;
            if let Some(refusal) = target_for_op.refusal(id, head.as_deref()) {
                return Err(anyhow::anyhow!(refusal));
            }
            let trimmed = (!body.is_empty()).then_some(body.as_str());
            if amending {
                backend.amend(id, &paths, &summary, Some(body.as_str()), no_verify)
            } else {
                backend.commit_extended(
                    id,
                    &paths,
                    &summary,
                    trimmed,
                    &co_authors,
                    &trailers,
                    allow_empty,
                    no_verify,
                )
            }
        });
    }

    pub fn nav_items(&self) -> [crate::model::NavItem; 3] {
        crate::model::nav_items(&self.repos, self.active_section)
    }

    /// Counts for the summary strip above the repository list.
    pub fn repo_summary(&self) -> RepoSummary {
        let mut summary = RepoSummary {
            total: self.repos.len(),
            ..RepoSummary::default()
        };
        for repo in &self.repos {
            if !repo.uncommitted_files.is_empty() {
                summary.uncommitted += 1;
            }
            if repo.ahead_count > 0 {
                summary.unpushed += 1;
            }
            if repo_is_clean(repo) {
                summary.clean += 1;
            }
        }
        summary
    }

    /// Show only the slice a summary item stands for; clicking it again (or a
    /// different one) changes or clears the filter.
    pub fn toggle_summary_filter(&mut self, filter: SummaryFilter, cx: &mut Context<Self>) {
        self.summary_filter = match self.summary_filter {
            Some(current) if current == filter => None,
            _ if filter == SummaryFilter::All => None,
            _ => Some(filter),
        };
        cx.notify();
    }

    /// Clear every list filter at once.
    pub fn clear_summary_filter(&mut self, cx: &mut Context<Self>) {
        self.summary_filter = None;
        cx.notify();
    }

    /// Open the context menu for a changed file at the pointer.
    pub fn open_file_menu(
        &mut self,
        repo_id: &str,
        path: &str,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenu::File {
            repo_id: repo_id.to_string(),
            path: path.to_string(),
            has_alternate: !self.settings.alternate_editor_command.trim().is_empty(),
            x,
            y,
        });
        cx.notify();
    }

    /// Open the context menu for a commit at the pointer.
    ///
    /// The amend and undo gates are computed from the live repository row, so
    /// the menu can never offer an action the model knows is unsafe.
    pub fn open_commit_menu(
        &mut self,
        repo_id: &str,
        commit: &crate::model::CommitEntry,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        let repo = self.repos.iter().find(|repo| repo.id == repo_id);
        let is_tip = repo
            .and_then(|repo| repo.recent_commits.first())
            .is_some_and(|first| first.full_sha == commit.full_sha);
        // Amend rewrites HEAD, so it is offered only for the tip and only when
        // that tip has not reached a remote.
        let can_amend = is_tip && repo.is_some_and(|repo| repo.commit_is_local_only(commit));
        let can_undo = is_tip && repo.is_some_and(Repository::can_undo_tip);
        let index = repo
            .and_then(|repo| {
                repo.recent_commits
                    .iter()
                    .position(|entry| entry.full_sha == commit.full_sha)
            })
            .unwrap_or(0);
        let (can_squash, can_move_up, can_move_down) = repo
            .map(|repo| commit_menu_flags(repo, index))
            .unwrap_or((false, false, false));
        self.context_menu = Some(ContextMenu::Commit {
            repo_id: repo_id.to_string(),
            sha: commit.full_sha.clone(),
            short: commit.sha.clone(),
            full_sha: commit.full_sha.clone(),
            subject: commit.message.clone(),
            body: commit.body.clone(),
            can_amend,
            can_undo,
            can_squash,
            can_move_up,
            can_move_down,
            x,
            y,
        });
        cx.notify();
    }

    /// Open the context menu for a tag at the pointer.
    pub fn open_tag_menu(
        &mut self,
        repo_id: &str,
        name: &str,
        has_remote: bool,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenu::Tag {
            repo_id: repo_id.to_string(),
            name: name.to_string(),
            has_remote,
            x,
            y,
        });
        cx.notify();
    }

    pub fn close_file_menu(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        cx.notify();
    }

    /// Run the action a context-menu row carries.
    ///
    /// Every action names itself, so a menu row is never matched by its English
    /// label. There is deliberately no catch-all arm: a new [`ContextAction`]
    /// fails to compile until it is handled here.
    fn run_context_action(&mut self, action: &ContextAction, cx: &mut Context<Self>) {
        match action {
            ContextAction::IgnoreFile { repo_id, path } => {
                self.ignore_file(repo_id, path, cx);
            }
            ContextAction::DiscardFile { repo_id, path } => {
                self.discard_file(repo_id, path, cx);
            }
            ContextAction::StashAll { repo_id } => self.stash_repo(repo_id, cx),
            ContextAction::RestoreStash { repo_id } => self.pop_stash(repo_id, cx),
            ContextAction::DiscardRepo { repo_id } => self.ask_discard_repo(repo_id, cx),
            ContextAction::UpdateFromDefault { repo_id } => {
                self.ask_update_from_default(repo_id, cx);
            }
            ContextAction::UpdateSubmodules { repo_id } => {
                self.update_submodules(repo_id, cx);
            }
            ContextAction::ManageStashes { repo_id } => self.open_stash_modal(repo_id, cx),
            ContextAction::RecoverChanges { repo_id } => self.open_recovery_modal(repo_id, cx),
            ContextAction::ViewOnGitHub { repo_id } => self.open_repo_page(repo_id, cx),
            ContextAction::RemoveFromList { repo_id } => self.ask_forget_repo(repo_id, cx),
            ContextAction::RevealInFinder { repo_id } => self.reveal_repo(repo_id, cx),
            ContextAction::OpenInTerminal { repo_id } => self.open_repo_terminal(repo_id, cx),
            ContextAction::OpenInEditor { repo_id } => self.open_repo_editor(repo_id, cx),
            ContextAction::RenameRepo { repo_id } => self.start_alias_prompt(repo_id, cx),
            ContextAction::OpenFileInEditor { repo_id, path } => {
                self.open_repo_file_in_editor(repo_id, path, false, cx);
            }
            ContextAction::OpenFileInAlternateEditor { repo_id, path } => {
                self.open_repo_file_in_editor(repo_id, path, true, cx);
            }
            ContextAction::CloseDetailsPanel { .. } => {
                self.context_menu = None;
                self.close_right_panel(cx);
            }
            ContextAction::CheckoutBranch { repo_id, branch } => {
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.close_file_menu(cx);
                    self.switch_branch(repo_id, branch, cx);
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::SwitchToBranch { repo_id, branch } => {
                self.close_file_menu(cx);
                self.switch_branch(repo_id, branch, cx);
            }
            ContextAction::MergeBranch { repo_id, branch } => {
                self.ask_merge_branch(repo_id, branch, cx);
            }
            ContextAction::RebaseCurrentOnto { repo_id, branch } => {
                self.ask_rebase_branch(repo_id, branch, cx);
            }
            ContextAction::SquashMergeBranch { repo_id, branch } => {
                self.ask_squash_merge(repo_id, branch, cx);
            }
            ContextAction::CompareWithCurrent { repo_id, branch } => {
                self.compare_with_branch(repo_id, branch, cx);
            }
            ContextAction::NewBranchFrom { repo_id, base } => {
                // The action belongs to the repository the menu came from, not
                // whatever is selected now.
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.start_branch_prompt(
                        repo_id,
                        BranchPromptKind::Create { base: base.clone() },
                        cx,
                    );
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::RenameCurrentBranch { repo_id, from } => {
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.start_branch_prompt(
                        repo_id,
                        BranchPromptKind::Rename { from: from.clone() },
                        cx,
                    );
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::DeleteBranch { repo_id, name } => {
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.request_branch_delete(repo_id, name.clone(), cx);
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::AmendCommit {
                repo_id,
                subject,
                body,
            } => {
                // Only the repo the menu came from can be amended, even if the
                // selection moved on.
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.begin_amend(subject, body, cx);
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::CheckoutCommit { repo_id, sha } => {
                self.ask_checkout_commit(repo_id, sha, cx);
            }
            ContextAction::CreateBranchFromCommit { repo_id, sha } => {
                let short: String = sha.chars().take(7).collect();
                self.start_branch_prompt(
                    repo_id,
                    BranchPromptKind::CreateFromCommit {
                        sha: sha.clone(),
                        short,
                    },
                    cx,
                );
            }
            ContextAction::UndoCommit { repo_id } => {
                self.ask_undo_commit(repo_id, cx);
            }
            ContextAction::CherryPickCommit { repo_id, sha } => {
                self.open_cherry_pick_for_commit(repo_id, sha, cx);
            }
            ContextAction::RevertCommit { repo_id, sha } => {
                self.revert_commit(repo_id, sha, cx);
            }
            ContextAction::ResetBranchHere { repo_id, sha } => {
                self.ask_reset_commit(repo_id, sha, cx);
            }
            ContextAction::CreateTag { repo_id, target } => {
                // Like the branch rows: the action belongs to the repository
                // the menu came from, not whatever is selected now.
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.start_tag_prompt(
                        repo_id,
                        TagPromptKind::Create {
                            target: target.clone(),
                        },
                        cx,
                    );
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::PushTag { repo_id, name } => {
                self.close_file_menu(cx);
                self.push_tag(repo_id, name, cx);
            }
            ContextAction::DeleteTag { repo_id, name } => {
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.start_tag_prompt(
                        repo_id,
                        TagPromptKind::Delete { name: name.clone() },
                        cx,
                    );
                } else {
                    self.close_file_menu(cx);
                }
            }
            ContextAction::SquashCommits { repo_id, sha } => {
                self.ask_squash_commits(repo_id, sha, cx);
            }
            ContextAction::MoveCommitUp { repo_id, sha } => {
                self.ask_move_commit(repo_id, sha, true, cx);
            }
            ContextAction::MoveCommitDown { repo_id, sha } => {
                self.ask_move_commit(repo_id, sha, false, cx);
            }
        }
    }

    /// Workspace rail width in points. A collapsed rail is not rendered, so it
    /// contributes nothing to the pane geometry.
    pub fn sidebar_width(&self) -> f32 {
        if self.sidebar_collapsed {
            0.0
        } else {
            self.settings.sidebar_width
        }
    }

    /// Pane width to render with: a commit diff borrows space from the list.
    pub fn panel_fraction(&self) -> f32 {
        if self.commit_wide && self.commit_view.is_some() {
            0.8
        } else {
            self.settings.right_panel_fraction
        }
    }

    /// Start a new asynchronous load and return the identity its result must
    /// carry back. The sequence makes two loads for the same target distinct,
    /// so an older response cannot satisfy a newer request.
    fn begin_load(&mut self, repo_id: String, kind: LoadKind) -> LoadRequest {
        self.load_seq = self.load_seq.wrapping_add(1);
        LoadRequest {
            generation: self.load_seq,
            repo_id,
            kind,
        }
    }

    /// Pane geometry for the current window, including the compact-mode
    /// thresholds the list and inspector headers use.
    pub fn dashboard_layout(&self, window: &Window) -> crate::layout::DashboardLayout {
        crate::layout::dashboard_layout(
            (f32::from(window.viewport_size().width) - crate::views::rail::RAIL_WIDTH).max(0.0),
            self.sidebar_width(),
            self.sidebar_collapsed,
            self.settings.right_panel_open,
            self.panel_fraction(),
        )
    }

    /// Open one commit: the header shows immediately, files stream in from git.
    pub fn open_commit_view(
        &mut self,
        repo: &Repository,
        commit: &crate::model::CommitEntry,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        let request = self.begin_load(
            repo.id.clone(),
            LoadKind::Commit {
                sha: commit.sha.clone(),
            },
        );
        self.commit_view = Some(CommitView::commit(request.clone(), repo, commit));

        let Some(backend) = self.backend.clone() else {
            apply_commit_result(
                self.commit_view.as_mut(),
                &request,
                Err("vantage-core engine unavailable".to_string()),
            );
            cx.notify();
            return;
        };
        let repo_id = request.repo_id.clone();
        let sha = commit.sha.clone();
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { backend.commit_files(&repo_id, &sha) })
                .await;
            let files = files.map_err(|error| format!("{error:#}"));
            this.update(cx, |app, cx| {
                if apply_commit_result(app.commit_view.as_mut(), &request, files) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Close the commit or comparison view. Any load still running for it is
    /// invalidated with the view, so a late result cannot reopen it.
    pub fn close_commit_view(&mut self, cx: &mut Context<Self>) {
        self.commit_view = None;
        self.commit_wide = false;
        cx.notify();
    }

    pub fn toggle_commit_wide(&mut self, cx: &mut Context<Self>) {
        self.commit_wide = !self.commit_wide;
        cx.notify();
    }

    pub fn select_commit_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(view) = self.commit_view.as_mut() {
            view.selected = index;
        }
        cx.notify();
    }

    /// Whether `sha` (short or full) is part of the current selection.
    pub fn commit_is_selected(&self, repo: &Repository, sha: &str) -> bool {
        let Some(selection) = self.commit_selection.as_ref() else {
            return false;
        };
        let full = repo
            .recent_commits
            .iter()
            .find(|commit| commit.full_sha == sha || commit.sha == sha)
            .map(|commit| commit.full_sha.as_str())
            .unwrap_or(sha);
        selection.contains(&repo.id, full)
    }

    /// The selected commits in the order Git must replay them: oldest first.
    pub fn selected_commit_shas(&self, repo: &Repository) -> Vec<String> {
        let Some(selection) = self.commit_selection.as_ref() else {
            return Vec::new();
        };
        if selection.repo_id != repo.id || selection.selected.is_empty() {
            return Vec::new();
        }
        repo.recent_commits
            .iter()
            .rev()
            .filter(|commit| selection.selected.contains(&commit.full_sha))
            .map(|commit| commit.full_sha.clone())
            .collect()
    }

    pub fn selected_commit_count(&self, repo: &Repository) -> usize {
        self.selected_commit_shas(repo).len()
    }

    /// Plain click selects one commit; Shift-click selects the contiguous range
    /// from the anchor to the clicked row.
    pub fn select_commit(
        &mut self,
        repo: &Repository,
        sha: &str,
        extend: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = repo
            .recent_commits
            .iter()
            .position(|commit| commit.full_sha == sha || commit.sha == sha)
        else {
            return;
        };
        let clicked = repo.recent_commits[index].full_sha.clone();
        if extend {
            let anchor = self
                .commit_selection
                .as_ref()
                .filter(|selection| selection.repo_id == repo.id)
                .and_then(|selection| selection.anchor.as_deref())
                .and_then(|anchor| {
                    repo.recent_commits
                        .iter()
                        .find(|commit| commit.full_sha == anchor)
                })
                .map(|commit| commit.full_sha.clone())
                .unwrap_or_else(|| clicked.clone());
            let anchor_index = repo
                .recent_commits
                .iter()
                .position(|commit| commit.full_sha == anchor)
                .unwrap_or(index);
            let (start, end) = if anchor_index <= index {
                (anchor_index, index)
            } else {
                (index, anchor_index)
            };
            let selected = repo.recent_commits[start..=end]
                .iter()
                .map(|commit| commit.full_sha.clone())
                .collect();
            self.commit_selection = Some(CommitSelection {
                repo_id: repo.id.clone(),
                anchor: Some(anchor),
                selected,
            });
        } else {
            let mut selected = HashSet::new();
            selected.insert(clicked.clone());
            self.commit_selection = Some(CommitSelection {
                repo_id: repo.id.clone(),
                anchor: Some(clicked),
                selected,
            });
        }
        cx.notify();
    }

    /// Tick or untick one commit from its checkbox.
    pub fn toggle_commit_selected(&mut self, repo: &Repository, sha: &str, cx: &mut Context<Self>) {
        let Some(commit) = repo
            .recent_commits
            .iter()
            .find(|commit| commit.full_sha == sha || commit.sha == sha)
        else {
            return;
        };
        let full_sha = commit.full_sha.clone();
        let selection = self
            .commit_selection
            .get_or_insert_with(|| CommitSelection {
                repo_id: repo.id.clone(),
                anchor: None,
                selected: HashSet::new(),
            });
        if selection.repo_id != repo.id {
            *selection = CommitSelection {
                repo_id: repo.id.clone(),
                anchor: None,
                selected: HashSet::new(),
            };
        }
        if selection.selected.remove(&full_sha) {
            if selection.anchor.as_deref() == Some(full_sha.as_str()) {
                selection.anchor = repo
                    .recent_commits
                    .iter()
                    .find(|commit| selection.selected.contains(&commit.full_sha))
                    .map(|commit| commit.full_sha.clone());
            }
        } else {
            selection.selected.insert(full_sha.clone());
            selection.anchor = Some(full_sha);
        }
        if selection.selected.is_empty() {
            self.commit_selection = None;
        }
        cx.notify();
    }

    pub fn clear_commit_selection(&mut self, cx: &mut Context<Self>) {
        if self.commit_selection.take().is_some() {
            cx.notify();
        }
    }

    /// Open the combined diff for the selected commits (oldest..newest). A
    /// single selection opens that commit's usual detail view.
    pub fn open_commit_range_view(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        self.context_menu = None;
        let shas = self.selected_commit_shas(repo);
        let Some(oldest) = shas.first().cloned() else {
            return;
        };
        let newest = shas.last().cloned().unwrap_or_else(|| oldest.clone());
        let count = shas.len();
        if count == 1 {
            if let Some(commit) = repo
                .recent_commits
                .iter()
                .find(|commit| commit.full_sha == oldest)
            {
                self.open_commit_view(repo, commit, cx);
                return;
            }
        }
        let request = self.begin_load(
            repo.id.clone(),
            LoadKind::Range {
                oldest: oldest.clone(),
                newest: newest.clone(),
            },
        );
        self.commit_view = Some(CommitView::range(
            request.clone(),
            repo,
            &oldest,
            &newest,
            count,
        ));
        self.inspector_tab = InspectorTab::Commits;

        let Some(backend) = self.backend.clone() else {
            apply_commit_result(
                self.commit_view.as_mut(),
                &request,
                Err("vantage-core engine unavailable".to_string()),
            );
            cx.notify();
            return;
        };
        let repo_id = repo.id.clone();
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { backend.commit_range(&repo_id, &oldest, &newest) })
                .await;
            let files = files.map_err(|error| format!("{error:#}"));
            this.update(cx, |app, cx| {
                if apply_commit_result(app.commit_view.as_mut(), &request, files) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Open the cherry-pick dialog for the commits selected in the Commits list.
    pub fn open_cherry_pick_for_selection(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        self.context_menu = None;
        let shas = self.selected_commit_shas(repo);
        if shas.is_empty() {
            self.show_toast("Select one or more commits first", cx);
            return;
        }
        self.start_cherry_pick_prompt(repo, shas, cx);
    }

    /// Right-click on a commit: if it belongs to the active selection, act on
    /// the whole selection; otherwise act on just that commit.
    pub fn open_cherry_pick_for_commit(
        &mut self,
        repo_id: &str,
        sha: &str,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let Some(commit) = repo
            .recent_commits
            .iter()
            .find(|commit| commit.full_sha == sha || commit.sha == sha)
            .cloned()
        else {
            self.show_toast("That commit is no longer in the list", cx);
            return;
        };
        let shas = if self
            .commit_selection
            .as_ref()
            .is_some_and(|selection| selection.contains(&repo.id, &commit.full_sha))
        {
            let selected = self.selected_commit_shas(&repo);
            if selected.is_empty() {
                vec![commit.full_sha]
            } else {
                selected
            }
        } else {
            vec![commit.full_sha]
        };
        self.start_cherry_pick_prompt(&repo, shas, cx);
    }

    pub fn start_cherry_pick_prompt(
        &mut self,
        repo: &Repository,
        shas: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        if shas.is_empty() {
            return;
        }
        self.cherry_field.clear();
        self.cherry_prompt = Some(CherryPickPrompt {
            repo_id: repo.id.clone(),
            shas,
            target: CherryPickTargetChoice::CurrentBranch,
        });
        cx.notify();
    }

    pub fn cancel_cherry_prompt(&mut self, cx: &mut Context<Self>) {
        self.cherry_prompt = None;
        self.cherry_field.clear();
        self.restore_focus = true;
        cx.notify();
    }

    pub fn set_cherry_target(&mut self, target: CherryPickTargetChoice, cx: &mut Context<Self>) {
        if let Some(prompt) = self.cherry_prompt.as_mut() {
            prompt.target = target;
            cx.notify();
        }
    }

    /// Confirm the cherry-pick dialog and run it off the UI thread.
    pub fn submit_cherry_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.cherry_prompt.clone() else {
            return;
        };
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            self.cherry_prompt = None;
            self.cherry_field.clear();
            self.show_toast(
                "The repository for this cherry-pick is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };
        let target = match &prompt.target {
            CherryPickTargetChoice::CurrentBranch => CherryPickTarget::Current,
            CherryPickTargetChoice::Branch(name) => CherryPickTarget::Branch(name.clone()),
            CherryPickTargetChoice::NewBranch => {
                let name = self.cherry_field.value.trim().to_string();
                if name.is_empty() {
                    self.show_toast("Type a branch name first", cx);
                    return;
                }
                CherryPickTarget::NewBranch(name)
            }
        };
        let shas = prompt.shas.clone();
        let count = shas.len();
        self.cherry_prompt = None;
        self.cherry_field.clear();
        self.restore_focus = true;
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::CherryPick,
            RepoOpReport::new(
                format!("Cherry-picked {count} commit(s)"),
                "Could not cherry-pick".to_string(),
            )
            .ok_message_with(|outcome: &CherryPickOutcome| {
                if outcome.conflicted {
                    format!(
                        "Cherry-pick stopped on conflicts in {}. Resolve them, then Continue or Abort.",
                        outcome.branch
                    )
                } else {
                    format!(
                        "Cherry-picked {} commit(s) onto {}",
                        outcome.total, outcome.branch
                    )
                }
            })
            .on_success({
                let repo_id = repo.id.clone();
                move |app, _outcome, _cx| {
                    // A rescan or switch may have moved the view to another
                    // repository while this cherry-pick ran; only clear what
                    // belongs to the repository that changed.
                    if app
                        .commit_selection
                        .as_ref()
                        .is_some_and(|selection| selection.repo_id == repo_id)
                    {
                        app.commit_selection = None;
                    }
                    if app
                        .commit_view
                        .as_ref()
                        .is_some_and(|view| view.repo_id == repo_id)
                    {
                        app.commit_view = None;
                        app.commit_wide = false;
                    }
                }
            }),
            move |backend, id| backend.cherry_pick(id, &shas, target),
        );
    }

    /// Open the actions for a repository row.
    #[allow(clippy::too_many_arguments)]
    pub fn open_repo_menu(
        &mut self,
        repo_id: &str,
        name: &str,
        uncommitted: usize,
        stashes: usize,
        with_changes: bool,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenu::Repo {
            repo_id: repo_id.to_string(),
            name: name.to_string(),
            uncommitted,
            stashes,
            with_changes,
            from_inspector: false,
            x,
            y,
        });
        cx.notify();
    }

    /// Open the inspector header's overflow menu. It is a repository menu with
    /// one extra row: the panel it was opened from can be closed from here
    /// rather than from a bare × in the header.
    #[allow(clippy::too_many_arguments)]
    pub fn open_inspector_repo_menu(
        &mut self,
        repo_id: &str,
        name: &str,
        uncommitted: usize,
        stashes: usize,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenu::Repo {
            repo_id: repo_id.to_string(),
            name: name.to_string(),
            uncommitted,
            stashes,
            with_changes: false,
            from_inspector: true,
            x,
            y,
        });
        cx.notify();
    }

    /// Put every uncommitted change aside.
    pub fn stash_repo(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Stash,
            RepoOpReport::new(
                "Stashed the working tree".to_string(),
                "Could not stash".to_string(),
            ),
            move |backend, id| backend.stash_all(id, Some("Vantage: stashed changes")),
        );
    }

    /// Bring back the newest stash.
    pub fn pop_stash(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Stash,
            RepoOpReport::new(
                "Restored the newest stash".to_string(),
                "Could not restore the stash".to_string(),
            ),
            move |backend, id| backend.stash_pop(id, 0),
        );
    }

    /// Ask before throwing away every change in a repository.
    pub fn ask_discard_repo(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let paths: Vec<String> = repo
            .uncommitted_files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let count = paths.len();
        let action = ConfirmAction::DiscardRepository {
            repo_id: repo_id.to_string(),
            paths,
        };
        if !self.settings.confirm_discard {
            self.run_confirm_action(action, cx);
            return;
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!("Discard {count} changes in {}?", repo.name),
            body: "Every uncommitted edit in this repository is thrown away. A backup of the \
                   change is kept in the repository's refs, but the files go back to the last \
                   commit."
                .to_string(),
            label: "Discard all",
            action,
        });
        cx.notify();
    }

    pub fn cancel_confirm(&mut self, cx: &mut Context<Self>) {
        self.confirm = None;
        self.restore_focus = true;
        cx.notify();
    }

    /// Offer to stash the working tree and retry an operation Git refused
    /// because of dirty changes. Nothing is stashed until the user confirms.
    pub fn open_stash_prompt(
        &mut self,
        repo_id: &str,
        operation: StashOperation,
        cx: &mut Context<Self>,
    ) {
        if self.confirm.is_some() {
            return;
        }
        let repo_name = self
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| "This repository".to_string());
        let label = operation.label();
        let title = operation.prompt_title();
        let body = format!(
            "{repo_name} cannot {label} while the working tree has uncommitted changes. \
             Vantage can stash them, then retry the {label}. The stash is kept so you can \
             restore it from Stashes later. Tracked changes are stashed; tick the box below \
             to include untracked files too."
        );
        self.confirm = Some(ConfirmPrompt {
            title,
            body,
            label: "Stash and continue",
            action: ConfirmAction::StashAndContinue {
                repo_id: repo_id.to_string(),
                operation,
                include_untracked: false,
            },
        });
        cx.notify();
    }

    /// Toggle whether a stash-and-continue confirmation also parks untracked
    /// files.
    pub fn toggle_confirm_include_untracked(&mut self, cx: &mut Context<Self>) {
        if let Some(prompt) = self.confirm.as_mut() {
            if let ConfirmAction::StashAndContinue {
                include_untracked, ..
            } = &mut prompt.action
            {
                *include_untracked = !*include_untracked;
                cx.notify();
            }
        }
    }

    /// Stash the working tree (with the confirmed untracked choice), then run
    /// the operation the dirty tree blocked.
    fn run_stash_retry(
        &mut self,
        repo: &Repository,
        operation: StashOperation,
        include_untracked: bool,
        cx: &mut Context<Self>,
    ) {
        let (op_kind, ok_message, fail_message) = match &operation {
            StashOperation::Checkout { branch } => (
                RepoOp::Checkout,
                format!("Checked out {branch} (changes stashed)"),
                format!("Checkout failed for {}", repo.name),
            ),
            StashOperation::CreateBranch { name, .. } => (
                RepoOp::Branch,
                format!(
                    "Created {name} from {} (changes stashed)",
                    repo.current_branch
                ),
                format!("Could not create {name}"),
            ),
            StashOperation::Pull { .. } => (
                RepoOp::Pull,
                format!(
                    "Pulled {} into {} (changes stashed)",
                    repo.current_branch, repo.name
                ),
                format!("Pull failed for {}", repo.name),
            ),
            StashOperation::Merge { target } => (
                RepoOp::Merge,
                format!("Merged {target} (changes stashed)"),
                format!("Could not merge {target}"),
            ),
            StashOperation::UpdateFromDefault => (
                RepoOp::Merge,
                "Updated from the default branch (changes stashed)".to_string(),
                "Could not update from the default branch".to_string(),
            ),
            StashOperation::Reset { sha } => (
                RepoOp::Merge,
                format!("Reset to {sha} (changes stashed)"),
                format!("Could not reset to {sha}"),
            ),
            StashOperation::Revert { sha } => (
                RepoOp::Revert,
                format!("Reverted {sha} (changes stashed)"),
                format!("Could not revert {sha}"),
            ),
        };
        let label = operation.label();
        let stash_message = format!("Vantage: stashed before {label}");
        let report = RepoOpReport::new(ok_message, fail_message).stash_retry(operation.clone());
        self.run_repo_op(
            repo,
            cx,
            op_kind,
            report,
            move |backend, id| match operation {
                StashOperation::Checkout { branch } => backend.checkout_with_dirty_action(
                    id,
                    &branch,
                    Some("stash"),
                    Some(&stash_message),
                    include_untracked,
                ),
                StashOperation::CreateBranch { name, base } => {
                    backend.stash_workspace(id, Some(&stash_message), include_untracked)?;
                    backend
                        .create_branch_with(id, &name, &base, DirtyAction::Bring, false)
                        .map(|_| ())
                }
                StashOperation::Pull { strategy } => {
                    backend.stash_workspace(id, Some(&stash_message), include_untracked)?;
                    backend.pull(id, strategy)
                }
                StashOperation::Merge { target } => {
                    backend.stash_workspace(id, Some(&stash_message), include_untracked)?;
                    backend.merge(id, &target).map(|_| ())
                }
                StashOperation::UpdateFromDefault => {
                    backend.stash_workspace(id, Some(&stash_message), include_untracked)?;
                    backend.update_from_default(id).map(|_| ())
                }
                StashOperation::Reset { sha } => {
                    backend.stash_workspace(id, Some(&stash_message), include_untracked)?;
                    backend.reset_to(id, &sha)
                }
                StashOperation::Revert { sha } => {
                    backend.stash_workspace(id, Some(&stash_message), include_untracked)?;
                    backend.revert(id, &sha).map(|_| ())
                }
            },
        );
    }

    /// Run whichever destructive action was confirmed.
    pub fn submit_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.confirm.take() else {
            return;
        };
        self.restore_focus = true;
        self.run_confirm_action(prompt.action, cx);
    }

    /// Execute one already-decided destructive action.
    ///
    /// Shared by the confirm dialog and the "don't ask" preference paths, so
    /// skipping a prompt can never change what the action does.
    fn run_confirm_action(&mut self, action: ConfirmAction, cx: &mut Context<Self>) {
        match action {
            ConfirmAction::MergeBranch { repo_id, target } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let target_for_op = target.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Merge,
                    RepoOpReport::new(
                        format!("Merged {target}"),
                        format!("Could not merge {target}"),
                    )
                    .stash_retry(StashOperation::Merge {
                        target: target.clone(),
                    }),
                    move |backend, id| backend.merge(id, &target_for_op).map(|_| ()),
                );
            }
            ConfirmAction::RebaseBranch { repo_id, target } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let target_for_op = target.clone();
                let target_for_message = target.clone();
                let repo_for_hint = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Rebase,
                    RepoOpReport::new(String::new(), format!("Could not rebase onto {target}"))
                        .ok_message_with(move |outcome: &RebaseOutcome| {
                            if outcome.conflicted {
                                format!(
                                    "Rebase onto {target_for_message} paused. Resolve conflicts, then Continue or Abort."
                                )
                            } else if outcome.force_push_required {
                                format!(
                                    "Rebased onto {target_for_message}. Force push required to update the remote."
                                )
                            } else {
                                format!("Rebased onto {target_for_message}.")
                            }
                        })
                        .on_success(move |app, outcome: RebaseOutcome, _cx| {
                            if outcome.force_push_required {
                                app.force_push_hints.insert(repo_for_hint.clone());
                            }
                        }),
                    move |backend, id| backend.rebase(id, &target_for_op),
                );
            }
            ConfirmAction::SquashMergeBranch {
                repo_id,
                branch,
                message,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let branch_for_op = branch.clone();
                let branch_for_message = branch.clone();
                let message_for_op = message.clone();
                let pending = PendingSquashMerge {
                    repo_id: repo_id.clone(),
                    branch,
                    message,
                };
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::SquashMerge,
                    RepoOpReport::new(
                        String::new(),
                        format!("Could not squash merge {branch_for_message}"),
                    )
                    .ok_message_with(move |conflicted: &bool| {
                        if *conflicted {
                            format!(
                                "Squash merge from {branch_for_message} paused on conflicts. Resolve them, then Continue or Abort."
                            )
                        } else {
                            format!("Squashed {branch_for_message} into the current branch.")
                        }
                    })
                    .on_success(move |app, conflicted, _cx| {
                        if conflicted {
                            app.pending_squash_merges
                                .insert(pending.repo_id.clone(), pending);
                        }
                    }),
                    move |backend, id| backend.squash_merge(id, &branch_for_op, &message_for_op),
                );
            }
            ConfirmAction::ForcePush { repo_id } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let repo_for_hint = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::ForcePush,
                    RepoOpReport::new(
                        "Force pushed with --force-with-lease".to_string(),
                        "Could not force push".to_string(),
                    )
                    .on_success(move |app, (), _cx| {
                        app.force_push_hints.remove(&repo_for_hint);
                    }),
                    move |backend, id| backend.force_push(id),
                );
            }
            ConfirmAction::AbortOperation { repo_id } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let repo_for_cleanup = repo_id.clone();
                let dialog_repo = repo_id.clone();
                // An actual merge/rebase/cherry-pick/revert owns the tree; the
                // squash bookkeeping is only consulted when none is running,
                // matching the banner's precedence.
                let squash =
                    repo.operation.is_none() && self.pending_squash_merges.contains_key(&repo_id);
                let (label, op_kind, op): (String, RepoOp, BranchAction) = if squash {
                    (
                        "Aborted the squash merge".to_string(),
                        RepoOp::Operation,
                        Box::new(move |backend, id| backend.squash_merge_abort(id)),
                    )
                } else {
                    (
                        "Aborted the operation".to_string(),
                        RepoOp::Abort,
                        Box::new(move |backend, id| backend.abort_operation(id)),
                    )
                };
                self.run_repo_op(
                    &repo,
                    cx,
                    op_kind,
                    RepoOpReport::new(label, "Could not abort the operation".to_string())
                        .on_success(move |app, (), _cx| {
                            app.pending_squash_merges.remove(&repo_for_cleanup);
                            app.force_push_hints.remove(&repo_for_cleanup);
                            if app
                                .conflict_dialog
                                .as_ref()
                                .is_some_and(|dialog| dialog.repo_id == dialog_repo)
                            {
                                app.conflict_dialog = None;
                            }
                        }),
                    op,
                );
            }
            ConfirmAction::UpdateFromDefault { repo_id } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Merge,
                    RepoOpReport::new(
                        "Updated from the default branch".to_string(),
                        "Could not update from the default branch".to_string(),
                    )
                    .stash_retry(StashOperation::UpdateFromDefault),
                    move |backend, id| backend.update_from_default(id).map(|_| ()),
                );
            }
            ConfirmAction::ResetToCommit { repo_id, sha } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Merge,
                    RepoOpReport::new(
                        format!("Reset to {sha}"),
                        format!("Could not reset to {sha}"),
                    )
                    .stash_retry(StashOperation::Reset { sha: sha.clone() }),
                    move |backend, id| backend.reset_to(id, &sha),
                );
            }
            ConfirmAction::CheckoutCommit { repo_id, sha } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let short: String = sha.chars().take(7).collect();
                // Remember where to return, unless HEAD is already detached:
                // then the existing target (if any) is still the useful one.
                let return_to = (!repo.is_detached).then(|| repo.current_branch.clone());
                let id = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Checkout,
                    RepoOpReport::new(
                        format!("Checked out {short}"),
                        format!("Could not check out {short}"),
                    )
                    .on_success(move |app, (), _cx| {
                        if let Some(branch) = return_to {
                            app.detached_from.insert(id, branch);
                        }
                    }),
                    move |backend, id| backend.checkout_commit(id, &sha),
                );
            }
            ConfirmAction::UndoCommit { repo_id, sha } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                // The row was captured when the menu opened; refuse if HEAD has
                // moved since, instead of undoing a different commit.
                let tip = repo
                    .recent_commits
                    .first()
                    .map(|commit| commit.full_sha.clone());
                if tip.as_deref() != Some(sha.as_str()) {
                    self.show_toast(
                        "The branch tip moved since this menu opened. Nothing was undone.",
                        cx,
                    );
                    return;
                }
                let short: String = sha.chars().take(7).collect();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Undo,
                    RepoOpReport::new(
                        format!("Undid {short} — its changes are back in Changes"),
                        "Could not undo the commit".to_string(),
                    )
                    .on_success(|app, (), _cx| {
                        app.last_commit = None;
                        app.inspector_tab = InspectorTab::Changes;
                    }),
                    move |backend, id| backend.undo_commit(id),
                );
            }
            ConfirmAction::StashAndContinue {
                repo_id,
                operation,
                include_untracked,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.run_stash_retry(&repo, operation, include_untracked, cx);
            }
            ConfirmAction::BypassHook { request } => {
                let Some(repo) = self
                    .repos
                    .iter()
                    .find(|repo| repo.id == request.repo_id)
                    .cloned()
                else {
                    self.show_error_toast(
                        "The repository for this commit is no longer in the workspace",
                        cx,
                    );
                    return;
                };
                self.run_commit_request(&repo, request, true, cx);
            }
            ConfirmAction::RemoveWorktree {
                repo_id,
                path,
                force,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.run_worktree_remove(&repo, path, force, cx);
            }
            ConfirmAction::PruneWorktrees { repo_id } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Worktree,
                    RepoOpReport::new(
                        "Pruned missing worktrees".to_string(),
                        "Could not prune the worktrees".to_string(),
                    ),
                    move |backend, id| backend.prune_worktrees(id).map(|_| ()),
                );
            }
            ConfirmAction::MoveCommit { repo_id, sha, up } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let short: String = sha.chars().take(7).collect();
                let direction = if up { "up" } else { "down" };
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Rewrite,
                    RepoOpReport::new(
                        format!("Moved {short} {direction}"),
                        format!("Could not move {short} {direction}"),
                    ),
                    move |backend, id| backend.move_commit(id, &sha, up).map(|_| ()),
                );
            }
            ConfirmAction::ForgetRepository { repo_id } => {
                let Some(backend) = self.backend.clone() else {
                    return;
                };
                match backend.forget(&repo_id) {
                    Ok(()) => {
                        self.repos.retain(|repo| repo.id != repo_id);
                        self.composers.forget(&repo_id);
                        if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                            self.selected_repo_id = None;
                            self.settings.right_panel_open = false;
                        }
                        let _ = &backend;
                        self.show_toast("Removed from the list", cx);
                        self.start_scan(cx);
                    }
                    Err(error) => {
                        self.show_error_toast(format!("Could not remove it: {error}"), cx)
                    }
                }
            }
            ConfirmAction::DiscardRepository { repo_id, paths } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.selection.remove(&repo_id);
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Discard,
                    RepoOpReport::new(
                        format!("Discarded {} changes", paths.len()),
                        "Could not discard the changes".to_string(),
                    ),
                    move |backend, id| backend.discard_paths(id, &paths),
                );
            }
            ConfirmAction::ResolveConflict {
                repo_id,
                path,
                side,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let resolved_path = path.clone();
                let side_name = side.label();
                let resolved_repo = repo_id;
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Resolve,
                    RepoOpReport::new(
                        format!("Resolved {resolved_path} ({side_name})"),
                        format!("Could not resolve {resolved_path}"),
                    )
                    .on_success(move |app, (), _cx| {
                        // Only the row git actually resolved leaves the list;
                        // a concurrent external resolution of another path is
                        // re-read by the rescan that follows.
                        apply_resolved_conflict(
                            app.conflict_dialog.as_mut(),
                            &resolved_repo,
                            &resolved_path,
                        );
                    }),
                    move |backend, id| backend.resolve_conflict(id, &path, side),
                );
            }
            ConfirmAction::ContinueOperation { repo_id } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let dialog_repo = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Continue,
                    RepoOpReport::new(
                        "Continued the operation".to_string(),
                        "Could not continue the operation".to_string(),
                    )
                    .on_success(move |app, (), _cx| {
                        if app
                            .conflict_dialog
                            .as_ref()
                            .is_some_and(|dialog| dialog.repo_id == dialog_repo)
                        {
                            app.conflict_dialog = None;
                        }
                    }),
                    move |backend, id| backend.continue_operation(id),
                );
            }
            ConfirmAction::DiscardLines {
                repo_id,
                path,
                selection,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                self.run_partial_lines(&repo, &path, selection, PartialAction::Discard, cx);
            }
            ConfirmAction::EmptyCommit { repo_id } => {
                if self.selected_repo_id.as_deref() == Some(repo_id.as_str()) {
                    self.commit_selected_inner(true, cx);
                }
            }
            ConfirmAction::RestoreBackup {
                repo_id,
                backup_ref,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let modal_repo = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Recover,
                    RepoOpReport::new(
                        "Restored the backup".to_string(),
                        "Could not restore the backup".to_string(),
                    )
                    .on_success(move |app, (), cx| {
                        app.reload_recovery_modal(&modal_repo, cx);
                    }),
                    move |backend, id| backend.restore_backup(id, &backup_ref),
                );
            }
            ConfirmAction::DeleteBackup {
                repo_id,
                backup_ref,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let modal_repo = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Recover,
                    RepoOpReport::new(
                        "Deleted the backup".to_string(),
                        "Could not delete the backup".to_string(),
                    )
                    .on_success(move |app, (), cx| {
                        app.reload_recovery_modal(&modal_repo, cx);
                    }),
                    move |backend, id| backend.delete_backup(id, &backup_ref),
                );
            }
            ConfirmAction::PruneBackups { repo_id } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let modal_repo = repo_id.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Recover,
                    RepoOpReport::new(
                        "Pruned backups older than 30 days".to_string(),
                        "Could not prune old backups".to_string(),
                    )
                    .on_success(move |app, (), cx| {
                        app.reload_recovery_modal(&modal_repo, cx);
                    }),
                    move |backend, id| backend.prune_backups(id).map(|_| ()),
                );
            }
            ConfirmAction::RestoreTrash {
                repo_id,
                trash_id,
                original_path,
                overwrite,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let modal_repo = repo_id.clone();
                let label = original_path.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Recover,
                    RepoOpReport::new(
                        format!("Restored {label}"),
                        format!("Could not restore {label}"),
                    )
                    .on_success(move |app, (), cx| {
                        app.reload_recovery_modal(&modal_repo, cx);
                    }),
                    move |backend, id| {
                        backend.restore_trash(id, &trash_id, &original_path, overwrite)
                    },
                );
            }
            ConfirmAction::DeleteTrash {
                repo_id,
                trash_id,
                original_path,
            } => {
                let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
                    return;
                };
                let modal_repo = repo_id.clone();
                let label = original_path.clone();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Recover,
                    RepoOpReport::new(
                        format!("Deleted trashed {label}"),
                        format!("Could not delete trashed {label}"),
                    )
                    .on_success(move |app, (), cx| {
                        app.reload_recovery_modal(&modal_repo, cx);
                    }),
                    move |backend, id| backend.delete_trash(id, &trash_id, &original_path),
                );
            }
        }
        cx.notify();
    }

    /// Remove a repository from the list, keeping its folder.
    pub fn ask_forget_repo(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Remove {} from the list?", repo.name),
            body: "The folder and its Git history stay exactly as they are; Vantage just \
                   stops watching it. Add it again any time."
                .to_string(),
            label: "Remove",
            action: ConfirmAction::ForgetRepository {
                repo_id: repo_id.to_string(),
            },
        });
        cx.notify();
    }

    /// Open the stash list for a repository. The dialog opens immediately in a
    /// loading state, so closing it before git answers cannot bring it back.
    pub fn open_stash_modal(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let request = self.begin_load(repo_id.to_string(), LoadKind::Stashes);
        self.stash_modal = Some(StashModal::loading(request.clone(), repo_id));
        let Some(backend) = self.backend.clone() else {
            apply_stash_result(
                self.stash_modal.as_mut(),
                &request,
                Err("vantage-core engine unavailable".to_string()),
            );
            cx.notify();
            return;
        };
        let load_id = request.repo_id.clone();
        cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move { backend.stashes(&load_id) })
                .await;
            let entries = entries.map_err(|error| format!("{error:#}"));
            this.update(cx, |app, cx| {
                if apply_stash_result(app.stash_modal.as_mut(), &request, entries) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn close_stash_modal(&mut self, cx: &mut Context<Self>) {
        self.stash_modal = None;
        self.restore_focus = true;
        cx.notify();
    }

    /// Open the recovery browser for one repository: its backup refs and
    /// trashed untracked files. It opens in a loading state immediately, so a
    /// late result cannot reopen a dialog the user already closed.
    pub fn open_recovery_modal(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let request = self.begin_load(repo_id.to_string(), LoadKind::Recovery);
        self.recovery_modal = Some(RecoveryModal::loading(request.clone(), repo_id));
        self.spawn_recovery_load(request, cx);
        cx.notify();
    }

    pub fn close_recovery_modal(&mut self, cx: &mut Context<Self>) {
        self.recovery_modal = None;
        self.restore_focus = true;
        cx.notify();
    }

    fn spawn_recovery_load(&mut self, request: LoadRequest, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            apply_recovery_result(
                self.recovery_modal.as_mut(),
                &request,
                Err("vantage-core engine unavailable".to_string()),
            );
            return;
        };
        let load_id = request.repo_id.clone();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move { backend.recovery(&load_id) })
                .await;
            let loaded = loaded.map_err(|error| format!("{error:#}"));
            this.update(cx, |app, cx| {
                if apply_recovery_result(app.recovery_modal.as_mut(), &request, loaded) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Refresh the recovery browser after a restore/delete while it stays open.
    fn reload_recovery_modal(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let matches = self
            .recovery_modal
            .as_ref()
            .is_some_and(|modal| modal.repo_id == repo_id);
        if !matches {
            return;
        }
        let request = self.begin_load(repo_id.to_string(), LoadKind::Recovery);
        if let Some(modal) = self.recovery_modal.as_mut() {
            modal.request = request.clone();
            modal.loading = true;
            modal.error = None;
        }
        self.spawn_recovery_load(request, cx);
        cx.notify();
    }

    /// Ask before restoring one backup. History backups reset tracked files and
    /// require a clean tree; discard backups only put back what they captured.
    pub fn ask_restore_backup(
        &mut self,
        repo_id: &str,
        backup: &vantage_core::state::BackupInfo,
        cx: &mut Context<Self>,
    ) {
        let history = matches!(
            backup.kind.as_str(),
            "reset" | "amend" | "undo" | "squash" | "reorder"
        );
        let body = if history {
            format!(
                "Restoring this {} backup moves HEAD back to the backed-up commit and resets tracked files. \
                 The working tree must be clean: commit, stash, or discard uncommitted changes first.",
                backup.kind
            )
        } else if backup.kind == "discard" {
            "Restoring this discard backup puts the discarded file contents back in the working tree. \
             Newer uncommitted edits to those files are replaced; trashed untracked files move back when their path is free."
                .to_string()
        } else {
            "This restores the repository state captured by the backup.".to_string()
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Restore this {} backup?", backup.kind),
            body,
            label: "Restore",
            action: ConfirmAction::RestoreBackup {
                repo_id: repo_id.to_string(),
                backup_ref: backup.r#ref.clone(),
            },
        });
        cx.notify();
    }

    pub fn ask_delete_backup(
        &mut self,
        repo_id: &str,
        backup: &vantage_core::state::BackupInfo,
        cx: &mut Context<Self>,
    ) {
        self.confirm = Some(ConfirmPrompt {
            title: "Delete this backup?".to_string(),
            body: format!(
                "This permanently removes the {} backup \"{}\" and any trashed files it holds. It cannot be undone.",
                backup.kind, backup.description
            ),
            label: "Delete",
            action: ConfirmAction::DeleteBackup {
                repo_id: repo_id.to_string(),
                backup_ref: backup.r#ref.clone(),
            },
        });
        cx.notify();
    }

    pub fn ask_prune_backups(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.confirm = Some(ConfirmPrompt {
            title: "Prune old backups?".to_string(),
            body: "Removes backups older than 30 days, including any trashed files they hold. \
                   Newer backups stay."
                .to_string(),
            label: "Prune",
            action: ConfirmAction::PruneBackups {
                repo_id: repo_id.to_string(),
            },
        });
        cx.notify();
    }

    pub fn ask_restore_trash(
        &mut self,
        repo_id: &str,
        entry: &vantage_core::state::TrashEntry,
        cx: &mut Context<Self>,
    ) {
        let (title, body, label) = if entry.destination_exists {
            (
                format!("Overwrite {}?", entry.original_path),
                format!(
                    "A file already exists at {}. Restoring the trashed copy replaces it.",
                    entry.original_path
                ),
                "Overwrite",
            )
        } else {
            (
                format!("Restore {}?", entry.original_path),
                format!(
                    "The trashed file moves back to {} in the repository.",
                    entry.original_path
                ),
                "Restore",
            )
        };
        self.confirm = Some(ConfirmPrompt {
            title,
            body,
            label,
            action: ConfirmAction::RestoreTrash {
                repo_id: repo_id.to_string(),
                trash_id: entry.id.clone(),
                original_path: entry.original_path.clone(),
                overwrite: entry.destination_exists,
            },
        });
        cx.notify();
    }

    pub fn ask_delete_trash(
        &mut self,
        repo_id: &str,
        entry: &vantage_core::state::TrashEntry,
        cx: &mut Context<Self>,
    ) {
        self.confirm = Some(ConfirmPrompt {
            title: format!("Delete trashed {}?", entry.original_path),
            body: "The trashed copy is permanently deleted and cannot be restored.".to_string(),
            label: "Delete",
            action: ConfirmAction::DeleteTrash {
                repo_id: repo_id.to_string(),
                trash_id: entry.id.clone(),
                original_path: entry.original_path.clone(),
            },
        });
        cx.notify();
    }

    /// Reveal the repository's trash folder in the platform file manager.
    pub fn open_trash_folder(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            self.show_error_toast("The Git engine is unavailable.".to_string(), cx);
            return;
        };
        match backend.trash_dir(repo_id) {
            Ok(path) => match spawn_external(vantage_core::detect::reveal_in_file_manager(&path)) {
                Ok(()) => cx.notify(),
                Err(error) => {
                    self.show_error_toast(format!("Could not open the trash folder: {error}"), cx)
                }
            },
            Err(error) => {
                self.show_error_toast(format!("Could not find the trash folder: {error:#}"), cx)
            }
        }
    }

    /// Apply a stash and drop it, then rescan.
    pub fn pop_stash_entry(&mut self, index: u32, cx: &mut Context<Self>) {
        let Some(modal) = self.stash_modal.clone() else {
            return;
        };
        self.stash_modal = None;
        self.restore_focus = true;
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == modal.repo_id)
            .cloned()
        else {
            return;
        };
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Stash,
            RepoOpReport::new(
                format!("Restored stash@{index}"),
                format!("Could not restore stash@{index}"),
            ),
            move |backend, id| backend.stash_pop(id, index),
        );
    }

    /// Throw a stash away without applying it.
    pub fn drop_stash_entry(&mut self, index: u32, cx: &mut Context<Self>) {
        let Some(modal) = self.stash_modal.clone() else {
            return;
        };
        self.stash_modal = None;
        self.restore_focus = true;
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == modal.repo_id)
            .cloned()
        else {
            return;
        };
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Stash,
            RepoOpReport::new(
                format!("Dropped stash@{index}"),
                format!("Could not drop stash@{index}"),
            ),
            move |backend, id| backend.stash_drop(id, index),
        );
    }

    // ---- conflict resolution --------------------------------------------

    /// Open the conflict list for a repository. The dialog opens immediately in
    /// a loading state, so closing it before git answers cannot bring it back.
    pub fn open_conflict_dialog(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let request = self.begin_load(repo.id.clone(), LoadKind::Conflicts);
        self.conflict_dialog = Some(ConflictDialog::loading(request.clone(), &repo.id));
        let Some(backend) = self.backend.clone() else {
            apply_conflict_result(
                self.conflict_dialog.as_mut(),
                &request,
                Err("vantage-core engine unavailable".to_string()),
            );
            cx.notify();
            return;
        };
        let load_id = request.repo_id.clone();
        cx.spawn(async move |this, cx| {
            let entries = cx
                .background_executor()
                .spawn(async move { backend.conflicts(&load_id) })
                .await;
            let entries = entries.map_err(|error| format!("{error:#}"));
            this.update(cx, |app, cx| {
                if apply_conflict_result(app.conflict_dialog.as_mut(), &request, entries) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn close_conflict_dialog(&mut self, cx: &mut Context<Self>) {
        self.conflict_dialog = None;
        self.restore_focus = true;
        cx.notify();
    }

    /// Re-read the dialog's repository after a load error.
    pub fn retry_conflict_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(repo_id) = self
            .conflict_dialog
            .as_ref()
            .map(|dialog| dialog.repo_id.clone())
        else {
            return;
        };
        self.open_conflict_dialog(&repo_id, cx);
    }

    /// Ask before replacing one conflicted path with `side`'s version.
    pub fn ask_resolve_conflict(
        &mut self,
        repo_id: &str,
        path: &str,
        side: ConflictSide,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self
            .conflict_dialog
            .as_ref()
            .and_then(|dialog| dialog.entries.iter().find(|entry| entry.path == path))
            .cloned()
        else {
            return;
        };
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let side_name = match side {
            ConflictSide::Ours => "our",
            ConflictSide::Theirs => "their",
        };
        let mut body = if entry.side_deletes(side) {
            format!(
                "This takes the {side_name} side, which deleted {path}. The file is removed from \
                 the working tree and the deletion is staged. Edits from the other side are \
                 discarded."
            )
        } else {
            format!(
                "The working tree is replaced with the {side_name} version of {path} and the \
                 result is staged, so it stops blocking the operation. Edits from the other side \
                 are discarded; open the file first if you need both."
            )
        };
        if matches!(repo.operation, Some(OperationKind::Rebase)) {
            body.push_str(
                " During a rebase, \"ours\" is the branch being rebased onto and \"theirs\" is \
                 the commit being replayed.",
            );
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!("Use {side_name} version of {path}?"),
            body,
            label: match side {
                ConflictSide::Ours => "Use ours",
                ConflictSide::Theirs => "Use theirs",
            },
            action: ConfirmAction::ResolveConflict {
                repo_id: repo_id.to_string(),
                path: path.to_string(),
                side,
            },
        });
        cx.notify();
    }

    /// Ask before finishing the in-progress operation.
    pub fn ask_continue_operation(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let Some(kind) = repo.operation else {
            return;
        };
        if repo.conflict_count() > 0 {
            self.show_toast("Resolve the remaining conflicts first", cx);
            return;
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!("Continue the {}?", kind.label()),
            body: continue_operation_body(kind),
            label: "Continue",
            action: ConfirmAction::ContinueOperation {
                repo_id: repo_id.to_string(),
            },
        });
        cx.notify();
    }

    /// Ask before abandoning an in-progress operation or a paused squash merge.
    pub fn ask_abort_operation(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        // The banner shows an in-progress operation first, so Abort must name
        // and act on the same one; a paused squash merge comes second.
        let squash = repo.operation.is_none() && self.pending_squash_merges.contains_key(repo_id);
        let what = if squash {
            "squash merge".to_string()
        } else {
            repo.operation
                .map(|kind| kind.label().to_string())
                .unwrap_or_else(|| "operation".to_string())
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Abort the {what}?"),
            body: if squash {
                "The staged squash changes and any conflict resolutions are discarded; the \
                 branch returns to its last commit."
                    .to_string()
            } else {
                repo.operation.map(abort_operation_body).unwrap_or_else(|| {
                    "The operation is abandoned and the working tree returns to the state before \
                     it started. Conflict resolutions are discarded."
                        .to_string()
                })
            },
            label: "Abort",
            action: ConfirmAction::AbortOperation {
                repo_id: repo_id.to_string(),
            },
        });
        cx.notify();
    }

    /// Ignore one file by adding its path to `.gitignore`.
    ///
    /// Git only honours ignore rules for untracked paths, so a tracked file gets
    /// a straight answer instead of a rule that would do nothing.
    pub fn ignore_file(&mut self, repo_id: &str, path: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let status = repo
            .uncommitted_files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.status);
        if !matches!(status, Some(crate::model::FileChangeStatus::Untracked)) {
            self.show_toast(
                "Ignoring only affects untracked files — this one is tracked",
                cx,
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let id = repo_id.to_string();
        let file_path = path.to_string();
        let toast_path = file_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.ignore_path(&id, &file_path) })
                .await;
            this.update(cx, |app, cx| {
                match result {
                    Ok(()) => app.show_toast(format!("Ignored {toast_path}"), cx),
                    Err(error) => {
                        app.show_error_toast(format!("Could not write .gitignore: {error}"), cx)
                    }
                }
                app.start_scan(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Ask before moving the branch tip back to a commit.
    pub fn ask_reset_commit(&mut self, repo_id: &str, sha: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        if let Some(refusal) = reset_refusal(&repo) {
            self.show_toast(refusal, cx);
            return;
        }
        let action = ConfirmAction::ResetToCommit {
            repo_id: repo_id.to_string(),
            sha: sha.to_string(),
        };
        if !self.settings.confirm_reset {
            self.run_confirm_action(action, cx);
            return;
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!("Reset {} to {sha}?", repo.current_branch),
            body: reset_confirmation_body(sha),
            label: "Reset",
            action,
        });
        cx.notify();
    }

    /// Ask before detaching HEAD at a historical commit.
    pub fn ask_checkout_commit(&mut self, repo_id: &str, sha: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        if !self.repos.iter().any(|repo| repo.id == repo_id) {
            return;
        }
        let short: String = sha.chars().take(7).collect();
        self.confirm = Some(ConfirmPrompt {
            title: format!("Check out {short}?"),
            body: "HEAD detaches at this commit: you leave the branch, and new commits would \
                   not belong to one. Uncommitted changes are carried along when git can; if \
                   they would be overwritten, git refuses and nothing is discarded. A banner \
                   returns you to your branch."
                .to_string(),
            label: "Check out",
            action: ConfirmAction::CheckoutCommit {
                repo_id: repo_id.to_string(),
                sha: sha.to_string(),
            },
        });
        cx.notify();
    }

    /// Ask before soft-resetting the tip commit away.
    pub fn ask_undo_commit(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let Some(tip) = repo.recent_commits.first().cloned() else {
            return;
        };
        if !repo.can_undo_tip() {
            self.show_toast(
                "This commit cannot be undone: it is already pushed, HEAD is detached, or it has no parent.",
                cx,
            );
            return;
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!("Undo commit {}?", tip.sha),
            body: "The tip commit is removed and its changes return to the working tree, staged \
                   and ready to re-commit. A backup ref keeps it recoverable. Only commits that \
                   were never pushed can be undone."
                .to_string(),
            label: "Undo",
            action: ConfirmAction::UndoCommit {
                repo_id: repo_id.to_string(),
                sha: tip.full_sha.clone(),
            },
        });
        cx.notify();
    }

    /// Open the squash dialog for the range from HEAD back through `sha`.
    ///
    /// Refuses cleanly before opening when the range is already known to be
    /// invalid (pushed, merge, root, dirty); the engine re-checks under the
    /// repository lock when the dialog is submitted.
    pub fn ask_squash_commits(&mut self, repo_id: &str, sha: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let Some(index) = repo
            .recent_commits
            .iter()
            .position(|commit| commit.sha == sha || commit.full_sha == sha)
        else {
            self.show_error_toast(
                format!("Commit {sha} is no longer in the recent history."),
                cx,
            );
            return;
        };
        let range = &repo.recent_commits[..=index];
        if let Some(refusal) = squash_refusal(&repo, range) {
            self.show_error_toast(refusal, cx);
            return;
        }
        let (summary, body) = squash_message_prefill(range);
        self.squash_summary.set(summary);
        self.squash_body.set(body);
        self.squash_prompt = Some(SquashPrompt {
            repo_id: repo_id.to_string(),
            up_to: range[index].full_sha.clone(),
            count: range.len(),
            error: None,
        });
        cx.notify();
    }

    pub fn cancel_squash_prompt(&mut self, cx: &mut Context<Self>) {
        self.squash_prompt = None;
        self.squash_summary.clear();
        self.squash_body.clear();
        self.restore_focus = true;
        cx.notify();
    }

    /// Submit the squash dialog: validate the message and run the rewrite.
    pub fn submit_squash_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.squash_prompt.clone() else {
            return;
        };
        let summary = self.squash_summary.value.trim().to_string();
        let body = self.squash_body.value.trim().to_string();
        if summary.is_empty() {
            if let Some(prompt) = self.squash_prompt.as_mut() {
                prompt.error = Some("Commit summary cannot be empty.".to_string());
            }
            cx.notify();
            return;
        }
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            self.cancel_squash_prompt(cx);
            self.show_toast(
                "The repository for this squash is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };
        let Some(index) = repo
            .recent_commits
            .iter()
            .position(|commit| commit.full_sha == prompt.up_to || commit.sha == prompt.up_to)
        else {
            if let Some(prompt) = self.squash_prompt.as_mut() {
                prompt.error =
                    Some("The selected commits are no longer in the recent history.".to_string());
            }
            cx.notify();
            return;
        };
        if let Some(refusal) = squash_refusal(&repo, &repo.recent_commits[..=index]) {
            if let Some(prompt) = self.squash_prompt.as_mut() {
                prompt.error = Some(refusal);
            }
            cx.notify();
            return;
        }

        self.squash_prompt = None;
        self.squash_summary.clear();
        self.squash_body.clear();
        self.restore_focus = true;
        let count = prompt.count;
        let up_to = prompt.up_to;
        let body = (!body.is_empty()).then_some(body);
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Rewrite,
            RepoOpReport::new(
                format!("Squashed {count} commits into one"),
                "Could not squash the commits".to_string(),
            ),
            move |backend, id| {
                backend
                    .squash_commits(id, &up_to, &summary, body.as_deref())
                    .map(|_| ())
            },
        );
    }

    /// Ask before moving one commit one place up (newer) or down (older).
    pub fn ask_move_commit(&mut self, repo_id: &str, sha: &str, up: bool, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let Some(index) = repo
            .recent_commits
            .iter()
            .position(|commit| commit.sha == sha || commit.full_sha == sha)
        else {
            self.show_error_toast(
                format!("Commit {sha} is no longer in the recent history."),
                cx,
            );
            return;
        };
        if let Some(refusal) = move_refusal(&repo, index, up) {
            self.show_error_toast(refusal, cx);
            return;
        }
        let full = repo.recent_commits[index].full_sha.clone();
        let short = repo.recent_commits[index].sha.clone();
        let direction = if up { "up" } else { "down" };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Move {short} {direction}?"),
            body: move_confirmation_body(&short, up),
            label: "Move commit",
            action: ConfirmAction::MoveCommit {
                repo_id: repo_id.to_string(),
                sha: full,
                up,
            },
        });
        cx.notify();
    }

    /// Banner above the commit list while HEAD is detached: the commit it sits
    /// on, and the way back to the branch the checkout started from. Without a
    /// remembered branch (a detach from a previous session, say) it offers the
    /// branch list instead.
    pub fn render_detached_banner(
        &self,
        repo: &Repository,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if !repo.is_detached {
            return None;
        }
        let theme = self.theme;
        let t = theme.repoglance;
        let short: String = repo
            .head_sha
            .as_deref()
            .unwrap_or("HEAD")
            .chars()
            .take(7)
            .collect();
        let busy = self.repo_op(&repo.id).is_some();
        let return_to = self.detached_from.get(&repo.id).cloned();

        let action: gpui::AnyElement = if busy {
            crate::ui::secondary_button(
                &theme,
                return_to
                    .as_ref()
                    .map(|branch| format!("Return to {branch}"))
                    .unwrap_or_else(|| "Switch branch…".to_string()),
                None,
            )
            .opacity(0.5)
            .into_any_element()
        } else if let Some(branch) = return_to {
            let repo_id = repo.id.clone();
            let label = format!("Return to {branch}");
            crate::ui::secondary_button(&theme, label, None)
                .id("detached-return")
                .debug_selector(|| "detached-return".to_string())
                .on_click(cx.listener(move |this, _e, _w, cx| {
                    this.switch_branch(&repo_id, &branch, cx);
                }))
                .into_any_element()
        } else {
            crate::ui::secondary_button(&theme, "Switch branch…", None)
                .id("detached-switch")
                .debug_selector(|| "detached-switch".to_string())
                .on_click(cx.listener(|this, _e, _w, cx| {
                    this.inspector_tab = InspectorTab::Branches;
                    cx.notify();
                }))
                .into_any_element()
        };

        Some(
            div()
                .debug_selector(|| "detached-banner".to_string())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .bg(t.ahead.bg)
                .border_b_1()
                .border_color(alpha(t.ahead.fg, 0.35))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .min_w(px(0.0))
                        .child(crate::ui::icon(
                            "alert-triangle",
                            crate::ui::IconSize::Xs,
                            t.ahead.fg,
                        ))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(W_MEDIUM)
                                .text_color(t.ahead.fg)
                                .truncate()
                                .child(format!("Detached HEAD at {short}")),
                        ),
                )
                .child(action),
        )
    }

    /// Open the diff between the current branch and another one.
    pub fn compare_with_branch(&mut self, repo_id: &str, other: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let base = repo.current_branch.clone();
        let request = self.begin_load(
            repo.id.clone(),
            LoadKind::Compare {
                base: base.clone(),
                other: other.to_string(),
            },
        );
        self.inspector_tab = InspectorTab::Commits;
        self.commit_view = Some(CommitView::comparison(request.clone(), &repo, &base, other));

        let Some(backend) = self.backend.clone() else {
            apply_commit_result(
                self.commit_view.as_mut(),
                &request,
                Err("vantage-core engine unavailable".to_string()),
            );
            cx.notify();
            return;
        };
        let id = repo.id.clone();
        let other = other.to_string();
        cx.spawn(async move |this, cx| {
            let files = cx
                .background_executor()
                .spawn(async move { backend.compare(&id, &base, &other) })
                .await;
            let files = files.map_err(|error| format!("{error:#}"));
            this.update(cx, |app, cx| {
                if apply_commit_result(app.commit_view.as_mut(), &request, files) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Ask before merging another branch into the current one.
    pub fn ask_merge_branch(&mut self, repo_id: &str, target: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Merge {target} into {}?", repo.current_branch),
            body: "Git will merge and commit automatically. If the branches conflict, the merge \
                   stops and the operation banner at the top of the workbench walks you through \
                   resolving the files, continuing or aborting."
                .to_string(),
            label: "Merge",
            action: ConfirmAction::MergeBranch {
                repo_id: repo_id.to_string(),
                target: target.to_string(),
            },
        });
        cx.notify();
    }

    /// Ask before rebasing the current branch onto another one. Rebase
    /// rewrites the branch's commits, so the confirmation spells that out.
    pub fn ask_rebase_branch(&mut self, repo_id: &str, target: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        if repo.operation.is_some() {
            self.show_toast(
                "Finish or abort the operation in progress before starting another one",
                cx,
            );
            return;
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!("Rebase {} onto {target}?", repo.current_branch),
            body: format!(
                "This rewrites history: every commit on {} is replayed on top of {target}, \
                 so their hashes change. If the branch was already pushed, a force push is \
                 required afterwards. If the branches conflict, the rebase pauses and you \
                 can Continue or Abort from the banner.",
                repo.current_branch
            ),
            label: "Rebase",
            action: ConfirmAction::RebaseBranch {
                repo_id: repo_id.to_string(),
                target: target.to_string(),
            },
        });
        cx.notify();
    }

    /// Ask before folding a branch into the current one. The prepared commit
    /// message is read from git first so the confirmation shows exactly what
    /// the squashed commit will say.
    pub fn ask_squash_merge(&mut self, repo_id: &str, branch: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        if repo.operation.is_some() {
            self.show_toast(
                "Finish or abort the operation in progress before starting another one",
                cx,
            );
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let id = repo_id.to_string();
        let target = branch.to_string();
        cx.spawn(async move |this, cx| {
            let task_id = id.clone();
            let task_branch = target.clone();
            let plan = cx
                .background_executor()
                .spawn(async move { backend.squash_merge_plan(&task_id, &task_branch) })
                .await;
            this.update(cx, |app, cx| match plan {
                Ok(plan) => app.open_squash_merge_confirm(&id, plan, cx),
                Err(error) => {
                    app.show_error_toast(format!("Could not prepare the squash merge: {error}"), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Show the confirmation for a prepared squash merge.
    fn open_squash_merge_confirm(
        &mut self,
        repo_id: &str,
        plan: SquashMergePlan,
        cx: &mut Context<Self>,
    ) {
        let commits = if plan.commit_count == 1 {
            "1 commit becomes".to_string()
        } else {
            format!("{} commits become", plan.commit_count)
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Squash merge {} into {}?", plan.branch, plan.current),
            body: format!(
                "{commits} one commit on {} with this message:\n\n{}",
                plan.current, plan.message
            ),
            label: "Squash merge",
            action: ConfirmAction::SquashMergeBranch {
                repo_id: repo_id.to_string(),
                branch: plan.branch,
                message: plan.message,
            },
        });
        cx.notify();
    }

    /// Hide the force-push hint without pushing (the branch stays rewritten).
    pub fn dismiss_force_push_hint(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.force_push_hints.remove(repo_id);
        cx.notify();
    }

    /// Ask before overwriting the remote branch with rewritten history.
    pub fn ask_force_push(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Force push {}?", repo.current_branch),
            body: "The remote branch is overwritten with your rewritten history using \
                   --force-with-lease. Commits that exist only on the remote are lost. The \
                   lease refuses the push if the remote moved since your last fetch."
                .to_string(),
            label: "Force push",
            action: ConfirmAction::ForcePush {
                repo_id: repo_id.to_string(),
            },
        });
        cx.notify();
    }

    /// Continue whichever operation the banner shows for a repository: a
    /// paused rebase/merge, or a squash merge waiting for its commit.
    pub fn continue_repository_operation(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };

        // The banner shows an in-progress operation first, so Continue must
        // finish that one before touching a squash merge's bookkeeping.
        if repo.operation.is_none() {
            if let Some(pending) = self.pending_squash_merges.get(repo_id).cloned() {
                let message = pending.message.clone();
                let repo_for_cleanup = repo_id.to_string();
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Operation,
                    RepoOpReport::new(
                        "Created the squash commit".to_string(),
                        "Could not continue the squash merge".to_string(),
                    )
                    .on_success(move |app, (), _cx| {
                        app.pending_squash_merges.remove(&repo_for_cleanup);
                    }),
                    move |backend, id| backend.squash_merge_continue(id, &message),
                );
                return;
            }
        }

        let rebasing = repo.operation == Some(OperationKind::Rebase);
        let repo_for_hint = repo_id.to_string();
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Operation,
            RepoOpReport::new(
                "Operation finished".to_string(),
                "Could not continue the operation".to_string(),
            )
            .ok_message_with(move |force_push: &bool| {
                if *force_push {
                    "Operation finished. Force push required to update the remote.".to_string()
                } else {
                    "Operation finished".to_string()
                }
            })
            .on_success(move |app, force_push, _cx| {
                if force_push {
                    app.force_push_hints.insert(repo_for_hint.clone());
                }
            }),
            move |backend, id| {
                backend.continue_operation(id)?;
                if rebasing {
                    backend.push_needs_force(id)
                } else {
                    Ok(false)
                }
            },
        );
    }

    /// Ask before pulling the default branch into the current one.
    pub fn ask_update_from_default(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!("Update {} from the default branch?", repo.current_branch),
            body: "Vantage fetches, then merges the remote default branch into the branch you \
                   are on."
                .to_string(),
            label: "Update",
            action: ConfirmAction::UpdateFromDefault {
                repo_id: repo_id.to_string(),
            },
        });
        cx.notify();
    }

    /// Open the clone dialog, with a sensible parent folder already filled in.
    pub fn open_clone_modal(&mut self, cx: &mut Context<Self>) {
        // Reopening while a clone runs must not clear the URL or detach the
        // dialog from the process it is showing progress for.
        if self.is_cloning {
            self.is_clone_modal_open = true;
            cx.notify();
            return;
        }
        self.context_menu = None;
        self.clone_url.clear();
        self.clone_progress = None;
        self.clone_failure = None;
        self.clone_cancel = None;
        if self.clone_parent.value.trim().is_empty() {
            let parent = dirs::home_dir()
                .map(|home| home.join("Projects"))
                .filter(|path| path.is_dir())
                .or_else(dirs::home_dir)
                .map(|path| crate::path::contract(&path))
                .unwrap_or_default();
            self.clone_parent.set(parent);
        }
        self.is_clone_modal_open = true;
        cx.notify();
    }

    pub fn close_clone_modal(&mut self, cx: &mut Context<Self>) {
        // The backdrop and Cancel both mean "stop" while git is running; the
        // dialog stays open until the child has actually been reaped.
        if self.is_cloning {
            self.cancel_clone(cx);
            return;
        }
        self.is_clone_modal_open = false;
        self.is_cloning = false;
        self.restore_focus = true;
        self.clone_progress = None;
        self.clone_failure = None;
        self.clone_cancel = None;
        cx.notify();
    }

    /// Stop the running clone. The modal stays open and the backend reports
    /// `Cancelled` once the child process is gone.
    pub fn cancel_clone(&mut self, cx: &mut Context<Self>) {
        if !self.is_cloning {
            return;
        }
        if let Some(cancel) = &self.clone_cancel {
            cancel.cancel();
            self.clone_progress = Some("Cancelling…".to_string());
            cx.notify();
        }
    }

    pub fn open_new_repo_modal(&mut self, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.new_repo_name.clear();
        if self.new_repo_parent.value.trim().is_empty() {
            let parent = dirs::home_dir()
                .map(|home| home.join("Projects"))
                .filter(|path| path.is_dir())
                .or_else(dirs::home_dir)
                .map(|path| crate::path::contract(&path))
                .unwrap_or_default();
            self.new_repo_parent.set(parent);
        }
        self.is_new_repo_modal_open = true;
        cx.notify();
    }

    pub fn close_new_repo_modal(&mut self, cx: &mut Context<Self>) {
        self.is_new_repo_modal_open = false;
        self.is_creating_repo = false;
        self.restore_focus = true;
        cx.notify();
    }

    /// Run `git init` in a new folder and add it to the list.
    pub fn submit_new_repo(&mut self, cx: &mut Context<Self>) {
        if self.is_creating_repo {
            return;
        }
        let name = self.new_repo_name.value.trim().to_string();
        let parent = self.new_repo_parent.value.trim().to_string();
        if name.is_empty() {
            self.show_toast("Name the repository first", cx);
            return;
        }
        if parent.is_empty() {
            self.show_toast("Choose where to create it", cx);
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let parent_path = expand_home(&parent);
        let with_gitignore = self.new_repo_gitignore;
        self.is_creating_repo = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    backend.create_repo(&parent_path.to_string_lossy(), &name, with_gitignore)
                })
                .await;
            this.update(cx, |app, cx| {
                app.is_creating_repo = false;
                match result {
                    Ok(()) => {
                        app.is_new_repo_modal_open = false;
                        app.new_repo_name.clear();
                        app.restore_focus = true;
                        app.show_toast("Repository created", cx);
                        app.start_scan(cx);
                    }
                    Err(error) => app.show_error_toast(format!("Could not create it: {error}"), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Clone the URL into the chosen folder, then rescan the workspace.
    pub fn submit_clone(&mut self, cx: &mut Context<Self>) {
        if self.is_cloning {
            return;
        }
        let url = self.clone_url.value.trim().to_string();
        let parent = self.clone_parent.value.trim().to_string();
        if url.is_empty() {
            self.show_toast("Paste a repository URL first", cx);
            return;
        }
        if parent.is_empty() {
            self.show_toast("Choose the folder to clone into", cx);
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let parent_path = expand_home(&parent);
        let cancel = vantage_core::CancelToken::new();
        self.is_cloning = true;
        self.clone_progress = None;
        self.clone_failure = None;
        self.clone_cancel = Some(cancel.clone());
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<CloneMessage>();
        let progress_tx = tx.clone();
        let clone_backend = backend.clone();
        let clone_cancel = cancel.clone();
        let parent = parent_path.to_string_lossy().to_string();
        cx.background_executor()
            .spawn(async move {
                let result =
                    clone_backend.clone_repo(&url, &parent, None, &clone_cancel, move |line| {
                        let _ = progress_tx.send(CloneMessage::Progress(line));
                    });
                let _ = tx.send(CloneMessage::Done(Box::new(result)));
            })
            .detach();

        cx.spawn(async move |this, cx| {
            let mut finished = false;
            while let Some(message) = rx.recv().await {
                match message {
                    CloneMessage::Progress(line) => {
                        this.update(cx, |app, cx| {
                            if app.is_cloning {
                                app.clone_progress = Some(line);
                                cx.notify();
                            }
                        })
                        .ok();
                    }
                    CloneMessage::Done(result) => {
                        this.update(cx, |app, cx| app.finish_clone(*result, cx))
                            .ok();
                        finished = true;
                        break;
                    }
                }
            }
            if !finished {
                // The background task panicked or the channel closed without a
                // result; leave the modal usable instead of stuck on "Cloning…".
                this.update(cx, |app, cx| {
                    app.finish_clone(
                        Err(anyhow::anyhow!("Clone worker stopped unexpectedly")),
                        cx,
                    )
                })
                .ok();
            }
        })
        .detach();
    }

    fn finish_clone(&mut self, result: anyhow::Result<Repository>, cx: &mut Context<Self>) {
        self.is_cloning = false;
        self.clone_cancel = None;
        match result {
            Ok(repository) => {
                self.is_clone_modal_open = false;
                self.clone_url.clear();
                self.clone_progress = None;
                self.clone_failure = None;
                self.show_toast("Cloned and added to the list", cx);
                self.maybe_prompt_lfs(&repository, cx);
                self.start_scan(cx);
            }
            Err(error) => {
                self.clone_progress = None;
                self.clone_failure = Some(clone_failure(&error));
                cx.notify();
            }
        }
    }

    /// Create a commit that undoes `sha`.
    pub fn revert_commit(&mut self, repo_id: &str, sha: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let sha = sha.to_string();
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Revert,
            RepoOpReport::new(format!("Reverted {sha}"), format!("Could not revert {sha}"))
                .stash_retry(StashOperation::Revert { sha: sha.clone() }),
            move |backend, id| backend.revert(id, &sha).map(|_| ()),
        );
    }

    /// Open the repository's page in the browser.
    pub fn open_repo_page(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let id = repo_id.to_string();
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move { backend.origin_page(&id) })
                .await;
            this.update(cx, |app, cx| match page {
                Ok(Some(url)) => app.open_url(&url, cx),
                Ok(None) => app.show_toast("This repository has no origin", cx),
                Err(error) => {
                    app.show_error_toast(format!("Could not read the remote: {error}"), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Show the repository in the platform's file manager.
    pub fn reveal_repo(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let path = expand_home(&repo.local_path);
        match spawn_external(vantage_core::detect::reveal_in_file_manager(&path)) {
            Ok(()) => cx.notify(),
            Err(error) => {
                self.show_error_toast(format!("Could not reveal the folder: {error}"), cx)
            }
        }
    }

    /// Open the repository in the platform's terminal.
    pub fn open_repo_terminal(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.open_in_terminal(repo.local_path.clone(), cx);
    }

    /// Open any repository path in the platform's terminal.
    pub fn open_in_terminal(&mut self, path: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        let path = expand_home(&path);
        match spawn_external(vantage_core::detect::open_terminal_at(&path)) {
            Ok(()) => cx.notify(),
            Err(error) => self.show_error_toast(format!("Could not open a terminal: {error}"), cx),
        }
    }

    /// Open the repository in the editor the user configured, or the one the
    /// environment names.
    pub fn open_repo_editor(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.open_in_editor(repo.local_path.clone(), cx);
    }

    /// Open any repository path in the configured editor.
    pub fn open_in_editor(&mut self, path: String, cx: &mut Context<Self>) {
        self.open_in_editor_with(path, false, cx);
    }

    /// Open a file from the diff/file list in the editor. `alternate` uses the
    /// one-off alternate command from Settings.
    pub fn open_repo_file_in_editor(
        &mut self,
        repo_id: &str,
        file_path: &str,
        alternate: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id) else {
            return;
        };
        let full = expand_home(&repo.local_path).join(file_path);
        self.open_in_editor_with(full.to_string_lossy().to_string(), alternate, cx);
    }

    fn open_in_editor_with(&mut self, path: String, alternate: bool, cx: &mut Context<Self>) {
        self.context_menu = None;
        let path = expand_home(&path);
        let preference = if alternate {
            let command = self.settings.alternate_editor_command.clone();
            if command.trim().is_empty() {
                self.show_toast("No alternate editor is configured", cx);
                return;
            }
            command
        } else {
            self.settings.editor_command.clone()
        };
        match spawn_external(vantage_core::detect::open_editor_at(
            &path,
            Some(&preference),
        )) {
            Ok(()) => cx.notify(),
            Err(error) => self.show_error_toast(format!("Could not open the editor: {error}"), cx),
        }
    }

    /// Open the repository's hosted remote page, when it has a web URL.
    ///
    /// Unlike the older context-menu entry this refuses a remote that does not
    /// turn into an HTTP(S) page, so the quick action never hands a local path
    /// to the browser.
    pub fn open_repo_remote(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let id = repo_id.to_string();
        cx.spawn(async move |this, cx| {
            let page = cx
                .background_executor()
                .spawn(async move { backend.origin_page(&id) })
                .await;
            this.update(cx, |app, cx| match page {
                Ok(Some(url)) if url.starts_with("https://") || url.starts_with("http://") => {
                    app.open_url(&url, cx)
                }
                Ok(_) => app.show_toast("This repository has no web remote to open", cx),
                Err(error) => {
                    app.show_error_toast(format!("Could not read the remote: {error}"), cx)
                }
            })
            .ok();
        })
        .detach();
    }

    /// Move the highlighted repository up or down, without opening the pane.
    pub fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let list = self.filtered_repos();
        if list.is_empty() {
            return;
        }
        let current = self
            .selected_repo_id
            .as_deref()
            .and_then(|id| list.iter().position(|repo| repo.id == id));
        let next = match (current, delta) {
            (Some(index), 0) => index,
            (Some(index), d) => (index as isize + d).clamp(0, list.len() as isize - 1) as usize,
            (None, d) if d < 0 => 0,
            (None, _) => 0,
        };
        let id = list[next].id.clone();
        drop(list);
        self.composers.switch_to(&id);
        if self.selected_repo_id.as_deref() != Some(id.as_str()) {
            self.expanded_file = None;
            self.line_selection = None;
        }
        self.selected_repo_id = Some(id);
        self.repo_scroll_to_selection = true;
        if let Some(repo) = self.selected_repo().cloned() {
            self.ensure_details_for(&repo, cx);
        }
        cx.notify();
    }

    /// Open the highlighted repository's workbench from the dashboard list.
    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_repo().map(|repo| repo.id.clone()) {
            self.open_workspace(id, cx);
        }
    }

    /// Open the branch actions menu.
    #[allow(clippy::too_many_arguments)]
    pub fn open_branch_menu(
        &mut self,
        repo_id: &str,
        name: &str,
        is_current: bool,
        is_default: bool,
        x: f32,
        y: f32,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = Some(ContextMenu::Branch {
            repo_id: repo_id.to_string(),
            name: name.to_string(),
            is_current,
            is_default,
            x,
            y,
        });
        cx.notify();
    }

    /// Open the branch picker for a card, listing every other local branch.
    pub fn open_card_branch_menu(&mut self, repo_id: &str, x: f32, y: f32, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let current = self
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .map(|repo| repo.current_branch.clone())
            .unwrap_or_default();
        let branches = match backend.branch_list(repo_id, &current) {
            Ok(list) => list,
            Err(error) => {
                self.show_error_toast(format!("Could not read branches: {error}"), cx);
                return;
            }
        };
        self.context_menu = Some(ContextMenu::Branches {
            repo_id: repo_id.to_string(),
            branches,
            x,
            y,
        });
        cx.notify();
    }

    /// Start a branch action for `repo_id`, pre-filling its name field where it
    /// makes sense.
    ///
    /// The repository is captured here, not read from the selection at submit
    /// time, so a prompt can only ever write to the repository that opened it.
    pub fn start_branch_prompt(
        &mut self,
        repo_id: &str,
        kind: BranchPromptKind,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        match &kind {
            BranchPromptKind::Create { .. }
            | BranchPromptKind::CreateFromCommit { .. }
            | BranchPromptKind::Delete { .. }
            | BranchPromptKind::ForceDelete { .. } => self.branch_field.clear(),
            BranchPromptKind::Rename { from } => self.branch_field.set(from.clone()),
        }
        self.branch_prompt = Some(BranchPrompt {
            repo_id: repo_id.to_string(),
            kind,
        });
        cx.notify();
    }

    pub fn cancel_branch_prompt(&mut self, cx: &mut Context<Self>) {
        self.branch_prompt = None;
        self.branch_field.clear();
        self.restore_focus = true;
        cx.notify();
    }

    /// Enter in the name field (or the row's Save button) runs the action
    /// against the repository the prompt captured when it opened.
    pub fn submit_branch_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.branch_prompt.clone() else {
            return;
        };
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            // The prompt outlived its repository. Refuse rather than acting on
            // whichever repository happens to be selected now.
            self.branch_prompt = None;
            self.branch_field.clear();
            self.show_toast(
                "The repository for this branch action is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };
        let typed = self.branch_field.value.trim().to_string();

        if let BranchPromptKind::Delete { name } = &prompt.kind {
            self.run_branch_delete(&repo, name.clone(), false, cx);
            return;
        }
        if let BranchPromptKind::ForceDelete { name } = &prompt.kind {
            self.run_branch_delete(&repo, name.clone(), true, cx);
            return;
        }

        let create = match &prompt.kind {
            BranchPromptKind::Create { base } => Some((base.clone(), false)),
            BranchPromptKind::CreateFromCommit { sha, .. } => Some((sha.clone(), true)),
            BranchPromptKind::Rename { .. }
            | BranchPromptKind::Delete { .. }
            | BranchPromptKind::ForceDelete { .. } => None,
        };
        if let Some((base, base_is_commit)) = create {
            if typed.is_empty() {
                self.show_toast("Type a branch name first", cx);
                return;
            }
            let kind = CheckoutKind::CreateBranch {
                name: typed,
                base,
                base_is_commit,
            };
            self.branch_prompt = None;
            self.branch_field.clear();
            self.restore_focus = true;
            match plan_checkout(&repo, self.settings.checkout_default) {
                CheckoutDecision::Direct {
                    action,
                    include_untracked,
                } => self.run_checkout(&repo, kind, action, include_untracked, cx),
                CheckoutDecision::Ask => {
                    let choice = self
                        .settings
                        .checkout_default
                        .action()
                        .unwrap_or(DirtyAction::Leave);
                    self.open_checkout_prompt(&repo, kind, None, choice, cx);
                }
            }
            return;
        }

        let (ok, fail, op): (String, String, BranchAction) = match &prompt.kind {
            BranchPromptKind::Rename { from } => {
                if typed.is_empty() {
                    self.show_toast("Type a branch name first", cx);
                    return;
                }
                let from = from.clone();
                let check = prompt.kind.clone();
                (
                    format!("Renamed {from} to {typed}"),
                    format!("Could not rename {from}"),
                    Box::new(move |backend, id| {
                        validate_branch_prompt(&check, &backend.local_branches(id)?)
                            .map_err(anyhow::Error::msg)?;
                        backend.rename_branch(id, &from, &typed)
                    }),
                )
            }
            BranchPromptKind::Create { .. }
            | BranchPromptKind::CreateFromCommit { .. }
            | BranchPromptKind::Delete { .. }
            | BranchPromptKind::ForceDelete { .. } => return,
        };

        self.branch_prompt = None;
        self.branch_field.clear();
        self.restore_focus = true;
        let report = RepoOpReport::new(ok, fail);
        self.run_repo_op(&repo, cx, RepoOp::Branch, report, op);
    }

    /// Open the display-name dialog for `repo_id`, pre-filled with its alias.
    ///
    /// Only the name Vantage shows changes; the folder on disk keeps its name.
    pub fn start_alias_prompt(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.alias_field.clear();
        if let Some(alias) = self
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .and_then(|repo| repo.alias.clone())
        {
            self.alias_field.set(alias);
        }
        self.alias_prompt = Some(AliasPrompt {
            repo_id: repo_id.to_string(),
        });
        cx.notify();
    }

    pub fn cancel_alias_prompt(&mut self, cx: &mut Context<Self>) {
        self.alias_prompt = None;
        self.alias_field.clear();
        self.restore_focus = true;
        cx.notify();
    }

    /// Save the typed alias, or clear it when the field is empty.
    pub fn submit_alias_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.alias_prompt.clone() else {
            return;
        };
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            self.alias_prompt = None;
            self.alias_field.clear();
            self.show_toast(
                "The repository for this rename is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };
        let Some(backend) = self.backend.clone() else {
            self.show_error_toast("The Git engine is unavailable.", cx);
            return;
        };

        let typed = self.alias_field.value.trim().to_string();
        let alias = if typed.is_empty() {
            None
        } else {
            Some(typed.clone())
        };
        if let Err(error) = backend.set_repo_alias(&repo.id, alias.clone()) {
            self.show_error_toast(format!("Could not rename {}: {error}", repo.name), cx);
            return;
        }

        // Clearing falls back to the folder name, which is the last component
        // of the stored path.
        let folder = std::path::Path::new(&repo.local_path)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| repo.name.clone());
        let display = alias.clone().unwrap_or(folder);
        if let Some(row) = self.repos.iter_mut().find(|row| row.id == repo.id) {
            row.alias = alias.clone();
            row.name = display.clone();
        }

        self.alias_prompt = None;
        self.alias_field.clear();
        self.restore_focus = true;
        match alias {
            Some(_) => self.show_toast(format!("Renamed to {display}"), cx),
            None => self.show_toast(format!("Using the folder name {display}"), cx),
        }
    }

    /// Ask before deleting a branch, unless the user turned that prompt off.
    ///
    /// A force delete still always asks: it is the second, irreversible step.
    pub fn request_branch_delete(&mut self, repo_id: &str, name: String, cx: &mut Context<Self>) {
        self.context_menu = None;
        if !self.settings.confirm_branch_delete {
            if let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() {
                self.run_branch_delete(&repo, name, false, cx);
                return;
            }
        }
        self.start_branch_prompt(repo_id, BranchPromptKind::Delete { name }, cx);
    }

    /// Delete a branch, trying the normal `-d` first. When git refuses because
    /// the branch has unmerged work the dialog stays open as an explicit
    /// force-delete confirmation; nothing is force-deleted without that click.
    fn run_branch_delete(
        &mut self,
        repo: &Repository,
        name: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self
            .busy_repos
            .insert(repo.id.clone(), RepoOp::Branch)
            .is_some()
        {
            return;
        }
        cx.notify();

        let id = repo.id.clone();
        let label = name.clone();
        cx.spawn(async move |this, cx| {
            let task_id = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.delete_branch(&task_id, &name, force) })
                .await;
            this.update(cx, |app, cx| {
                app.busy_repos.remove(&id);
                match result {
                    Ok(BranchDeleteOutcome::Deleted) => {
                        app.branch_prompt = None;
                        app.branch_field.clear();
                        app.show_toast(format!("Deleted {label}"), cx);
                    }
                    Ok(BranchDeleteOutcome::NotMerged) => {
                        app.branch_prompt = Some(BranchPrompt {
                            repo_id: id.clone(),
                            kind: BranchPromptKind::ForceDelete {
                                name: label.clone(),
                            },
                        });
                        app.branch_field.clear();
                    }
                    Err(error) => {
                        app.branch_prompt = None;
                        app.branch_field.clear();
                        app.show_toast(format!("Could not delete {label}: {error}"), cx);
                    }
                }
                app.start_scan(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Start a tag action for `repo_id`, clearing the fields of the previous one.
    ///
    /// The repository is captured here, not read from the selection at submit
    /// time, so a prompt can only ever write to the repository that opened it.
    pub fn start_tag_prompt(&mut self, repo_id: &str, kind: TagPromptKind, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.tag_name_field.clear();
        self.tag_message_field.clear();
        self.tag_prompt = Some(TagPrompt {
            repo_id: repo_id.to_string(),
            kind,
        });
        cx.notify();
    }

    pub fn cancel_tag_prompt(&mut self, cx: &mut Context<Self>) {
        self.tag_prompt = None;
        self.tag_name_field.clear();
        self.tag_message_field.clear();
        self.restore_focus = true;
        cx.notify();
    }

    /// Enter in either tag field (or the dialog's confirm button) runs the
    /// action against the repository the prompt captured when it opened.
    pub fn submit_tag_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.tag_prompt.clone() else {
            return;
        };
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            // The prompt outlived its repository. Refuse rather than acting on
            // whichever repository happens to be selected now.
            self.tag_prompt = None;
            self.tag_name_field.clear();
            self.tag_message_field.clear();
            self.show_toast(
                "The repository for this tag action is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };

        match &prompt.kind {
            TagPromptKind::Delete { name } => self.run_tag_delete(&repo, name.clone(), false, cx),
            TagPromptKind::ForceDelete { name } => {
                self.run_tag_delete(&repo, name.clone(), true, cx)
            }
            TagPromptKind::Create { target } => {
                let name = self.tag_name_field.value.trim().to_string();
                let message = self.tag_message_field.value.trim().to_string();
                if name.is_empty() {
                    self.show_toast("Type a tag name first", cx);
                    return;
                }
                // An empty message is a lightweight tag; any text makes it
                // annotated, with that text as the annotation.
                let annotated = !message.is_empty();
                let target = target.clone();
                let check = prompt.kind.clone();
                let ok = format!("Created {name}");
                let fail = format!("Could not create {name}");
                self.tag_prompt = None;
                self.tag_name_field.clear();
                self.tag_message_field.clear();
                self.restore_focus = true;
                self.run_repo_op(
                    &repo,
                    cx,
                    RepoOp::Tag,
                    RepoOpReport::new(ok, fail),
                    move |backend, id| {
                        validate_tag_prompt(&check, &backend.tags(id)?, &name)
                            .map_err(anyhow::Error::msg)?;
                        backend.create_tag(
                            id,
                            &name,
                            target.as_deref(),
                            annotated,
                            annotated.then_some(message.as_str()),
                        )
                    },
                );
            }
        }
    }

    /// Delete a tag, trying the normal path first. When the tag also exists on
    /// origin the dialog stays open as an explicit force-delete confirmation;
    /// nothing is force-deleted without that click.
    fn run_tag_delete(
        &mut self,
        repo: &Repository,
        name: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self
            .busy_repos
            .insert(repo.id.clone(), RepoOp::Tag)
            .is_some()
        {
            return;
        }
        self.tag_prompt = None;
        self.tag_name_field.clear();
        self.tag_message_field.clear();
        cx.notify();

        let id = repo.id.clone();
        let label = name.clone();
        cx.spawn(async move |this, cx| {
            let task_id = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.delete_tag(&task_id, &name, force) })
                .await;
            this.update(cx, |app, cx| {
                app.busy_repos.remove(&id);
                match result {
                    Ok(TagDeleteOutcome::Deleted) => {
                        app.show_toast(format!("Deleted {label}"), cx);
                    }
                    Ok(TagDeleteOutcome::ExistsOnRemote) => {
                        app.tag_prompt = Some(TagPrompt {
                            repo_id: id.clone(),
                            kind: TagPromptKind::ForceDelete {
                                name: label.clone(),
                            },
                        });
                    }
                    Err(error) => {
                        app.show_error_toast(format!("Could not delete {label}: {error}"), cx);
                    }
                }
                app.invalidate_details(&id);
                app.start_scan(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Push one tag from its row menu.
    fn push_tag(&mut self, repo_id: &str, name: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let name = name.to_string();
        let ok = format!("Pushed {name}");
        let fail = format!("Could not push {name}");
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Tag,
            RepoOpReport::new(ok, fail),
            move |backend, id| backend.push_tag(id, &name),
        );
    }

    /// Push every local tag of one repository.
    pub fn push_all_tags(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Tag,
            RepoOpReport::new(
                "Pushed all tags".to_string(),
                "Could not push tags".to_string(),
            ),
            move |backend, id| backend.push_all_tags(id),
        );
    }

    // ---- worktrees -------------------------------------------------------

    /// Open the create dialog for `repo_id`, starting on a new branch.
    pub fn open_worktree_dialog(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        self.worktree_source = WorktreeSourceMode::New;
        self.worktree_branch.clear();
        self.worktree_path.clear();
        self.worktree_prompt = Some(WorktreePrompt {
            repo_id: repo_id.to_string(),
        });
        cx.notify();
    }

    /// Switch which kind of branch the dialog creates/checks out.
    pub fn set_worktree_source(&mut self, mode: WorktreeSourceMode, cx: &mut Context<Self>) {
        self.worktree_source = mode;
        self.worktree_branch.clear();
        self.worktree_path.clear();
        cx.notify();
    }

    pub fn cancel_worktree_prompt(&mut self, cx: &mut Context<Self>) {
        self.worktree_prompt = None;
        self.worktree_branch.clear();
        self.worktree_path.clear();
        self.restore_focus = true;
        cx.notify();
    }

    /// The folder the dialog will use when its path field is left empty.
    pub fn worktree_suggestion(&self, repo: &Repository) -> Option<PathBuf> {
        let branch = self.worktree_branch.value.trim();
        if branch.is_empty() {
            return None;
        }
        let branch = if self.worktree_source == WorktreeSourceMode::Remote {
            remote_short_name(branch)
        } else {
            branch.to_string()
        };
        Some(suggested_worktree_path(
            &expand_home(&repo.local_path),
            &branch,
        ))
    }

    /// Create the worktree described by the dialog.
    pub fn submit_worktree_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.worktree_prompt.clone() else {
            return;
        };
        let Some(repo) = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned()
        else {
            self.worktree_prompt = None;
            self.show_toast(
                "The repository for this worktree is no longer in the workspace. Nothing was changed.",
                cx,
            );
            return;
        };

        let source = match worktree_branch_source(
            self.worktree_source,
            &self.worktree_branch.value,
            &repo.branches,
        ) {
            Ok(source) => source,
            Err(message) => {
                self.show_toast(message, cx);
                return;
            }
        };
        let branch = source.branch_name();
        let typed_path = self.worktree_path.value.trim().to_string();
        let path = if typed_path.is_empty() {
            suggested_worktree_path(&expand_home(&repo.local_path), &branch)
                .to_string_lossy()
                .to_string()
        } else {
            expand_home(&typed_path).to_string_lossy().to_string()
        };

        self.worktree_prompt = None;
        self.worktree_branch.clear();
        self.worktree_path.clear();
        self.restore_focus = true;

        let shown = path.clone();
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Worktree,
            RepoOpReport::new(
                format!("Created the worktree {branch} at {shown}"),
                "Could not create the worktree".to_string(),
            ),
            move |backend, id| backend.create_worktree(id, &path, &source).map(|_| ()),
        );
    }

    /// Ask before removing a worktree. A dirty checkout gets a second, forced
    /// confirmation instead of being deleted silently.
    pub fn ask_remove_worktree(&mut self, repo_id: &str, path: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.confirm = Some(ConfirmPrompt {
            title: format!(
                "Remove the worktree at {}?",
                crate::path::contract(std::path::Path::new(path))
            ),
            body:
                "The folder is deleted, but the branch it checked out stays in the repository. \
                   If it has uncommitted changes you will be asked again before anything is forced."
                    .to_string(),
            label: "Remove",
            action: ConfirmAction::RemoveWorktree {
                repo_id: repo.id,
                path: path.to_string(),
                force: false,
            },
        });
        cx.notify();
    }

    /// Remove one worktree, offering the force confirmation when git (or the
    /// engine's pre-check) refuses because the checkout is dirty.
    fn run_worktree_remove(
        &mut self,
        repo: &Repository,
        path: String,
        force: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        if self
            .busy_repos
            .insert(repo.id.clone(), RepoOp::Worktree)
            .is_some()
        {
            return;
        }
        cx.notify();

        let id = repo.id.clone();
        let remove_path = path.clone();
        cx.spawn(async move |this, cx| {
            let task_id = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.remove_worktree(&task_id, &remove_path, force) })
                .await;
            this.update(cx, |app, cx| {
                app.busy_repos.remove(&id);
                match result {
                    Ok(()) => {
                        app.invalidate_details(&id);
                        // A workspace row pointing at the deleted folder would
                        // only fail every later scan; drop it with the worktree.
                        if let Some(registered) =
                            app.registered_repo_at(&path).map(|repo| repo.id.clone())
                        {
                            if let Some(backend) = app.backend.clone() {
                                let _ = backend.forget(&registered);
                            }
                            app.repos.retain(|repo| repo.id != registered);
                            app.composers.forget(&registered);
                            if app.selected_repo_id.as_deref() == Some(registered.as_str()) {
                                app.selected_repo_id = None;
                                app.settings.right_panel_open = false;
                            }
                            app.persist(cx);
                        }
                        app.show_toast(
                            format!(
                                "Removed the worktree at {}",
                                crate::path::contract(std::path::Path::new(&path))
                            ),
                            cx,
                        );
                        app.start_scan(cx);
                    }
                    Err(error) => {
                        match (!force)
                            .then(|| force_remove_worktree_prompt(&error, &id, &path))
                            .flatten()
                        {
                            Some(prompt) => app.confirm = Some(prompt),
                            None => app.show_error_toast(
                                format!("Could not remove the worktree: {error}"),
                                cx,
                            ),
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The workspace row already pointing at `path`, if any.
    pub(crate) fn registered_repo_at(&self, path: &str) -> Option<&Repository> {
        let target = expand_home(path);
        self.repos
            .iter()
            .find(|repo| expand_home(&repo.local_path) == target)
    }

    /// Bring a worktree into Vantage: switch to its row when it is already in
    /// the workspace, otherwise register its folder first.
    pub fn open_worktree(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(repo) = self.registered_repo_at(path).cloned() {
            self.select_repo(repo.id, cx);
            self.active_section = NavSection::Changes;
            self.inspector_tab = InspectorTab::Branches;
            cx.notify();
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        // The new row joins the group the worktree was opened from, so it is
        // where the user expects it instead of in Ungrouped.
        let group = self
            .selected_repo()
            .map(|repo| repo.workspace.clone())
            .unwrap_or_else(|| "Ungrouped".to_string());
        let add_path = path.to_string();
        cx.spawn(async move |this, cx| {
            let path_for_add = add_path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { backend.add_repo(&path_for_add) })
                .await;
            this.update(cx, |app, cx| {
                match result {
                    Ok(mut repository) => {
                        let group = app.ensure_group(&group);
                        repository.workspace = group.clone();
                        app.assignments.insert(repository.id.clone(), group);
                        app.repos.push(repository.clone());
                        app.persist(cx);
                        app.select_repo(repository.id.clone(), cx);
                        app.active_section = NavSection::Changes;
                        app.inspector_tab = InspectorTab::Branches;
                        app.show_toast(format!("Opened {}", repository.name), cx);
                        app.start_scan(cx);
                    }
                    Err(error) => {
                        app.show_error_toast(format!("Could not open the worktree: {error}"), cx)
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Re-read the selected repository's details, including its worktree list.
    /// External `git worktree` runs do not move HEAD, so the cached details
    /// would otherwise keep showing the old list.
    pub fn refresh_worktrees(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = self.selected_repo().cloned() else {
            return;
        };
        self.invalidate_details(&repo.id);
        self.ensure_details_for(&repo, cx);
        cx.notify();
    }

    /// Ask before dropping stale worktree metadata.
    pub fn ask_prune_worktrees(&mut self, repo_id: &str, cx: &mut Context<Self>) {
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        self.confirm = Some(ConfirmPrompt {
            title: "Prune missing worktrees?".to_string(),
            body: "Entries whose folders no longer exist are dropped from this repository's \
                   worktree list. Nothing on disk is deleted."
                .to_string(),
            label: "Prune",
            action: ConfirmAction::PruneWorktrees { repo_id: repo.id },
        });
        cx.notify();
    }

    /// The stash list, with restore and drop per entry.
    fn render_stash_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(modal) = self.stash_modal.clone() else {
            return div();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let mut list = div().flex().flex_col().gap(px(4.0)).w_full();
        if modal.loading {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child("Loading stashes…"),
            );
        } else if let Some(error) = &modal.error {
            list = list.child(
                overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                    .child(format!("Could not load stashes: {error}")),
            );
        } else if modal.entries.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child("No stashes in this repository."),
            );
        }
        for entry in &modal.entries {
            let index = entry.index;
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .w_full()
                    .min_h(px(40.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(OVERLAY_ROW_RADIUS))
                    .hover(move |s| s.bg(t.hover))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(W_MEDIUM)
                                    .text_color(t.text)
                                    .truncate()
                                    .child(entry.subject.clone()),
                            )
                            .child(
                                div()
                                    .font_family(REPOGLANCE_FONT_MONO)
                                    .text_size(px(11.0))
                                    .text_color(t.muted)
                                    .child(format!("stash@{{{index}}} \u{00b7} {}", entry.date)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id(gpui::SharedString::from(format!("stash-pop-{index}")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(crate::ui::HIT_TARGET_MIN))
                                    .px(px(10.0))
                                    .rounded(px(OVERLAY_ROW_RADIUS))
                                    .border_1()
                                    .border_color(t.line)
                                    .bg(t.tile)
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(W_MEDIUM)
                                    .text_color(t.text2)
                                    .hover(move |s| s.bg(t.hover))
                                    .child("Restore")
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.pop_stash_entry(index, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .id(gpui::SharedString::from(format!("stash-drop-{index}")))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(crate::ui::HIT_TARGET_MIN))
                                    .px(px(10.0))
                                    .rounded(px(OVERLAY_ROW_RADIUS))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(W_MEDIUM)
                                    .text_color(t.diverged.fg)
                                    .hover(move |s| s.bg(t.diverged.bg))
                                    .child("Drop")
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.drop_stash_entry(index, cx);
                                    })),
                            ),
                    ),
            );
        }

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.close_stash_modal(cx)),
            )
            .child(
                overlay_card(&theme, 460.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, "Stashes"))
                    .child(overlay_content().child(list))
                    .child(
                        overlay_footer(&theme).child(
                            crate::ui::secondary_button(&theme, "Close", None)
                                .id("stash-close")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.close_stash_modal(cx)),
                                ),
                        ),
                    ),
            )
    }

    /// The unmerged paths of one repository, with per-file resolution actions.
    fn render_conflict_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(dialog) = self.conflict_dialog.clone() else {
            return div();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let repo = self.repos.iter().find(|repo| repo.id == dialog.repo_id);
        let repo_name = repo
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| dialog.repo_id.clone());
        let local_path = repo.map(|repo| repo.local_path.clone()).unwrap_or_default();
        let operation = repo.and_then(|repo| repo.operation);

        let mut list = div().flex().flex_col().gap(px(6.0)).w_full();
        if dialog.loading {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .py(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child(crate::ui::spinner(
                        format!("conflicts-{}", dialog.repo_id),
                        "refresh-cw",
                        crate::ui::IconSize::Xs,
                        t.muted,
                    ))
                    .child("Loading conflicted files…"),
            );
        } else if let Some(error) = &dialog.error {
            list = list
                .child(
                    overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                        .child(format!("Could not load conflicts: {error}")),
                )
                .child(
                    crate::ui::secondary_button(&theme, "Retry", Some("refresh-cw"))
                        .id("conflict-retry")
                        .on_click(cx.listener(|this, _e, _w, cx| this.retry_conflict_dialog(cx))),
                );
        } else if dialog.entries.is_empty() {
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child("No conflicted files left in this repository."),
            );
        }

        for entry in &dialog.entries {
            let path = entry.path.clone();
            let kind = entry.kind_label();
            let repo_id = dialog.repo_id.clone();
            let open_path = if local_path.is_empty() {
                path.clone()
            } else {
                std::path::Path::new(&local_path)
                    .join(&path)
                    .to_string_lossy()
                    .to_string()
            };
            let open_selector = format!("conflict-open-{path}");
            let ours_selector = format!("conflict-ours-{path}");
            let theirs_selector = format!("conflict-theirs-{path}");

            let ours_repo = repo_id.clone();
            let ours_path = path.clone();
            let theirs_repo = repo_id;
            let theirs_path = path.clone();
            let row_selector = format!("conflict-row-{path}");

            list = list.child(
                div()
                    .id(gpui::SharedString::from(row_selector.clone()))
                    .debug_selector(move || row_selector.clone())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(OVERLAY_ROW_RADIUS))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.tile)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .w_full()
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.field)
                                    .text_size(px(10.5))
                                    .text_color(t.muted)
                                    .whitespace_nowrap()
                                    .child(kind),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .font_family(REPOGLANCE_FONT_MONO)
                                    .text_size(px(12.0))
                                    .text_color(t.text)
                                    .truncate()
                                    .child(path.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                conflict_action(&theme, format!("conflict-open-{path}"), "Open")
                                    .debug_selector(move || open_selector.clone())
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.open_in_editor(open_path.clone(), cx);
                                    })),
                            )
                            .child(
                                conflict_action(&theme, format!("conflict-ours-{path}"), "Ours")
                                    .debug_selector(move || ours_selector.clone())
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.ask_resolve_conflict(
                                            &ours_repo,
                                            &ours_path,
                                            ConflictSide::Ours,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                conflict_action(
                                    &theme,
                                    format!("conflict-theirs-{path}"),
                                    "Theirs",
                                )
                                .debug_selector(move || theirs_selector.clone())
                                .on_click(cx.listener(
                                    move |this, _e, _w, cx| {
                                        this.ask_resolve_conflict(
                                            &theirs_repo,
                                            &theirs_path,
                                            ConflictSide::Theirs,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
            );
        }

        let intro = match operation {
            Some(kind) => format!(
                "A {} is in progress in {repo_name}. Take a side per file, or open it in your \
                 editor and stage your own resolution. Continue from the banner once every file \
                 is resolved.",
                kind.label()
            ),
            None => format!("These files in {repo_name} have unmerged changes."),
        };

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.close_conflict_dialog(cx)),
            )
            .child(
                overlay_card(&theme, 560.0)
                    .debug_selector(|| "conflict-dialog".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, "Resolve conflicts"))
                    .child(
                        overlay_content()
                            .child(overlay_body(&theme, intro))
                            .child(list),
                    )
                    .child(
                        overlay_footer(&theme).child(
                            crate::ui::secondary_button(&theme, "Close", None)
                                .id("conflict-close")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.close_conflict_dialog(cx)),
                                ),
                        ),
                    ),
            )
    }

    /// Recovery browser: backup refs above trashed untracked files, each with
    /// restore and delete actions.
    fn render_recovery_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(modal) = self.recovery_modal.clone() else {
            return div();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let mut content = div().flex().flex_col().gap(px(10.0)).w_full();
        if modal.loading {
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .py(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.field)
                    .text_size(px(12.5))
                    .text_color(t.muted)
                    .child("Loading backups and trash…"),
            );
        } else if let Some(error) = &modal.error {
            content = content.child(
                overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                    .child(format!("Could not load recovery entries: {error}")),
            );
        } else {
            let mut backups = div().flex().flex_col().gap(px(4.0)).w_full().child(
                div()
                    .px(px(2.0))
                    .text_size(px(11.5))
                    .font_weight(W_SEMIBOLD)
                    .text_color(t.muted)
                    .child("BACKUPS"),
            );
            if modal.backups.is_empty() {
                backups = backups.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .py(px(14.0))
                        .rounded(px(9.0))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.field)
                        .text_size(px(12.5))
                        .text_color(t.muted)
                        .child("No backups in this repository yet."),
                );
            }
            for (index, backup) in modal.backups.iter().enumerate() {
                let backup_for_restore = backup.clone();
                let backup_for_delete = backup.clone();
                let repo_for_restore = modal.repo_id.clone();
                let repo_for_delete = modal.repo_id.clone();
                backups = backups.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .w_full()
                        .min_h(px(44.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(OVERLAY_ROW_RADIUS))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.tile)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(W_MEDIUM)
                                        .text_color(t.text)
                                        .truncate()
                                        .child(backup.description.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(REPOGLANCE_FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(t.muted)
                                        .child(format!(
                                            "{} · {}",
                                            backup.kind,
                                            recovery_time_label(&backup.created_at)
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id(gpui::SharedString::from(format!(
                                            "recovery-restore-{index}"
                                        )))
                                        .debug_selector(move || format!("recovery-restore-{index}"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(crate::ui::HIT_TARGET_MIN))
                                        .px(px(10.0))
                                        .rounded(px(OVERLAY_ROW_RADIUS))
                                        .border_1()
                                        .border_color(t.line)
                                        .bg(t.tile)
                                        .cursor_pointer()
                                        .text_size(px(12.0))
                                        .font_weight(W_MEDIUM)
                                        .text_color(t.text2)
                                        .hover(move |s| s.bg(t.hover))
                                        .child("Restore")
                                        .on_click(cx.listener(move |this, _e, _w, cx| {
                                            this.ask_restore_backup(
                                                &repo_for_restore,
                                                &backup_for_restore,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    div()
                                        .id(gpui::SharedString::from(format!(
                                            "recovery-delete-{index}"
                                        )))
                                        .debug_selector(move || format!("recovery-delete-{index}"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(crate::ui::HIT_TARGET_MIN))
                                        .px(px(10.0))
                                        .rounded(px(OVERLAY_ROW_RADIUS))
                                        .cursor_pointer()
                                        .text_size(px(12.0))
                                        .font_weight(W_MEDIUM)
                                        .text_color(t.diverged.fg)
                                        .hover(move |s| s.bg(t.diverged.bg))
                                        .child("Delete")
                                        .on_click(cx.listener(move |this, _e, _w, cx| {
                                            this.ask_delete_backup(
                                                &repo_for_delete,
                                                &backup_for_delete,
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                );
            }

            let mut trash = div().flex().flex_col().gap(px(4.0)).w_full().child(
                div()
                    .px(px(2.0))
                    .text_size(px(11.5))
                    .font_weight(W_SEMIBOLD)
                    .text_color(t.muted)
                    .child("TRASH"),
            );
            if modal.trash.is_empty() {
                trash = trash.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .py(px(14.0))
                        .rounded(px(9.0))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.field)
                        .text_size(px(12.5))
                        .text_color(t.muted)
                        .child("No trashed untracked files."),
                );
            }
            for (index, entry) in modal.trash.iter().enumerate() {
                let entry_for_restore = entry.clone();
                let entry_for_delete = entry.clone();
                let repo_for_restore = modal.repo_id.clone();
                let repo_for_delete = modal.repo_id.clone();
                let meta = format!(
                    "{} · {}{}",
                    recovery_time_label(&entry.created_at),
                    format_trash_size(entry.size_bytes),
                    if entry.destination_exists {
                        " · path exists (will confirm overwrite)"
                    } else {
                        ""
                    }
                );
                trash = trash.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .w_full()
                        .min_h(px(44.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(OVERLAY_ROW_RADIUS))
                        .border_1()
                        .border_color(t.line)
                        .bg(t.tile)
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .font_family(REPOGLANCE_FONT_MONO)
                                        .text_size(px(12.0))
                                        .font_weight(W_MEDIUM)
                                        .text_color(t.text)
                                        .truncate()
                                        .child(entry.original_path.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(REPOGLANCE_FONT_MONO)
                                        .text_size(px(11.0))
                                        .text_color(t.muted)
                                        .truncate()
                                        .child(meta),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .id(gpui::SharedString::from(format!(
                                            "trash-restore-{index}"
                                        )))
                                        .debug_selector(move || format!("trash-restore-{index}"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(crate::ui::HIT_TARGET_MIN))
                                        .px(px(10.0))
                                        .rounded(px(OVERLAY_ROW_RADIUS))
                                        .border_1()
                                        .border_color(t.line)
                                        .bg(t.tile)
                                        .cursor_pointer()
                                        .text_size(px(12.0))
                                        .font_weight(W_MEDIUM)
                                        .text_color(t.text2)
                                        .hover(move |s| s.bg(t.hover))
                                        .child("Restore")
                                        .on_click(cx.listener(move |this, _e, _w, cx| {
                                            this.ask_restore_trash(
                                                &repo_for_restore,
                                                &entry_for_restore,
                                                cx,
                                            );
                                        })),
                                )
                                .child(
                                    div()
                                        .id(gpui::SharedString::from(format!(
                                            "trash-delete-{index}"
                                        )))
                                        .debug_selector(move || format!("trash-delete-{index}"))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .h(px(crate::ui::HIT_TARGET_MIN))
                                        .px(px(10.0))
                                        .rounded(px(OVERLAY_ROW_RADIUS))
                                        .cursor_pointer()
                                        .text_size(px(12.0))
                                        .font_weight(W_MEDIUM)
                                        .text_color(t.diverged.fg)
                                        .hover(move |s| s.bg(t.diverged.bg))
                                        .child("Delete")
                                        .on_click(cx.listener(move |this, _e, _w, cx| {
                                            this.ask_delete_trash(
                                                &repo_for_delete,
                                                &entry_for_delete,
                                                cx,
                                            );
                                        })),
                                ),
                        ),
                );
            }

            content = content.child(
                div()
                    .id("recovery-list")
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .child(backups)
                    .child(trash),
            );
        }

        let open_repo = modal.repo_id.clone();
        let prune_repo = modal.repo_id.clone();
        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.close_recovery_modal(cx)),
            )
            .child(
                overlay_card(&theme, 560.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .debug_selector(|| "recovery-modal".to_string())
                    .child(overlay_header(&theme, "Recover changes"))
                    .child(overlay_content().child(content))
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Open trash folder", None)
                                    .id("recovery-open-trash")
                                    .debug_selector(|| "recovery-open-trash".to_string())
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.open_trash_folder(&open_repo, cx);
                                    })),
                            )
                            .child(
                                crate::ui::secondary_button(&theme, "Prune old", None)
                                    .id("recovery-prune")
                                    .debug_selector(|| "recovery-prune".to_string())
                                    .on_click(cx.listener(move |this, _e, _w, cx| {
                                        this.ask_prune_backups(&prune_repo, cx);
                                    })),
                            )
                            .child(
                                crate::ui::secondary_button(&theme, "Close", None)
                                    .id("recovery-close")
                                    .debug_selector(|| "recovery-close".to_string())
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.close_recovery_modal(cx);
                                    })),
                            ),
                    ),
            )
    }

    /// Dialog for starting a repository: name, folder, and a starter ignore file.
    fn render_new_repo_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.new_repo_name_focus, cx);
        }

        let label = if self.is_creating_repo {
            "Creating…"
        } else {
            "Create repository"
        };
        let mut confirm = crate::ui::primary_button(&theme, label, None)
            .id("new-repo-confirm")
            .on_click(cx.listener(|this, _e, _w, cx| this.submit_new_repo(cx)));
        if self.is_creating_repo {
            confirm = confirm.opacity(0.6);
        }

        let ignore = self.new_repo_gitignore;
        let toggle = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                crate::ui::checkbox(&theme, ignore)
                    .id("new-repo-gitignore")
                    .debug_selector(|| "new-repo-gitignore-target".to_string())
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.new_repo_gitignore = !this.new_repo_gitignore;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(t.text2)
                    .child("Add a starter .gitignore"),
            );

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.close_new_repo_modal(cx)),
            )
            .child(
                overlay_card(&theme, 460.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, "New repository"))
                    .child(
                        overlay_content()
                            .child(overlay_body(
                                &theme,
                                "A folder is created inside the destination, initialised as a Git \
                                 repository and added to the list.",
                            ))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .child(crate::ui::field_label(&theme, "Repository name"))
                                    .child(self.text_field(
                                        FieldId::NewRepoName,
                                        "Repository name",
                                        crate::ui::FieldVariant::Form,
                                        window,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .child(crate::ui::field_label(&theme, "Destination folder"))
                                    .child(self.text_field(
                                        FieldId::NewRepoParent,
                                        "Destination folder",
                                        crate::ui::FieldVariant::Form,
                                        window,
                                        cx,
                                    )),
                            )
                            .child(toggle)
                            .child(crate::ui::keyboard_hint(
                                &theme,
                                "Enter creates · Esc cancels",
                            )),
                    )
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("new-repo-cancel")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.close_new_repo_modal(cx)
                                    })),
                            )
                            .child(confirm),
                    ),
            )
    }

    /// Dialog for cloning a repository: where from, and into which folder.
    fn render_clone_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let cancelling = self
            .clone_cancel
            .as_ref()
            .is_some_and(vantage_core::CancelToken::is_cancelled);
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.clone_url_focus, cx);
        }

        let label = if cancelling {
            "Cancelling…"
        } else if self.is_cloning {
            "Cloning…"
        } else {
            "Clone"
        };
        let mut confirm = crate::ui::primary_button(&theme, label, None)
            .id("clone-confirm")
            .on_click(cx.listener(|this, _e, _w, cx| this.submit_clone(cx)));
        if self.is_cloning {
            confirm = confirm.opacity(0.6);
        }

        let progress = self.clone_progress.as_deref().unwrap_or("Starting clone…");
        let cancel_label = if cancelling {
            "Cancelling…"
        } else if self.is_cloning {
            "Cancel clone"
        } else {
            "Cancel"
        };
        let cancel = crate::ui::secondary_button(&theme, cancel_label, None)
            .id("clone-cancel")
            .debug_selector(|| "clone-cancel".to_string())
            .when(cancelling, |button| button.opacity(0.6))
            .on_click(cx.listener(|this, _e, _w, cx| {
                if this.is_cloning {
                    this.cancel_clone(cx);
                } else {
                    this.close_clone_modal(cx);
                }
            }));

        let mut body = overlay_content()
            .child(overlay_body(
                &theme,
                "A URL, or a GitHub shorthand like owner/repo. The folder is created inside the \
                 destination.",
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(crate::ui::field_label(&theme, "Repository URL"))
                    .child(self.text_field(
                        FieldId::CloneUrl,
                        "https://github.com/owner/repo.git",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(crate::ui::field_label(&theme, "Destination folder"))
                    .child(self.text_field(
                        FieldId::CloneParent,
                        "Destination folder",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    )),
            )
            .child(crate::ui::keyboard_hint(
                &theme,
                "Enter clones · Esc cancels",
            ));

        if let Some(failure) = self.clone_failure.as_ref() {
            let (background, border, text) = match failure {
                CloneFailure::Cancelled => (t.tile, t.line, t.text2),
                CloneFailure::Failed(_) => {
                    (t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                }
            };
            body = body.child(
                overlay_notice(background, border, text)
                    .debug_selector(|| "clone-error".to_string())
                    .child(failure.message().to_string()),
            );
        }
        if self.is_cloning {
            body = body.child(
                div()
                    .debug_selector(|| "clone-progress".to_string())
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.line)
                    .bg(t.field)
                    .child(crate::ui::spinner(
                        "clone",
                        "refresh-cw",
                        crate::ui::IconSize::Xs,
                        t.accent,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(12.5))
                            .text_color(t.text2)
                            .truncate()
                            .child(progress.to_string()),
                    ),
            );
        }

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.close_clone_modal(cx)),
            )
            .child(
                overlay_card(&theme, 460.0)
                    .debug_selector(|| "clone-card".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, "Clone a repository"))
                    .child(body)
                    .child(overlay_footer(&theme).child(cancel).child(confirm)),
            )
    }

    /// Banner above the detail content when a repository is mid-operation, a
    /// squash merge waits for its commit, or a rewritten branch needs a force
    /// push. Rendered by both the workbench and the dashboard inspector.
    pub fn render_operation_banner(
        &self,
        repo: &Repository,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let state = operation_banner(
            repo,
            self.pending_squash_merges.get(&repo.id),
            self.force_push_hints.contains(&repo.id),
        )?;
        let theme = self.theme;
        let t = theme.repoglance;
        let busy = self.busy_repos.contains_key(&repo.id);
        let repo_id = repo.id.clone();

        let (title, body, tone): (String, String, gpui::Rgba) = match &state {
            OperationBanner::InProgress {
                kind,
                has_conflicts,
            } => (
                format!("A {} is in progress", kind.label()),
                if *has_conflicts {
                    "Resolve the conflicted files and stage them, then Continue. Abort restores \
                     the branch to its state before the operation."
                        .to_string()
                } else {
                    "Continue finishes it. Abort restores the branch to its state before the \
                     operation."
                        .to_string()
                },
                t.diverged.fg,
            ),
            OperationBanner::SquashMerge {
                branch,
                has_conflicts,
            } => (
                format!("Squash merge from {branch} is waiting"),
                if *has_conflicts {
                    "Resolve the conflicted files and stage them, then Continue to create the \
                     squashed commit. Abort discards the merge."
                        .to_string()
                } else {
                    "Continue creates the squashed commit with its prepared message. Abort \
                     discards the merge."
                        .to_string()
                },
                t.diverged.fg,
            ),
            OperationBanner::ForcePush => (
                "Force push required".to_string(),
                "The rebase rewrote commits that already exist on the remote, so a normal push \
                 is rejected. Force push uses --force-with-lease."
                    .to_string(),
                t.ci_run,
            ),
        };

        let mut buttons = div().flex().items_center().gap(px(8.0)).flex_shrink_0();
        match &state {
            OperationBanner::InProgress { has_conflicts, .. } => {
                if *has_conflicts {
                    let resolve_id = repo_id.clone();
                    buttons = buttons.child(
                        crate::ui::secondary_button(&theme, "Resolve conflicts…", None)
                            .id("operation-banner-resolve")
                            .debug_selector(|| "operation-banner-resolve".to_string())
                            .on_click(cx.listener(move |this, _e, _w, cx| {
                                this.open_conflict_dialog(&resolve_id, cx);
                            })),
                    );
                }
                let continue_id = repo_id.clone();
                let abort_id = repo_id.clone();
                if *has_conflicts || busy {
                    buttons = buttons.child(
                        crate::ui::disabled_button(&theme, "Continue")
                            .id("operation-banner-continue")
                            .debug_selector(|| "operation-banner-continue".to_string()),
                    );
                } else {
                    buttons = buttons.child(
                        crate::ui::secondary_button(&theme, "Continue", None)
                            .id("operation-banner-continue")
                            .debug_selector(|| "operation-banner-continue".to_string())
                            .on_click(cx.listener(move |this, _e, _w, cx| {
                                this.ask_continue_operation(&continue_id, cx);
                            })),
                    );
                }
                buttons = buttons.child(
                    crate::ui::secondary_button(&theme, "Abort", None)
                        .id("operation-banner-abort")
                        .debug_selector(|| "operation-banner-abort".to_string())
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.ask_abort_operation(&abort_id, cx);
                        })),
                );
            }
            OperationBanner::SquashMerge { has_conflicts, .. } => {
                let continue_id = repo_id.clone();
                let abort_id = repo_id.clone();
                if *has_conflicts || busy {
                    buttons = buttons.child(crate::ui::disabled_button(&theme, "Continue"));
                } else {
                    buttons = buttons.child(
                        crate::ui::secondary_button(&theme, "Continue", None)
                            .id("operation-continue")
                            .on_click(cx.listener(move |this, _e, _w, cx| {
                                this.continue_repository_operation(&continue_id, cx);
                            })),
                    );
                }
                buttons = buttons.child(
                    crate::ui::secondary_button(&theme, "Abort", None)
                        .id("operation-abort")
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.ask_abort_operation(&abort_id, cx);
                        })),
                );
            }
            OperationBanner::ForcePush => {
                let force_id = repo_id.clone();
                let dismiss_id = repo_id.clone();
                buttons = buttons
                    .child(
                        crate::ui::secondary_button(&theme, "Dismiss", None)
                            .id("force-push-dismiss")
                            .on_click(cx.listener(move |this, _e, _w, cx| {
                                this.dismiss_force_push_hint(&dismiss_id, cx);
                            })),
                    )
                    .child(
                        crate::ui::primary_button(&theme, "Force push", Some("cloud-up"))
                            .id("force-push")
                            .on_click(cx.listener(move |this, _e, _w, cx| {
                                this.ask_force_push(&force_id, cx);
                            })),
                    );
            }
        }

        Some(
            div()
                .debug_selector(|| "operation-banner".to_string())
                .flex()
                .items_start()
                .justify_between()
                .gap(px(16.0))
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(alpha(tone, 0.30))
                .bg(alpha(tone, 0.08))
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .min_w(px(0.0))
                        .child(crate::ui::icon(
                            "alert-triangle",
                            crate::ui::IconSize::Sm,
                            tone,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .min_w(px(0.0))
                                .child(div().sm().semibold().fg(tone).child(title))
                                .child(div().xs().fg(t.text2).child(body)),
                        ),
                )
                .child(buttons)
                .into_any_element(),
        )
    }

    /// Small dialog for a destructive action: what will happen, and one way out.
    fn render_confirm_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let Some(prompt) = self.confirm.clone() else {
            return div();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let stash_prompt = matches!(&prompt.action, ConfirmAction::StashAndContinue { .. });
        let include_untracked = matches!(
            &prompt.action,
            ConfirmAction::StashAndContinue {
                include_untracked: true,
                ..
            }
        );
        let mut content = overlay_content().child(overlay_body(&theme, prompt.body));
        if stash_prompt {
            let t = theme.repoglance;
            content = content.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        crate::ui::checkbox(&theme, include_untracked)
                            .id("confirm-include-untracked")
                            .debug_selector(|| "confirm-include-untracked-target".to_string())
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.toggle_confirm_include_untracked(cx)
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(W_MEDIUM)
                                    .text_color(t.text)
                                    .child("Include untracked files"),
                            )
                            .child(div().text_size(px(11.5)).text_color(t.muted).child(
                                "Off: only tracked changes are stashed; untracked \
                                         files stay in place.",
                            )),
                    ),
            );
        }

        let confirm_button = if stash_prompt {
            crate::ui::primary_button(&theme, prompt.label, None)
        } else {
            crate::ui::destructive_button(&theme, prompt.label)
        };

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_confirm(cx)),
            )
            .child(
                overlay_card(&theme, 420.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, prompt.title))
                    .child(content)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("confirm-cancel")
                                    .on_click(
                                        cx.listener(|this, _e, _w, cx| this.cancel_confirm(cx)),
                                    ),
                            )
                            .child(
                                confirm_button.id("confirm-ok").on_click(
                                    cx.listener(|this, _e, _w, cx| this.submit_confirm(cx)),
                                ),
                            ),
                    ),
            )
    }

    /// Prompt to initialize LFS and pull its objects for a newly added repo.
    fn render_lfs_prompt_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let Some(prompt) = self.lfs_prompt.clone() else {
            return div();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }
        let tracked = prompt.info.tracked_files.len();
        let detail = if tracked > 0 {
            format!(
                "{} tracks {} with Git LFS. Initialize LFS locally and download its files?",
                prompt.repo_name,
                match tracked {
                    1 => "1 file".to_string(),
                    count => format!("{count} files"),
                }
            )
        } else {
            format!(
                "{} uses Git LFS filters. Initialize LFS locally and download its files?",
                prompt.repo_name
            )
        };

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.dismiss_lfs_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 440.0)
                    .debug_selector(|| "lfs-prompt-card".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, "Initialize Git LFS?"))
                    .child(
                        overlay_content()
                            .child(overlay_body(&theme, detail))
                            .child(overlay_body(
                                &theme,
                                "Runs `git lfs install --local` and `git lfs pull` for this repository.",
                            )),
                    )
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Not now", None)
                                    .id("lfs-prompt-cancel")
                                    .on_click(
                                        cx.listener(|this, _e, _w, cx| this.dismiss_lfs_prompt(cx)),
                                    ),
                            )
                            .child(
                                crate::ui::primary_button(&theme, "Initialize LFS", None)
                                    .id("lfs-prompt-confirm")
                                    .on_click(
                                        cx.listener(|this, _e, _w, cx| this.confirm_lfs_prompt(cx)),
                                    ),
                            ),
                    ),
            )
    }

    /// Confirmation and target picker for cherry-picking the selected commits.
    fn render_cherry_prompt(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.cherry_prompt.clone() else {
            return div();
        };
        let new_branch = prompt.target == CherryPickTargetChoice::NewBranch;
        if new_branch {
            if !self.cherry_focus.is_focused(window) {
                window.focus(&self.cherry_focus, cx);
            }
        } else if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let repo = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned();
        let repo_label = repo
            .as_ref()
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| prompt.repo_id.clone());
        let current_branch = repo
            .as_ref()
            .map(|repo| repo.current_branch.clone())
            .unwrap_or_default();
        let is_detached = repo.as_ref().is_some_and(|repo| repo.is_detached);
        let other_branches: Vec<String> = repo
            .as_ref()
            .map(|repo| {
                repo.branches
                    .iter()
                    .filter(|branch| !branch.is_current && !branch.name.starts_with("remotes/"))
                    .map(|branch| branch.name.clone())
                    .collect()
            })
            .unwrap_or_default();

        let count = prompt.shas.len();
        let commits_label = if count == 1 {
            format!(
                "1 commit ({})",
                prompt
                    .shas
                    .first()
                    .map(|sha| sha.chars().take(7).collect::<String>())
                    .unwrap_or_default()
            )
        } else {
            format!("{count} commits")
        };
        let title = format!("Cherry-pick {commits_label}");

        let mut body = overlay_content();
        body = body.child(
            div()
                .text_size(px(12.0))
                .font_weight(W_MEDIUM)
                .text_color(t.muted)
                .child(format!("Repository: {repo_label}")),
        );
        body = body.child(
            div()
                .text_size(px(12.5))
                .font_weight(W_SEMIBOLD)
                .text_color(t.text)
                .child("Cherry-pick onto:"),
        );
        if is_detached {
            body = body.child(
                overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                    .child("HEAD is detached. Check out a branch before cherry-picking."),
            );
        }
        let current_selected = prompt.target == CherryPickTargetChoice::CurrentBranch;
        body = body.child(
            overlay_option_row(
                &theme,
                gpui::SharedString::from("cherry-target-current"),
                format!("Current branch ({current_branch})"),
                current_selected,
            )
            .on_click(cx.listener(|this, _e, _w, cx| {
                this.set_cherry_target(CherryPickTargetChoice::CurrentBranch, cx);
            })),
        );
        for branch in other_branches {
            let selected = prompt.target == CherryPickTargetChoice::Branch(branch.clone());
            let target = CherryPickTargetChoice::Branch(branch.clone());
            body = body.child(
                overlay_option_row(
                    &theme,
                    gpui::SharedString::from(format!("cherry-target-branch-{branch}")),
                    branch.clone(),
                    selected,
                )
                .on_click(cx.listener(move |this, _e, _w, cx| {
                    this.set_cherry_target(target.clone(), cx);
                })),
            );
        }
        body = body.child(
            overlay_option_row(
                &theme,
                gpui::SharedString::from("cherry-target-new"),
                "New branch…".to_string(),
                new_branch,
            )
            .on_click(cx.listener(|this, _e, _w, cx| {
                this.set_cherry_target(CherryPickTargetChoice::NewBranch, cx);
            })),
        );
        if new_branch {
            body = body
                .child(crate::ui::field_label(&theme, "New branch name"))
                .child(self.text_field(
                    FieldId::CherryBranch,
                    "New branch name",
                    crate::ui::FieldVariant::Form,
                    window,
                    cx,
                ))
                .child(crate::ui::keyboard_hint(
                    &theme,
                    "Enter confirms · Esc cancels",
                ));
        }
        body = body.child(
            overlay_notice(t.surface_subtle, alpha(t.border_default, 1.0), t.muted).child(
                "Needs a clean working tree. If a commit conflicts, Git pauses and the operation \
                 banner lets you Continue after resolving or Abort to roll back.",
            ),
        );

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_cherry_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 460.0)
                    .debug_selector(|| "cherry-card".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("cherry-cancel")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.cancel_cherry_prompt(cx)
                                    })),
                            )
                            .child(
                                crate::ui::primary_button(&theme, "Cherry-pick", None)
                                    .id("cherry-confirm")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.submit_cherry_prompt(cx)
                                    })),
                            ),
                    ),
            )
    }

    /// Small dialog for a branch action: a name to type, or a delete to confirm.
    fn render_branch_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.branch_prompt.clone() else {
            return div().into_any_element();
        };

        // The dialog owns the keyboard while it is open. A delete prompt has no
        // field, so the card itself takes focus and Escape still works.
        if !self.modal_focus.contains_focused(window, cx) {
            if matches!(
                self.branch_prompt.as_ref().map(|prompt| &prompt.kind),
                Some(
                    BranchPromptKind::Create { .. }
                        | BranchPromptKind::CreateFromCommit { .. }
                        | BranchPromptKind::Rename { .. }
                )
            ) {
                window.focus(&self.branch_focus, cx);
            } else {
                window.focus(&self.modal_focus, cx);
            }
        }

        let (title, action_label, destructive) = match &prompt.kind {
            BranchPromptKind::Create { base } => {
                (format!("New branch from {base}"), "Create branch", false)
            }
            BranchPromptKind::CreateFromCommit { short, .. } => {
                (format!("New branch from {short}"), "Create branch", false)
            }
            BranchPromptKind::Rename { from } => (format!("Rename {from}"), "Rename", false),
            BranchPromptKind::Delete { name } => (format!("Delete {name}?"), "Delete", true),
            BranchPromptKind::ForceDelete { name } => {
                (format!("Force delete {name}?"), "Force delete", true)
            }
        };
        let repo_label = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| prompt.repo_id.clone());

        let mut body = overlay_content();
        body = body.child(
            div()
                .text_size(px(12.0))
                .font_weight(W_MEDIUM)
                .text_color(t.muted)
                .child(format!("Repository: {repo_label}")),
        );
        match &prompt.kind {
            BranchPromptKind::Delete { name } => {
                body = body.child(
                    overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg).child(
                        format!(
                            "{name} is removed only when every commit is merged into the current \
                             branch or its upstream. If Git refuses because it has unmerged work, \
                             you can confirm a force delete next."
                        ),
                    ),
                )
            }
            BranchPromptKind::ForceDelete { name } => {
                body = body.child(
                    overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg).child(
                        format!(
                            "{name} has commits that are not merged into the current branch or its \
                             upstream, so Git refused the normal delete. Force-deleting removes the \
                             branch pointer, and commits reachable only from it may be lost. This \
                             cannot be undone."
                        ),
                    ),
                )
            }
            _ => {
                body = body
                    .child(crate::ui::field_label(&theme, "Branch name"))
                    .child(self.text_field(
                        FieldId::BranchName,
                        "Branch name",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    ))
                    .child(crate::ui::keyboard_hint(
                        &theme,
                        "Enter confirms · Esc cancels",
                    ))
            }
        }

        let confirm_button = if destructive {
            crate::ui::destructive_button(&theme, action_label)
        } else {
            crate::ui::primary_button(&theme, action_label, None)
        };
        let confirm = confirm_button
            .id("branch-modal-confirm")
            .on_click(cx.listener(|this, _e, _w, cx| this.submit_branch_prompt(cx)));

        // One absolute layer covers the window: dim it, centre the card in it,
        // and dismiss on any press that the card itself did not take.
        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_branch_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 420.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    // A click inside the dialog is not a click on the backdrop.
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("branch-modal-cancel")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.cancel_branch_prompt(cx)
                                    })),
                            )
                            .child(confirm),
                    ),
            )
            .into_any_element()
    }

    fn render_tag_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.tag_prompt.clone() else {
            return div().into_any_element();
        };

        // The dialog owns the keyboard while it is open. Delete prompts have no
        // field, so the card itself takes focus and Escape still works.
        if !self.modal_focus.contains_focused(window, cx) {
            if matches!(
                self.tag_prompt.as_ref().map(|prompt| &prompt.kind),
                Some(TagPromptKind::Create { .. })
            ) {
                window.focus(&self.tag_name_focus, cx);
            } else {
                window.focus(&self.modal_focus, cx);
            }
        }

        let (title, action_label, destructive) = match &prompt.kind {
            TagPromptKind::Create { target } => {
                let target = target
                    .as_deref()
                    .map(|sha| sha.chars().take(7).collect::<String>())
                    .unwrap_or_else(|| "HEAD".to_string());
                (format!("New tag at {target}"), "Create tag", false)
            }
            TagPromptKind::Delete { name } => (format!("Delete {name}?"), "Delete tag", true),
            TagPromptKind::ForceDelete { name } => {
                (format!("Force delete {name}?"), "Force delete", true)
            }
        };
        let repo_label = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| prompt.repo_id.clone());

        let mut body = overlay_content();
        body = body.child(
            div()
                .text_size(px(12.0))
                .font_weight(W_MEDIUM)
                .text_color(t.muted)
                .child(format!("Repository: {repo_label}")),
        );
        match &prompt.kind {
            TagPromptKind::Create { .. } => {
                body = body
                    .child(crate::ui::field_label(&theme, "Tag name"))
                    .child(self.text_field(
                        FieldId::TagName,
                        "Tag name",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    ))
                    .child(crate::ui::field_label(&theme, "Message (optional)"))
                    .child(self.text_field(
                        FieldId::TagMessage,
                        "Message (optional)",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    ))
                    .child(crate::ui::keyboard_hint(
                        &theme,
                        "Empty message creates a lightweight tag · Enter confirms · Esc cancels",
                    ))
            }
            TagPromptKind::Delete { name } => {
                body = body.child(
                    overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg).child(
                        format!(
                        "{name} is removed from this repository only. If it also exists on origin \
                         it stays there: Vantage checks first and asks before deleting a tag whose \
                         remote copy would remain."
                    ),
                    ),
                )
            }
            TagPromptKind::ForceDelete { name } => {
                body = body.child(
                    overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg).child(
                        format!(
                        "{name} still exists on origin, so only the local tag is deleted. The \
                         remote tag stays until you delete it there. This cannot be undone locally."
                    ),
                    ),
                )
            }
        }

        let confirm_button = if destructive {
            crate::ui::destructive_button(&theme, action_label)
        } else {
            crate::ui::primary_button(&theme, action_label, None)
        };
        let confirm = confirm_button
            .id("tag-modal-confirm")
            .debug_selector(|| "tag-modal-confirm".to_string())
            .on_click(cx.listener(|this, _e, _w, cx| this.submit_tag_prompt(cx)));
        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_tag_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 420.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("tag-modal-cancel")
                                    .debug_selector(|| "tag-modal-cancel".to_string())
                                    .on_click(
                                        cx.listener(|this, _e, _w, cx| this.cancel_tag_prompt(cx)),
                                    ),
                            )
                            .child(confirm),
                    ),
            )
            .into_any_element()
    }

    fn render_alias_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.alias_prompt.clone() else {
            return div().into_any_element();
        };
        if !self.alias_focus.is_focused(window) && !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.alias_focus, cx);
        }

        let title = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .map(|repo| format!("Rename {}", repo.name))
            .unwrap_or_else(|| "Rename repository".to_string());

        let body = overlay_content()
            .child(crate::ui::field_label(&theme, "Display name"))
            .child(self.text_field(
                FieldId::RepoAlias,
                "Leave empty to use the folder name",
                crate::ui::FieldVariant::Form,
                window,
                cx,
            ))
            .child(crate::ui::keyboard_hint(
                &theme,
                "Enter saves · Esc cancels · empty clears",
            ))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(W_MEDIUM)
                    .text_color(t.muted)
                    .child("Only the name shown in Vantage changes; the folder stays where it is."),
            );

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_alias_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 420.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("alias-modal-cancel")
                                    .on_click(
                                        cx.listener(|this, _e, _w, cx| {
                                            this.cancel_alias_prompt(cx)
                                        }),
                                    ),
                            )
                            .child(
                                crate::ui::primary_button(&theme, "Save", None)
                                    .id("alias-modal-save")
                                    .on_click(
                                        cx.listener(|this, _e, _w, cx| {
                                            this.submit_alias_prompt(cx)
                                        }),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_worktree_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.worktree_prompt.clone() else {
            return div().into_any_element();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.worktree_branch_focus, cx);
        }

        let repo = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned();
        let repo_label = repo
            .as_ref()
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| prompt.repo_id.clone());
        let mode = self.worktree_source;

        let mut body = overlay_content();
        body = body.child(
            div()
                .text_size(px(12.0))
                .font_weight(W_MEDIUM)
                .text_color(t.muted)
                .child(format!("Repository: {repo_label}")),
        );

        let choices =
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .children(WorktreeSourceMode::ALL.map(|choice| {
                    crate::ui::choice_button(
                        &theme,
                        choice.label(),
                        choice == mode,
                        format!("worktree-source-{}", choice.label()),
                    )
                    .debug_selector(move || format!("worktree-source-{}", choice.label()))
                    .on_click(cx.listener(move |this, _e, _w, cx| {
                        this.set_worktree_source(choice, cx);
                    }))
                }));
        body = body
            .child(crate::ui::field_label(&theme, "Branch source"))
            .child(choices);

        let branch_label = match mode {
            WorktreeSourceMode::New => "New branch name",
            WorktreeSourceMode::Local => "Existing local branch",
            WorktreeSourceMode::Remote => "Remote-tracking branch",
        };
        body = body
            .child(crate::ui::field_label(&theme, branch_label))
            .child(self.text_field(
                FieldId::WorktreeBranch,
                mode.branch_placeholder(),
                crate::ui::FieldVariant::Form,
                window,
                cx,
            ));

        // Quick picks for the branches the row already knows about.
        if mode == WorktreeSourceMode::Local {
            if let Some(repo) = &repo {
                if !repo.branches.is_empty() {
                    let picks = div().flex().flex_wrap().gap(px(6.0)).children(
                        repo.branches.iter().take(12).map(|branch| {
                            let name = branch.name.clone();
                            let selected = self.worktree_branch.value == name;
                            let pick = name.clone();
                            crate::ui::choice_button(
                                &theme,
                                name.clone(),
                                selected,
                                format!("worktree-branch-pick-{name}"),
                            )
                            .debug_selector(move || format!("worktree-branch-pick-{name}"))
                            .on_click(cx.listener(
                                move |this, _e, _w, cx| {
                                    this.worktree_branch.set(pick.clone());
                                    cx.notify();
                                },
                            ))
                        }),
                    );
                    body = body.child(picks);
                }
            }
        }

        body = body
            .child(crate::ui::field_label(&theme, "Worktree folder"))
            .child(self.text_field(
                FieldId::WorktreePath,
                "Leave empty for the suggested folder",
                crate::ui::FieldVariant::Form,
                window,
                cx,
            ));

        if let Some(repo) = &repo {
            if let Some(suggestion) = self.worktree_suggestion(repo) {
                body = body.child(
                    div()
                        .truncate()
                        .text_size(px(11.5))
                        .text_color(t.muted)
                        .child(format!("Suggested: {}", crate::path::contract(&suggestion))),
                );
            }
        }
        body = body.child(crate::ui::keyboard_hint(
            &theme,
            "Enter confirms · Esc cancels",
        ));

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_worktree_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 460.0)
                    .debug_selector(|| "worktree-modal".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, "New worktree"))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("worktree-modal-cancel")
                                    .debug_selector(|| "worktree-modal-cancel".to_string())
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.cancel_worktree_prompt(cx)
                                    })),
                            )
                            .child(
                                crate::ui::primary_button(&theme, "Create worktree", None)
                                    .id("worktree-modal-confirm")
                                    .debug_selector(|| "worktree-modal-confirm".to_string())
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.submit_worktree_prompt(cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Choose what happens to uncommitted changes before switching or creating
    /// a branch. Shown when the saved default is "Ask every time", and reopened
    /// with Git's error when a Bring switch collides with the target.
    fn render_checkout_modal(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.checkout_prompt.clone() else {
            return div().into_any_element();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }

        let repo = self
            .repos
            .iter()
            .find(|repo| repo.id == prompt.repo_id)
            .cloned();
        let repo_label = repo
            .as_ref()
            .map(|repo| repo.name.clone())
            .unwrap_or_else(|| prompt.repo_id.clone());
        let changes = repo
            .as_ref()
            .map(|repo| repo.uncommitted_files.len())
            .unwrap_or(0);
        let untracked = repo.as_ref().is_some_and(repo_has_untracked);
        let target = prompt.kind.target_name().to_string();
        let source = prompt.source_branch.clone();
        let title = match &prompt.kind {
            CheckoutKind::Checkout { .. } => format!("Switch to {target}?"),
            CheckoutKind::CreateBranch { .. } => format!("Create {target}?"),
        };

        let mut body = overlay_content();
        body = body.child(
            div()
                .text_size(px(12.0))
                .font_weight(W_MEDIUM)
                .text_color(t.muted)
                .child(format!("Repository: {repo_label}")),
        );
        let change_summary = if changes == 1 {
            format!("1 uncommitted change on {source}")
        } else if changes > 0 {
            format!("{changes} uncommitted changes on {source}")
        } else {
            format!("uncommitted changes on {source}")
        };
        body = body.child(overlay_body(
            &theme,
            format!(
                "There are {change_summary}. Choose what Git should do with them before \
                 switching to {target}."
            ),
        ));
        if let Some(error) = &prompt.error {
            body = body.child(
                overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg).child(
                    format!("{error} Nothing was switched. Pick another option or cancel."),
                ),
            );
        }

        for action in [DirtyAction::Leave, DirtyAction::Bring, DirtyAction::Stash] {
            let selected = prompt.choice == action;
            let (id, selector, option_title, description) = match action {
                DirtyAction::Leave => (
                    "checkout-choice-leave",
                    "checkout-choice-leave",
                    format!("Leave changes on {source}"),
                    format!(
                        "Stash the changes, including untracked files, with a note naming \
                         {source}; switch, and restore them later from Manage stashes."
                    ),
                ),
                DirtyAction::Bring => (
                    "checkout-choice-bring",
                    "checkout-choice-bring",
                    format!("Bring changes to {target}"),
                    format!(
                        "Git switches and carries non-conflicting changes to {target}. If \
                         {target} has conflicting files, the switch stops and nothing changes."
                    ),
                ),
                DirtyAction::Stash => (
                    "checkout-choice-stash",
                    "checkout-choice-stash",
                    "Stash changes and switch".to_string(),
                    "Stash the changes, switch, and restore them later from Manage stashes."
                        .to_string(),
                ),
            };
            body =
                body.child(
                    div()
                        .id(id)
                        .debug_selector(move || selector.to_string())
                        .flex()
                        .items_start()
                        .gap(px(10.0))
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(10.0))
                        .border_1()
                        .border_color(if selected { t.accent } else { t.line })
                        .bg(if selected { t.tile } else { t.win })
                        .cursor_pointer()
                        .hover(move |s| s.bg(t.hover))
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.select_checkout_choice(action, cx)
                        }))
                        .child(crate::ui::checkbox(&theme, selected))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.0))
                                .min_w(px(0.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(W_SEMIBOLD)
                                        .text_color(t.text)
                                        .child(option_title),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .line_height(px(17.0))
                                        .text_color(t.muted)
                                        .child(description),
                                ),
                        ),
                );
        }

        if untracked && prompt.choice == DirtyAction::Stash {
            body = body.child(
                div()
                    .id("checkout-include-untracked")
                    .debug_selector(|| "checkout-include-untracked".to_string())
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .w_full()
                    .pt(px(2.0))
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _e, _w, cx| this.toggle_checkout_include_untracked(cx)),
                    )
                    .child(crate::ui::checkbox(&theme, prompt.include_untracked))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(t.text2)
                            .child("Include untracked files in the stash"),
                    ),
            );
        }

        let action_label = match &prompt.kind {
            CheckoutKind::Checkout { .. } => "Switch branch",
            CheckoutKind::CreateBranch { .. } => "Create branch",
        };
        let confirm = crate::ui::primary_button(&theme, action_label, None)
            .debug_selector(|| "checkout-confirm".to_string())
            .id("checkout-confirm")
            .on_click(cx.listener(|this, _e, _w, cx| this.submit_checkout_prompt(cx)));

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_checkout_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 520.0)
                    .debug_selector(|| "checkout-card".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .debug_selector(|| "checkout-cancel".to_string())
                                    .id("checkout-cancel")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.cancel_checkout_prompt(cx)
                                    })),
                            )
                            .child(confirm),
                    ),
            )
            .into_any_element()
    }
    /// Dialog for squashing the newest commits into one: the prepared message
    /// is editable in the summary and description fields before confirming.
    fn render_squash_modal(&self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = self.theme;
        let t = theme.repoglance;
        let Some(prompt) = self.squash_prompt.clone() else {
            return div().into_any_element();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.squash_summary_focus, cx);
        }
        let title = format!("Squash {} commits?", prompt.count);
        let mut body = overlay_content()
            .child(overlay_body(
                &theme,
                "Combines the newest commits into one with the message below. Only local \
                 commits can be squashed; a backup ref is kept first and the working tree \
                 must stay clean.",
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(crate::ui::field_label(&theme, "Commit summary"))
                    .child(self.text_field(
                        FieldId::SquashSummary,
                        "Commit summary",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .child(crate::ui::field_label(&theme, "Description"))
                    .child(self.text_field(
                        FieldId::SquashBody,
                        "Optional description",
                        crate::ui::FieldVariant::Form,
                        window,
                        cx,
                    )),
            );
        if let Some(error) = &prompt.error {
            body = body.child(
                overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                    .child(error.clone()),
            );
        }
        body = body.child(crate::ui::keyboard_hint(
            &theme,
            "Enter squashes · Esc cancels",
        ));
        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.cancel_squash_prompt(cx)),
            )
            .child(
                overlay_card(&theme, 460.0)
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(body)
                    .child(
                        overlay_footer(&theme)
                            .child(
                                crate::ui::secondary_button(&theme, "Cancel", None)
                                    .id("squash-cancel")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.cancel_squash_prompt(cx)
                                    })),
                            )
                            .child(
                                crate::ui::primary_button(&theme, "Squash commits", None)
                                    .id("squash-confirm")
                                    .on_click(cx.listener(|this, _e, _w, cx| {
                                        this.submit_squash_prompt(cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Rewrite the tip commit instead of making a new one: both message fields
    /// are pre-filled from the commit so an untouched amend keeps its body.
    pub fn begin_amend(&mut self, subject: &str, body: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        // Remember the tip this amend started from, so a job queued before a
        // newer commit can be refused instead of rewriting the wrong commit.
        let base_tip = self
            .selected_repo()
            .and_then(|repo| repo.recent_commits.first().map(|commit| commit.sha.clone()));
        // The files being amended live in Changes, so go there: the mode is
        // about what the commit will contain, not just its message.
        self.inspector_tab = InspectorTab::Changes;
        let composer = self.composers.active_mut();
        composer.amending = true;
        composer.base_tip = base_tip;
        composer.message.set(subject.to_string());
        composer.body.set(body.to_string());
        // Co-authors, sign-off and empty-commit only apply to new commits; an
        // amend must not silently carry them.
        composer.co_authors.clear();
        composer.co_author_input.clear();
        composer.co_author_error = None;
        composer.sign_off = false;
        composer.allow_empty = false;
        cx.notify();
    }

    pub fn cancel_amend(&mut self, cx: &mut Context<Self>) {
        let composer = self.composers.active_mut();
        composer.amending = false;
        composer.base_tip = None;
        composer.message.clear();
        composer.body.clear();
        cx.notify();
    }

    /// Throw away the working-tree changes of one file.
    ///
    /// The engine snapshots the change into a backup ref first, so even this
    /// destructive action can be recovered inside the repository.
    pub fn discard_file(&mut self, repo_id: &str, path: &str, cx: &mut Context<Self>) {
        self.context_menu = None;
        let Some(repo) = self.repos.iter().find(|repo| repo.id == repo_id).cloned() else {
            return;
        };
        let file_path = path.to_string();
        self.run_repo_op(
            &repo,
            cx,
            RepoOp::Discard,
            RepoOpReport::new(
                format!("Discarded changes in {file_path}"),
                format!("Could not discard {file_path}"),
            ),
            move |backend, id| backend.discard(id, &file_path),
        );
    }

    // ---- partial line staging -------------------------------------------

    /// The expanded file's row and its repository, if the workbench still
    /// shows it.
    fn expanded_changed_file(&self) -> Option<(Repository, ChangedFile)> {
        let repo = self.selected_repo()?.clone();
        let path = self.expanded_file.as_deref()?;
        let file = repo
            .uncommitted_files
            .iter()
            .find(|file| file.path == path)?
            .clone();
        Some((repo, file))
    }

    /// The lines the diff panel is drawing for the expanded file: the loaded
    /// preview when it matches the row, the scan's own patch otherwise.
    pub(crate) fn expanded_preview_lines(
        &self,
        repo_id: &str,
        file: &ChangedFile,
    ) -> Vec<PreviewLine> {
        self.file_preview(repo_id, file)
            .map(|preview| preview.lines.clone())
            .unwrap_or_else(|| file.diff_preview.clone())
    }

    /// The line selection in the expanded file's preview, when it still
    /// applies to this repository, file and side.
    pub fn line_selection_for(
        &self,
        repo_id: &str,
        path: &str,
        staged: bool,
    ) -> Option<&crate::partial::LineSelection> {
        crate::partial::active_selection(&self.line_selection, repo_id, path, staged)
    }

    /// Apply a click on one diff line: select it, extend from the anchor with
    /// shift, or toggle it with the platform modifier.
    pub fn click_diff_line(
        &mut self,
        index: usize,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) {
        let Some((repo, file)) = self.expanded_changed_file() else {
            return;
        };
        let lines = self.expanded_preview_lines(&repo.id, &file);
        crate::partial::selection_entry(
            &mut self.line_selection,
            &repo.id,
            &file.path,
            file.staged,
        )
        .click(&lines, index, modifiers.shift, modifiers.secondary(cx));
        cx.notify();
    }

    /// Select or clear every changed line of the hunk whose header was clicked.
    pub fn click_diff_hunk(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((repo, file)) = self.expanded_changed_file() else {
            return;
        };
        let lines = self.expanded_preview_lines(&repo.id, &file);
        crate::partial::selection_entry(
            &mut self.line_selection,
            &repo.id,
            &file.path,
            file.staged,
        )
        .toggle_hunk(&lines, index);
        cx.notify();
    }

    pub fn clear_line_selection(&mut self, cx: &mut Context<Self>) {
        if self.line_selection.take().is_some() {
            cx.notify();
        }
    }

    /// Stage or unstage the selected lines, following the expanded file's view:
    /// the unstaged preview stages, the staged one unstages.
    pub fn apply_selected_lines(&mut self, cx: &mut Context<Self>) {
        let Some((repo, file)) = self.expanded_changed_file() else {
            return;
        };
        let lines = self.expanded_preview_lines(&repo.id, &file);
        let request = self
            .line_selection_for(&repo.id, &file.path, file.staged)
            .map(|selection| crate::partial::patch_request(&lines, selection))
            .unwrap_or_default();
        if request.is_empty() {
            self.show_toast("Select at least one added or removed line", cx);
            return;
        }
        let action = if file.staged {
            PartialAction::Unstage
        } else {
            PartialAction::Stage
        };
        self.run_partial_lines(&repo, &file.path, request, action, cx);
    }

    /// Ask before throwing away the selected working-tree lines.
    pub fn ask_discard_selected_lines(&mut self, cx: &mut Context<Self>) {
        let Some((repo, file)) = self.expanded_changed_file() else {
            return;
        };
        if file.staged {
            self.show_toast("Unstage the lines first to discard them", cx);
            return;
        }
        let lines = self.expanded_preview_lines(&repo.id, &file);
        let request = self
            .line_selection_for(&repo.id, &file.path, file.staged)
            .map(|selection| crate::partial::patch_request(&lines, selection))
            .unwrap_or_default();
        if request.is_empty() {
            self.show_toast("Select at least one added or removed line", cx);
            return;
        }
        let count = request.len();
        // Reverting part of a deletion would leave a file the patch format
        // cannot describe, so core only accepts the whole deletion. Say so
        // before opening a confirmation that would fail.
        if file.status == FileChangeStatus::Deleted
            && count
                < lines
                    .iter()
                    .filter(|line| crate::partial::is_selectable(line))
                    .count()
        {
            self.show_toast(
                "Only the whole deletion of this file can be discarded. Select every removed line.",
                cx,
            );
            return;
        }
        self.confirm = Some(ConfirmPrompt {
            title: format!(
                "Discard {count} selected line{} in {}?",
                if count == 1 { "" } else { "s" },
                file.path
            ),
            body: "The selected lines are removed from the working tree. Vantage keeps a backup \
                   first, but the edit disappears from the file."
                .to_string(),
            label: "Discard lines",
            action: ConfirmAction::DiscardLines {
                repo_id: repo.id.clone(),
                path: file.path.clone(),
                selection: request,
            },
        });
        cx.notify();
    }

    /// Run one line-level operation through the shared repository-op path, so
    /// it is serialized, reports progress and rescans the tree when it ends.
    fn run_partial_lines(
        &mut self,
        repo: &Repository,
        path: &str,
        request: Vec<SelectedLine>,
        action: PartialAction,
        cx: &mut Context<Self>,
    ) {
        let count = request.len();
        let path = path.to_string();
        let task_path = path.clone();
        let (verb, done) = match action {
            PartialAction::Stage => ("stage", "Staged"),
            PartialAction::Unstage => ("unstage", "Unstaged"),
            PartialAction::Discard => ("discard", "Discarded"),
        };
        self.run_repo_op(
            repo,
            cx,
            RepoOp::Lines,
            RepoOpReport::new(
                format!(
                    "{done} {count} line{} in {path}",
                    if count == 1 { "" } else { "s" }
                ),
                format!("Could not {verb} the selected lines in {path}"),
            )
            .on_success(|app, (), _cx| app.line_selection = None),
            move |backend, repo_id| backend.partial_lines(repo_id, &task_path, &request, action),
        );
    }

    /// The commit a detail pane may offer to undo: still the branch tip of
    /// this repository, and made from this session.
    pub fn undo_candidate(&self, repo: &Repository) -> Option<UndoOffer> {
        undo_offer(self.last_commit.as_ref(), repo)
    }

    /// Soft-reset the last commit so its changes are staged again.
    ///
    /// The engine refuses when the commit is already on the remote, and writes a
    /// backup ref first, so an undo can never silently lose work.
    pub fn undo_last_commit(&mut self, repo: &Repository, cx: &mut Context<Self>) {
        let Some(tip) = repo.recent_commits.first() else {
            return;
        };
        if self.undo_candidate(repo).is_none() {
            return;
        }
        let short = tip.sha.clone();
        self.run_repo_op(
            repo,
            cx,
            RepoOp::Undo,
            RepoOpReport::new(
                format!("Undid {short} — its changes are back in Changes"),
                "Could not undo the commit".to_string(),
            )
            .on_success(|app, (), _cx| app.last_commit = None),
            move |backend, repo_id| backend.undo_commit(repo_id),
        );
    }

    /// Run one git operation off the UI thread, report which action is in
    /// flight for this repository, and re-scan when it ends.
    fn run_repo_op<T: Send + 'static>(
        &mut self,
        repo: &Repository,
        cx: &mut Context<Self>,
        op_kind: RepoOp,
        report: RepoOpReport<T>,
        op: impl FnOnce(&Backend, &str) -> anyhow::Result<T> + Send + 'static,
    ) {
        let Some(backend) = self.backend.clone() else {
            return;
        };
        // One operation per repository at a time: `git` already serialises on
        // the repo lock, so queueing a second one only delays the UI. Check
        // before recording the new kind: a rejected operation must leave the
        // running one alone, because its kind is what the spinner names.
        if self.busy_repos.contains_key(&repo.id) {
            return;
        }
        self.busy_repos.insert(repo.id.clone(), op_kind);
        cx.notify();

        let id = repo.id.clone();
        let RepoOpReport {
            ok_message,
            fail_message,
            on_success,
            on_error,
            stash_retry,
            auto_push,
        } = report;
        cx.spawn(async move |this, cx| {
            let task_id = id.clone();
            let result = cx
                .background_executor()
                .spawn(async move { op(&backend, &task_id) })
                .await;
            this.update(cx, |app, cx| {
                app.busy_repos.remove(&id);
                match result {
                    Ok(value) => {
                        if matches!(op_kind, RepoOp::Fetch | RepoOp::Pull | RepoOp::Push) {
                            let now = Instant::now();
                            app.last_fetch_by_repo.insert(id.clone(), now);
                            if op_kind == RepoOp::Fetch {
                                app.last_fetch_at = Some(now);
                            }
                            app.fetch_errors.remove(&id);
                        }
                        if matches!(
                            op_kind,
                            RepoOp::Amend
                                | RepoOp::Abort
                                | RepoOp::Branch
                                | RepoOp::Checkout
                                | RepoOp::Commit
                                | RepoOp::Continue
                                | RepoOp::ForcePush
                                | RepoOp::Discard
                                | RepoOp::Merge
                                | RepoOp::Operation
                                | RepoOp::Pull
                                | RepoOp::Resolve
                                | RepoOp::Rebase
                                | RepoOp::Recover
                                | RepoOp::Revert
                                | RepoOp::Rewrite
                                | RepoOp::SquashMerge
                                | RepoOp::Stash
                                | RepoOp::Undo
                                | RepoOp::Tag
                                | RepoOp::Worktree
                                | RepoOp::Submodules
                                | RepoOp::Lfs
                        ) {
                            app.invalidate_details(&id);
                        }
                        let ok_message = match ok_message {
                            RepoOpMessage::Fixed(message) => message,
                            RepoOpMessage::FromResult(message) => message(&value),
                        };
                        if let Some(on_success) = on_success {
                            on_success(app, value, cx);
                        }
                        if auto_push {
                            if let Some(repo) = app.repos.iter().find(|repo| repo.id == id).cloned()
                            {
                                if repo.has_upstream {
                                    app.push_repo(&repo, cx);
                                }
                            }
                        }
                        app.show_toast(ok_message, cx);
                    }
                    Err(error) => {
                        if let Some(on_error) = on_error {
                            on_error(app, &error);
                        }
                        let dirty = find_app_error(&error).is_some_and(|e| e.is_dirty());
                        let prompted = if dirty {
                            match stash_retry {
                                Some(operation) if app.confirm.is_none() => {
                                    app.open_stash_prompt(&id, operation, cx);
                                    true
                                }
                                _ => false,
                            }
                        } else {
                            false
                        };
                        if !prompted {
                            if op_kind == RepoOp::Fetch {
                                app.fetch_errors
                                    .insert(id.clone(), friendly_git_error(&error.to_string()));
                                cx.notify();
                            } else {
                                app.show_error_toast(
                                    format_failure_message(&fail_message, &error),
                                    cx,
                                );
                            }
                        }
                    }
                }
                app.start_scan(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Which git operation, if any, is still running for this repository.
    pub fn repo_op(&self, repo_id: &str) -> Option<RepoOp> {
        self.busy_repos.get(repo_id).copied()
    }

    /// Relative age of this repository's last successful fetch, pull or push,
    /// if it reached its remote in this session.
    pub fn repo_fetch_age(&self, repo_id: &str) -> Option<String> {
        self.last_fetch_by_repo
            .get(repo_id)
            .map(|at| relative_fetch_age(at.elapsed()))
    }

    pub fn reset_filters(&mut self, cx: &mut Context<Self>) {
        self.active_group = "All".to_string();
        self.active_section = NavSection::Overview;
        self.repo_search.clear();
        self.repo_scroll_to_selection = false;
        cx.notify();
    }

    // ---- add repository --------------------------------------------------

    pub fn submit_add_modal(&mut self, cx: &mut Context<Self>) {
        if self.modal_is_adding {
            return;
        }

        let raw_path = self.modal_path.value.trim();
        if raw_path.is_empty() {
            self.modal_error = Some("Choose the repository folder to add.".to_string());
            cx.notify();
            return;
        }

        let resolved_group = match self.resolve_modal_group() {
            Ok(group) => group,
            Err(message) => {
                self.modal_error = Some(message);
                cx.notify();
                return;
            }
        };

        let Some(backend) = self.backend.clone() else {
            self.modal_error = Some("The Git engine is unavailable.".to_string());
            cx.notify();
            return;
        };

        let path = expand_home(raw_path).to_string_lossy().to_string();
        self.modal_is_adding = true;
        self.modal_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.add_repo(&path) })
                .await;

            this.update(cx, |app, cx| {
                app.modal_is_adding = false;
                match result {
                    Ok(mut repository) => {
                        let resolved_group = app.ensure_group(&resolved_group);
                        repository.workspace = resolved_group.clone();
                        app.repos.retain(|repo| repo.id != repository.id);
                        app.repos.insert(0, repository.clone());
                        app.composers.switch_to(&repository.id);
                        app.selected_repo_id = Some(repository.id.clone());
                        app.settings.right_panel_open = true;
                        app.ensure_details_for(&repository, cx);

                        app.modal_path.clear();
                        app.modal_custom_group.clear();
                        app.modal_error = None;
                        app.is_add_modal_open = false;
                        app.modal_group_menu_open = false;
                        app.restore_focus = true;

                        let state_saved = app.persist(cx);
                        let settings_saved = app.save_settings(cx);
                        if state_saved && settings_saved {
                            app.show_toast(
                                format!("Added {} to {}", repository.name, resolved_group),
                                cx,
                            );
                        }
                        app.maybe_prompt_lfs(&repository, cx);
                        app.start_scan(cx);
                    }
                    Err(error) => {
                        app.modal_error = Some(error.to_string());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The group named by the modal, creating it only once the add succeeds.
    fn resolve_modal_group(&self) -> Result<String, String> {
        if self.modal_group_choice == "__new__" {
            let custom = self.modal_custom_group.value.trim();
            if custom.is_empty() {
                return Err("Enter a name for the new group.".to_string());
            }
            Ok(custom.to_string())
        } else {
            Ok(self.modal_group_choice.clone())
        }
    }

    /// Match a group name case-insensitively, adding it to the sidebar list the
    /// first time it is used. Returns the name as it is stored.
    fn ensure_group(&mut self, name: &str) -> String {
        if let Some(existing) = self
            .groups
            .iter()
            .find(|group| group.to_lowercase() == name.to_lowercase())
            .cloned()
        {
            existing
        } else {
            self.groups.push(name.to_string());
            name.to_string()
        }
    }

    /// Open the Add Repository dialog and immediately ask for a folder to scan.
    /// Used by the File menu entry; the dialog's own button calls
    /// [`VantageApp::pick_scan_folder`] directly.
    pub fn open_scan_folder(&mut self, cx: &mut Context<Self>) {
        if !self.is_add_modal_open {
            self.open_add_modal(cx);
        }
        self.pick_scan_folder(cx);
    }

    /// Native folder picker for the folder scan (the modal's "Scan Folder…"
    /// button). The scan itself runs off the UI thread; the result lands in
    /// `modal_scan` as a checkbox preview.
    pub fn pick_scan_folder(&mut self, cx: &mut Context<Self>) {
        if self.modal_is_adding || self.modal_is_scanning {
            return;
        }
        if self.backend.is_none() {
            self.modal_error = Some("The Git engine is unavailable.".to_string());
            cx.notify();
            return;
        }

        self.modal_scan = None;
        self.modal_error = None;
        self.modal_group_menu_open = false;
        self.modal_is_scanning = true;
        self.modal_scan_seq = self.modal_scan_seq.wrapping_add(1);
        let seq = self.modal_scan_seq;
        cx.notify();

        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Scan a folder for Git repositories".into()),
        });

        cx.spawn(async move |this, cx| {
            let picked = match receiver.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(error)) => {
                    this.update(cx, |app, cx| {
                        if app.modal_scan_seq == seq {
                            app.modal_is_scanning = false;
                            app.modal_error =
                                Some(format!("Could not open the folder picker: {error}"));
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    this.update(cx, |app, cx| {
                        if app.modal_scan_seq == seq {
                            app.modal_is_scanning = false;
                            app.modal_error =
                                Some(format!("Folder picker closed unexpectedly: {error}"));
                            cx.notify();
                        }
                    })
                    .ok();
                    return;
                }
            };

            let Some(path) = picked else {
                this.update(cx, |app, cx| {
                    if app.modal_scan_seq == seq {
                        app.modal_is_scanning = false;
                        cx.notify();
                    }
                })
                .ok();
                return;
            };

            let folder = path.to_string_lossy().to_string();
            let backend = this.update(cx, |app, _| app.backend.clone()).ok().flatten();
            let Some(backend) = backend else {
                this.update(cx, |app, cx| {
                    if app.modal_scan_seq == seq {
                        app.modal_is_scanning = false;
                        app.modal_error = Some("The Git engine is unavailable.".to_string());
                        cx.notify();
                    }
                })
                .ok();
                return;
            };

            let folder_for_field = folder.clone();
            this.update(cx, |app, cx| {
                if app.modal_scan_seq == seq {
                    app.modal_path.set(folder_for_field);
                    cx.notify();
                }
            })
            .ok();

            let scan = cx
                .background_executor()
                .spawn(async move {
                    if !path.is_dir() {
                        return Err(format!("'{}' is no longer a folder.", path.display()));
                    }
                    Ok(backend.scan_repositories(&path))
                })
                .await;

            this.update(cx, |app, cx| {
                if app.modal_scan_seq != seq || !app.is_add_modal_open {
                    return;
                }
                app.modal_is_scanning = false;
                match scan {
                    Ok(scan) => {
                        app.modal_scan = Some(ScanPreview::new(
                            std::path::Path::new(&folder),
                            scan.scanned,
                            scan.repositories,
                        ));
                        app.modal_error = None;
                    }
                    Err(error) => {
                        app.modal_error = Some(error);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Add every ticked repository from the scan preview in one batch.
    pub fn submit_scan_add(&mut self, cx: &mut Context<Self>) {
        if self.modal_is_adding || self.modal_is_scanning {
            return;
        }
        let Some(scan) = self.modal_scan.clone() else {
            return;
        };
        let paths = scan.selected_paths();
        if paths.is_empty() {
            self.modal_error = Some("Select at least one repository to add.".to_string());
            cx.notify();
            return;
        }

        let resolved_group = match self.resolve_modal_group() {
            Ok(group) => group,
            Err(message) => {
                self.modal_error = Some(message);
                cx.notify();
                return;
            }
        };
        let Some(backend) = self.backend.clone() else {
            self.modal_error = Some("The Git engine is unavailable.".to_string());
            cx.notify();
            return;
        };

        self.modal_is_adding = true;
        self.modal_error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { backend.add_repos(&paths) })
                .await;

            this.update(cx, |app, cx| {
                app.modal_is_adding = false;
                match result {
                    Ok(outcome) => app.finish_scan_add(
                        outcome.repositories,
                        outcome.failures,
                        &resolved_group,
                        cx,
                    ),
                    Err(error) => {
                        app.modal_error = Some(error.to_string());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Apply a finished batch add: successes join the workspace like a single
    /// add, failures keep the dialog open with only their rows left to retry.
    fn finish_scan_add(
        &mut self,
        repositories: Vec<Repository>,
        failures: Vec<(String, String)>,
        group: &str,
        cx: &mut Context<Self>,
    ) {
        let added = repositories.len();
        let mut resolved_group = group.to_string();

        if added > 0 {
            resolved_group = self.ensure_group(group);
            let first = repositories.first().map(|repository| repository.id.clone());
            let lfs_candidate = repositories
                .iter()
                .find(|repository| repository.uses_lfs)
                .cloned();
            for mut repository in repositories.into_iter().rev() {
                repository.workspace = resolved_group.clone();
                self.repos.retain(|repo| repo.id != repository.id);
                self.repos.insert(0, repository);
            }
            self.selected_repo_id = first;
            self.settings.right_panel_open = true;
            self.persist(cx);
            self.save_settings(cx);
            if let Some(repository) = lfs_candidate {
                self.maybe_prompt_lfs(&repository, cx);
            }
            self.start_scan(cx);
        }

        if failures.is_empty() {
            self.reset_modal_scan();
            self.modal_path.clear();
            self.modal_custom_group.clear();
            self.modal_error = None;
            self.is_add_modal_open = false;
            self.modal_group_menu_open = false;
            let message = if added == 1 {
                format!("Added 1 repository to {resolved_group}")
            } else {
                format!("Added {added} repositories to {resolved_group}")
            };
            self.show_toast(message, cx);
            cx.notify();
            return;
        }

        // Keep only the rows git could not add, all ticked, so a retry does
        // not resubmit repositories that already made it into the workspace.
        let failed_paths: HashSet<String> = failures.iter().map(|(path, _)| path.clone()).collect();
        if let Some(scan) = self.modal_scan.as_mut() {
            scan.retain_paths(&failed_paths);
            scan.set_all(true);
        }
        self.modal_error = Some(scan_failure_message(added, &failures));
        cx.notify();
    }

    /// Add every Git repository found under `paths` (folders dropped on the
    /// window, or paths given on the command line).
    ///
    /// Each folder is scanned one level deep, exactly like the folder picker,
    /// so dropping a workspace folder adds the repositories inside it. Paths
    /// that are not folders, hold no repository, or are already known are
    /// reported together with git's own failures instead of sinking the batch.
    pub fn add_repos_from_paths(
        &mut self,
        paths: Vec<PathBuf>,
        group: Option<String>,
        open_first: bool,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            self.show_error_toast("The Git engine is unavailable.", cx);
            return;
        };
        let group = group.map(|name| self.ensure_group(&name));

        cx.spawn(async move |this, cx| {
            let (outcome, mut skipped) = cx
                .background_executor()
                .spawn(async move {
                    let mut candidates: Vec<PathBuf> = Vec::new();
                    let mut seen = HashSet::new();
                    let mut skipped: Vec<String> = Vec::new();
                    for path in &paths {
                        if !path.is_dir() {
                            skipped.push(format!("{}: not a folder", path.display()));
                            continue;
                        }
                        let scan = backend.scan_repositories(path);
                        if scan.scanned == 0 {
                            skipped.push(format!("{}: no Git repositories", path.display()));
                            continue;
                        }
                        let mut fresh = 0;
                        for repo in scan.repositories {
                            if seen.insert(repo.clone()) {
                                candidates.push(repo);
                                fresh += 1;
                            }
                        }
                        if fresh == 0 {
                            skipped.push(format!("{}: already added", path.display()));
                        }
                    }
                    if candidates.is_empty() {
                        return (None, skipped);
                    }
                    let requested: Vec<String> = candidates
                        .iter()
                        .map(|path| path.to_string_lossy().to_string())
                        .collect();
                    (Some(backend.add_repos(&requested)), skipped)
                })
                .await;

            this.update(cx, |app, cx| {
                let outcome = match outcome {
                    Some(Ok(outcome)) => outcome,
                    Some(Err(error)) => {
                        app.show_error_toast(
                            format!("Could not add the repositories: {error}"),
                            cx,
                        );
                        return;
                    }
                    None => {
                        app.show_error_toast(
                            format!("Nothing was added. {}", skipped.join(" · ")),
                            cx,
                        );
                        return;
                    }
                };

                let added = outcome.repositories.len();
                let group = group.unwrap_or_else(|| UNGROUPED_GROUP.to_string());
                let resolved_group = app.ensure_group(&group);
                let first = outcome
                    .repositories
                    .first()
                    .map(|repository| repository.id.clone());
                for mut repository in outcome.repositories.into_iter().rev() {
                    repository.workspace = resolved_group.clone();
                    app.repos.retain(|repo| repo.id != repository.id);
                    app.repos.insert(0, repository);
                }
                for (path, message) in outcome.failures {
                    skipped.push(format!("{path}: {message}"));
                }

                if added > 0 {
                    app.persist(cx);
                    if open_first {
                        if let Some(id) = first {
                            app.open_workspace(id, cx);
                        }
                    }
                    let message = if added == 1 {
                        format!("Added 1 repository to {resolved_group}")
                    } else {
                        format!("Added {added} repositories to {resolved_group}")
                    };
                    if skipped.is_empty() {
                        app.show_toast(message, cx);
                    } else {
                        app.show_error_toast(
                            format!(
                                "{message}. Skipped {}: {}",
                                skipped.len(),
                                skipped.join(" · ")
                            ),
                            cx,
                        );
                    }
                } else {
                    app.show_error_toast(format!("Nothing was added. {}", skipped.join(" · ")), cx);
                }
                app.start_scan(cx);
            })
            .ok();
        })
        .detach();
    }

    /// Handle paths passed on the command line: open the first repository,
    /// adding it to the workspace first when it is new.
    pub fn open_launch_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut paths = paths;
        if paths.is_empty() {
            return;
        }
        let first = expand_home(&paths[0].to_string_lossy());
        if let Some(backend) = &self.backend {
            if let Some(id) = backend.known_repo_id(&first) {
                paths.remove(0);
                self.open_workspace(id, cx);
            }
        }
        if !paths.is_empty() {
            let open_first = self.selected_repo_id.is_none();
            self.add_repos_from_paths(paths, None, open_first, cx);
        }
    }

    /// Native folder picker for the repository path (the modal's "Browse" button).
    pub fn browse_for_repo(&mut self, cx: &mut Context<Self>) {
        if self.modal_is_adding {
            return;
        }
        self.modal_group_menu_open = false;
        cx.notify();
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a Git repository".into()),
        });

        cx.spawn(async move |this, cx| {
            let picked = match receiver.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(error)) => {
                    this.update(cx, |this, cx| {
                        this.modal_error =
                            Some(format!("Could not open the folder picker: {error}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(error) => {
                    this.update(cx, |this, cx| {
                        this.modal_error =
                            Some(format!("Folder picker closed unexpectedly: {error}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };

            let Some(path) = picked else {
                return;
            };
            this.update(cx, |this, cx| {
                this.modal_path.set(path.to_string_lossy());
                this.modal_error = None;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Folder name of the selected path when it resolves to a work tree. Used
    /// for the small "ready to add" line under the path field.
    pub fn modal_detected_repo_name(&self) -> Option<String> {
        let raw = self.modal_path.value.trim();
        if raw.is_empty() {
            return None;
        }
        let path = expand_home(raw);
        if !path.is_dir() {
            return None;
        }
        path.ancestors()
            .find(|ancestor| ancestor.join(".git").exists())?
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    }

    /// Modal shown for an available update, live install progress, a ready
    /// restart or a failed install. When the release carries a verified
    /// manifest it offers in-place installation; otherwise it falls back to
    /// the release page.
    fn render_update_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = self.theme;
        let t = theme.repoglance;
        let state = self.update_state.clone();
        let Some(release) = state.release().cloned() else {
            return div();
        };
        if !self.modal_focus.contains_focused(window, cx) {
            window.focus(&self.modal_focus, cx);
        }
        let current = crate::settings::current_version();
        let notes = if release.notes.is_empty() {
            "No release notes were provided.".to_string()
        } else {
            release.notes.clone()
        };
        let title = match &state {
            UpdateState::ReadyToRestart { .. } => {
                format!("Update installed — v{}", release.version)
            }
            UpdateState::InstallFailed { .. } => {
                format!("Update failed — v{}", release.version)
            }
            UpdateState::Downloading(_)
            | UpdateState::Verifying(_)
            | UpdateState::Installing(_) => {
                format!("Updating Vantage — v{}", release.version)
            }
            _ => match &release.name {
                Some(name) => format!("Update available — {name}"),
                None => format!("Update available — v{}", release.version),
            },
        };

        let progress = |message: String| {
            div()
                .debug_selector(|| "update-progress".to_string())
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(crate::ui::spinner(
                    "update-install",
                    "refresh-cw",
                    crate::ui::IconSize::Sm,
                    t.accent,
                ))
                .child(overlay_body(&theme, message))
        };

        let mut content = overlay_content();
        let mut footer = overlay_footer(&theme);
        match &state {
            UpdateState::Available(release) => {
                let has_manifest = release.update.is_some();
                let body = if has_manifest {
                    format!(
                        "Vantage v{} is available. You're currently on v{current}. \
                         Update now to download and install it in place; you can restart \
                         when it's ready.",
                        release.version
                    )
                } else {
                    format!(
                        "Vantage v{} is available. You're currently on v{current}.",
                        release.version
                    )
                };
                content = content
                    .child(overlay_body(&theme, body))
                    .child(
                        div()
                            .id("update-notes")
                            .max_h(px(240.0))
                            .overflow_y_scroll()
                            .p(px(12.0))
                            .rounded(px(OVERLAY_BOX_RADIUS))
                            .bg(t.field)
                            .border_1()
                            .border_color(t.line)
                            .font_family(REPOGLANCE_FONT_SANS)
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(t.text2)
                            .whitespace_normal()
                            .child(notes.clone()),
                    )
                    .child(
                        div()
                            .font_family(REPOGLANCE_FONT_MONO)
                            .text_size(px(11.5))
                            .line_height(px(16.0))
                            .text_color(t.muted)
                            .truncate()
                            .child(release.html_url.clone()),
                    );
                footer = footer.child(
                    crate::ui::secondary_button(&theme, "Later", None)
                        .debug_selector(|| "update-later".to_string())
                        .id("update-later")
                        .on_click(cx.listener(|this, _e, _w, cx| this.close_update_dialog(cx))),
                );
                if has_manifest {
                    footer = footer
                        .child(
                            crate::ui::secondary_button(&theme, "Open release page", None)
                                .debug_selector(|| "update-download".to_string())
                                .id("update-download")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.open_update_download(cx)),
                                ),
                        )
                        .child(
                            crate::ui::primary_button(&theme, "Update Now", Some("download"))
                                .debug_selector(|| "update-install".to_string())
                                .id("update-install")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.start_update_install(cx)),
                                ),
                        );
                } else {
                    footer = footer.child(
                        crate::ui::primary_button(
                            &theme,
                            "Open download page",
                            Some("external-link"),
                        )
                        .debug_selector(|| "update-download".to_string())
                        .id("update-download")
                        .on_click(cx.listener(|this, _e, _w, cx| this.open_update_download(cx))),
                    );
                }
            }
            UpdateState::Downloading(release) => {
                content = content.child(progress(format!(
                    "Downloading Vantage v{}…",
                    release.version
                )));
            }
            UpdateState::Verifying(release) => {
                content = content.child(progress(format!(
                    "Verifying the download and preparing Vantage v{}…",
                    release.version
                )));
            }
            UpdateState::Installing(release) => {
                content = content.child(progress(format!(
                    "Installing Vantage v{}…",
                    release.version
                )));
            }
            UpdateState::ReadyToRestart { release, .. } => {
                content = content.child(overlay_body(
                    &theme,
                    format!(
                        "Vantage v{} is installed. Restart to finish updating — the app \
                         will quit and reopen automatically.",
                        release.version
                    ),
                ));
                footer = footer
                    .child(
                        crate::ui::secondary_button(&theme, "Later", None)
                            .debug_selector(|| "update-later".to_string())
                            .id("update-later")
                            .on_click(cx.listener(|this, _e, _w, cx| this.close_update_dialog(cx))),
                    )
                    .child(
                        crate::ui::primary_button(&theme, "Restart to Update", Some("rotate-ccw"))
                            .debug_selector(|| "update-restart".to_string())
                            .id("update-restart")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.restart_to_apply_update(cx)),
                            ),
                    );
            }
            UpdateState::InstallFailed { release, error } => {
                content = content
                    .child(overlay_body(
                        &theme,
                        format!("Could not install Vantage v{}.", release.version),
                    ))
                    .child(
                        overlay_notice(t.diverged.bg, alpha(t.diverged.fg, 0.35), t.diverged.fg)
                            .debug_selector(|| "update-error".to_string())
                            .child(error.clone()),
                    );
                footer = footer
                    .child(
                        crate::ui::secondary_button(&theme, "Later", None)
                            .debug_selector(|| "update-later".to_string())
                            .id("update-later")
                            .on_click(cx.listener(|this, _e, _w, cx| this.close_update_dialog(cx))),
                    )
                    .child(
                        crate::ui::secondary_button(&theme, "Open release page", None)
                            .debug_selector(|| "update-download".to_string())
                            .id("update-download")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.open_update_download(cx)),
                            ),
                    )
                    .child(
                        crate::ui::primary_button(&theme, "Retry", Some("refresh-cw"))
                            .debug_selector(|| "update-retry".to_string())
                            .id("update-retry")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.start_update_install(cx)),
                            ),
                    );
            }
            _ => {}
        }

        if matches!(
            state,
            UpdateState::Downloading(_) | UpdateState::Verifying(_) | UpdateState::Installing(_)
        ) {
            footer = footer.child(
                crate::ui::secondary_button(&theme, "Hide", None)
                    .debug_selector(|| "update-later".to_string())
                    .id("update-later")
                    .on_click(cx.listener(|this, _e, _w, cx| this.close_update_dialog(cx))),
            );
        }

        overlay_backdrop(&theme)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _e, _w, cx| this.close_update_dialog(cx)),
            )
            .child(
                overlay_card(&theme, 520.0)
                    .debug_selector(|| "update-modal".to_string())
                    .track_focus(&self.modal_focus)
                    .key_context(MODAL_KEY_CONTEXT)
                    .on_key_down(cx.listener(Self::handle_modal_key))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
                    )
                    .child(overlay_header(&theme, title))
                    .child(content)
                    .child(footer),
            )
    }

    pub fn render_toast(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let toast = self.toast.as_ref()?;
        let theme = self.theme;
        let t = theme.repoglance;
        let is_error = toast.kind == ToastKind::Error;
        let detailed = toast.is_detailed();
        let sticky = toast.auto_hide_after().is_none();
        let preview = toast.preview();
        let max_width = toast_max_width(f32::from(window.bounds().size.width));
        let shadow = BoxShadow {
            color: t.shadow.into(),
            offset: point(px(0.0), px(8.0)),
            blur_radius: px(28.0),
            spread_radius: px(0.0),
            inset: false,
        };

        let mut card = div()
            .absolute()
            .bottom(px(TOAST_EDGE_MARGIN))
            .right(px(TOAST_EDGE_MARGIN))
            .max_w(px(max_width))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .px(px(16.0))
            .py(px(10.0))
            .rounded(px(OVERLAY_PANEL_RADIUS))
            .bg(t.toast_bg)
            .text_color(t.toast_fg)
            .font_family(REPOGLANCE_FONT_SANS)
            .text_size(px(13.0))
            .shadow(vec![shadow])
            // Wrap long lines instead of letting them run off the window.
            .whitespace_normal()
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(10.0))
                    .child(crate::ui::icon(
                        if is_error {
                            "alert-circle"
                        } else {
                            "circle-check-big"
                        },
                        crate::ui::IconSize::Xs,
                        t.toast_fg,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_size(px(13.0))
                            .line_height(px(18.0))
                            .font_weight(W_MEDIUM)
                            .text_color(t.toast_fg)
                            .child(preview),
                    ),
            );

        // Success toasts stay visually quiet; errors and toasts that will not
        // clear themselves get the actions needed to read or reuse the text.
        if is_error || sticky {
            card = card.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(
                        toast_action(&theme, if self.toast_copied { "Copied" } else { "Copy" })
                            .id("toast-copy")
                            .on_click(cx.listener(|this, _e, _w, cx| this.copy_toast(cx))),
                    )
                    .when(detailed, |row| {
                        row.child(
                            toast_action(&theme, "Details")
                                .id("toast-details")
                                .on_click(
                                    cx.listener(|this, _e, _w, cx| this.open_toast_details(cx)),
                                ),
                        )
                    })
                    .child(
                        toast_action(&theme, "Dismiss")
                            .id("toast-dismiss")
                            .on_click(cx.listener(|this, _e, _w, cx| this.dismiss_toast(cx))),
                    ),
            );
        }

        Some(
            card.with_animation(
                "toast-anim",
                Animation::new(Duration::from_millis(OVERLAY_ANIM_MS))
                    .with_easing(ease_out_quint()),
                |card, delta| card.opacity(anim_delta(delta)),
            )
            .into_any_element(),
        )
    }

    /// The full text of a long toast, in a scrollable dialog. The toast itself
    /// only shows a bounded preview so a 4 KB Git error cannot cover the app.
    pub fn render_toast_details(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.toast_details_open {
            return None;
        }
        let toast = self.toast.as_ref()?;
        let theme = self.theme;
        let t = theme.repoglance;
        let title = if toast.kind == ToastKind::Error {
            "Error details"
        } else {
            "Message details"
        };
        let text = toast.copy_text().to_string();

        let card = overlay_card(&theme, 560.0)
            .max_w(gpui::relative(0.92))
            .max_h(gpui::relative(0.86))
            // A press inside the dialog is not a press on the backdrop.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _e, _w, cx| cx.stop_propagation()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(OVERLAY_CARD_PADDING))
                    .py(px(12.0))
                    .bg(t.tool)
                    .border_b_1()
                    .border_color(t.line)
                    .child(overlay_status_disc(
                        &theme,
                        toast.kind == ToastKind::Error,
                        28.0,
                        crate::ui::IconSize::Sm,
                    ))
                    .child(overlay_title(&theme, title)),
            )
            .child(
                overlay_content().child(
                    div()
                        .id("toast-details-text")
                        .flex_1()
                        .min_h(px(0.0))
                        .max_h(px(360.0))
                        .overflow_y_scroll()
                        .p(px(14.0))
                        .rounded(px(9.0))
                        .bg(t.field)
                        .border_1()
                        .border_color(t.line)
                        .mono_xs()
                        .whitespace_normal()
                        .text_color(t.text2)
                        .child(text),
                ),
            )
            .child(
                overlay_footer(&theme)
                    .child(
                        crate::ui::secondary_button(
                            &theme,
                            if self.toast_copied { "Copied" } else { "Copy" },
                            Some("copy"),
                        )
                        .id("toast-details-copy")
                        .on_click(cx.listener(|this, _e, _w, cx| this.copy_toast(cx))),
                    )
                    .child(
                        crate::ui::primary_button(&theme, "Close", None)
                            .id("toast-details-close")
                            .on_click(cx.listener(|this, _e, _w, cx| this.close_toast_details(cx))),
                    ),
            );

        Some(
            overlay_backdrop(&theme)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _e, _w, cx| this.close_toast_details(cx)),
                )
                .child(card)
                .into_any_element(),
        )
    }

    /// A persistent startup notice for a state file that had to be recovered.
    /// Unlike a toast it stays until dismissed, so the backup location cannot
    /// disappear before the user reads it.
    pub fn render_state_recovery(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if self.state_warning_dismissed {
            return None;
        }
        let warning = self.state_warning.clone()?;
        let theme = self.theme;
        let t = theme.repoglance;
        Some(
            div()
                .debug_selector(|| "state-recovery-banner".to_string())
                .flex()
                .items_start()
                .gap(px(12.0))
                .m(px(10.0))
                .px(px(14.0))
                .py(px(11.0))
                .flex_shrink_0()
                .rounded(px(10.0))
                .border_1()
                .border_color(alpha(t.diverged.fg, 0.35))
                .bg(t.diverged.bg)
                .text_color(t.diverged.fg)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded_full()
                        .border_1()
                        .border_color(alpha(t.diverged.fg, 0.35))
                        .bg(t.win)
                        .child(crate::ui::icon(
                            "alert-triangle",
                            crate::ui::IconSize::Sm,
                            t.diverged.fg,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(W_SEMIBOLD)
                                .text_color(t.diverged.fg)
                                .child("Saved state needed recovery"),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(17.0))
                                .text_color(t.text2)
                                .child(warning),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            crate::ui::secondary_button(
                                &theme,
                                "Open data folder",
                                Some("folder-git-2"),
                            )
                            .id("state-recovery-open-folder")
                            .on_click(
                                cx.listener(|this, _e, _w, cx| this.open_state_data_folder(cx)),
                            ),
                        )
                        .child(
                            crate::ui::secondary_button(&theme, "Review backups", None)
                                .id("state-recovery-review")
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.state_warning_dismissed = true;
                                    this.open_data_settings(cx);
                                })),
                        )
                        .child(
                            crate::ui::icon_button(
                                &theme,
                                "x",
                                "state-recovery-dismiss",
                                "Dismiss state warning",
                            )
                            .on_click(cx.listener(
                                |this, _e, _w, cx| {
                                    this.state_warning_dismissed = true;
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .into_any_element(),
        )
    }

    // ---- text fields -----------------------------------------------------

    /// Whether any dialog currently owns the screen.
    pub fn has_modal_open(&self) -> bool {
        self.update_dialog_open
            || self.is_settings_open
            || self.is_add_modal_open
            || self.is_clone_modal_open
            || self.is_new_repo_modal_open
            || self.stash_modal.is_some()
            || self.conflict_dialog.is_some()
            || self.recovery_modal.is_some()
            || self.confirm.is_some()
            || self.lfs_prompt.is_some()
            || self.squash_prompt.is_some()
            || self.branch_prompt.is_some()
            || self.tag_prompt.is_some()
            || self.worktree_prompt.is_some()
            || self.alias_prompt.is_some()
            || self.author_prompt.is_some()
            || self.checkout_prompt.is_some()
            || self.cherry_prompt.is_some()
    }

    /// The repository tiles are on screen and can take list navigation.
    fn repo_list_visible(&self) -> bool {
        !self.workbench_open() && !self.is_refreshing && !self.repos.is_empty()
    }

    /// The commit bar (and therefore its fields) is rendered for this state.
    fn commit_bar_visible(&self) -> bool {
        if self.inspector_tab != InspectorTab::Changes {
            return false;
        }
        if self.workbench_open() {
            return !self.workbench_prs_tab;
        }
        self.settings.right_panel_open
            && self
                .selected_repo()
                .is_some_and(|repo| !repo.uncommitted_files.is_empty())
    }

    fn focus_target_for(&self, handle: &FocusHandle) -> Option<FocusTarget> {
        if handle == &self.repo_list_focus {
            return Some(FocusTarget::RepoList);
        }
        if handle == &self.modal_focus {
            return Some(FocusTarget::Modal);
        }
        for filter in SummaryFilter::ALL {
            if handle == &self.summary_filter_focus(filter) {
                return Some(FocusTarget::SummaryPill(filter));
            }
        }
        for id in [
            FieldId::NewGroup,
            FieldId::ModalPath,
            FieldId::ModalCustomGroup,
            FieldId::SettingsBranch,
            FieldId::SettingsEditor,
            FieldId::SettingsAlternateEditor,
            FieldId::SettingsIdentityName,
            FieldId::SettingsIdentityEmail,
            FieldId::SettingsRemoteUrl,
            FieldId::SettingsShell,
            FieldId::CommitMessage,
            FieldId::CommitBody,
            FieldId::SquashSummary,
            FieldId::SquashBody,
            FieldId::BranchName,
            FieldId::RepoAlias,
            FieldId::CherryBranch,
            FieldId::CloneUrl,
            FieldId::CloneParent,
            FieldId::NewRepoName,
            FieldId::NewRepoParent,
            FieldId::RepoSearch,
            FieldId::DiffSearch,
            FieldId::ChangesFilter,
            FieldId::TagName,
            FieldId::TagMessage,
            FieldId::WorktreeBranch,
            FieldId::WorktreePath,
            FieldId::WorktreeFilter,
            FieldId::CoAuthor,
            FieldId::AuthorName,
            FieldId::AuthorEmail,
        ] {
            if handle == &self.field_focus(id) {
                return Some(FocusTarget::Field(id));
            }
        }
        None
    }

    fn focus_handle_for(&self, target: FocusTarget) -> FocusHandle {
        match target {
            FocusTarget::RepoList => self.repo_list_focus.clone(),
            FocusTarget::Modal => self.modal_focus.clone(),
            FocusTarget::Field(id) => self.field_focus(id),
            FocusTarget::SummaryPill(filter) => self.summary_filter_focus(filter),
        }
    }

    /// The Worktrees section shows its filter only once the list is long
    /// enough that scanning it is the slow part.
    pub(crate) fn worktree_filter_visible(&self) -> bool {
        self.workbench_open()
            && !self.workbench_prs_tab
            && self.inspector_tab == InspectorTab::Branches
            && self
                .selected_repo()
                .is_some_and(|repo| repo.worktrees.len() > WORKTREE_FILTER_THRESHOLD)
    }

    /// Whether a target is part of the tree this frame can render.
    fn focus_target_visible(&self, target: FocusTarget) -> bool {
        match target {
            FocusTarget::RepoList => self.repo_list_visible(),
            FocusTarget::Modal => self.has_modal_open(),
            FocusTarget::SummaryPill(_) => self.repo_list_visible(),
            FocusTarget::Field(id) => match id {
                FieldId::NewGroup => self.is_adding_group,
                FieldId::ModalPath | FieldId::ModalCustomGroup => self.is_add_modal_open,
                FieldId::SettingsBranch
                | FieldId::SettingsEditor
                | FieldId::SettingsAlternateEditor
                | FieldId::SettingsShell
                | FieldId::SettingsProxy => self.is_settings_open,
                FieldId::SettingsIdentityName
                | FieldId::SettingsIdentityEmail
                | FieldId::SettingsRemoteUrl => self.is_settings_open,
                FieldId::CommitMessage | FieldId::CommitBody => self.commit_bar_visible(),
                FieldId::SquashSummary | FieldId::SquashBody => self.squash_prompt.is_some(),
                FieldId::BranchName => matches!(
                    self.branch_prompt.as_ref().map(|prompt| &prompt.kind),
                    Some(
                        BranchPromptKind::Create { .. }
                            | BranchPromptKind::CreateFromCommit { .. }
                            | BranchPromptKind::Rename { .. }
                    )
                ),
                FieldId::RepoAlias => self.alias_prompt.is_some(),
                FieldId::CherryBranch => self
                    .cherry_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.target == CherryPickTargetChoice::NewBranch),
                FieldId::CloneUrl | FieldId::CloneParent => self.is_clone_modal_open,
                FieldId::NewRepoName | FieldId::NewRepoParent => self.is_new_repo_modal_open,
                FieldId::RepoSearch => self.repo_list_visible(),
                FieldId::DiffSearch => self.diff_search_visible(),
                FieldId::ChangesFilter => self.changes_filter_visible(),
                FieldId::TagName | FieldId::TagMessage => matches!(
                    self.tag_prompt.as_ref().map(|prompt| &prompt.kind),
                    Some(TagPromptKind::Create { .. })
                ),
                FieldId::WorktreeBranch | FieldId::WorktreePath => self.worktree_prompt.is_some(),
                FieldId::WorktreeFilter => self.worktree_filter_visible(),
                FieldId::CoAuthor => self.commit_bar_visible(),
                FieldId::AuthorName | FieldId::AuthorEmail => self.author_prompt.is_some(),
            },
        }
    }

    /// Keep the keyboard on a live control: restore a dialog's previous focus,
    /// service a one-shot request, or fall back to the repository list when
    /// nothing editable owns the keyboard.
    fn sync_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.has_modal_open() {
            return;
        }

        if let Some(target) = self.pending_focus.take() {
            if self.focus_target_visible(target) {
                window.focus(&self.focus_handle_for(target), cx);
            }
        }

        if std::mem::take(&mut self.restore_focus) {
            let preferred = self.last_main_focus.unwrap_or(FocusTarget::RepoList);
            let target = if self.focus_target_visible(preferred) {
                preferred
            } else {
                FocusTarget::RepoList
            };
            if self.focus_target_visible(target) {
                window.focus(&self.focus_handle_for(target), cx);
            }
        }

        if let Some(target) = window
            .focused(cx)
            .and_then(|handle| self.focus_target_for(&handle))
        {
            if self.focus_target_visible(target) {
                self.last_main_focus = Some(target);
                return;
            }
            // The focused control left the tree, e.g. the dashboard list was
            // replaced by the workbench; hand focus to the new surface below.
            window.blur(cx);
        }

        if self.workbench_open() {
            window.focus(&self.workbench_focus, cx);
        } else if self.repo_list_visible() {
            window.focus(&self.repo_list_focus, cx);
            self.last_main_focus = Some(FocusTarget::RepoList);
        }
    }

    /// Escape that no focused control claimed: close a transient menu first,
    /// then leave the workbench for the dashboard. Dialogs and text fields
    /// intercept Escape before it reaches the root.
    fn handle_root_key(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key != "escape" || self.has_modal_open() {
            return;
        }
        if self.context_menu.is_some() {
            self.close_file_menu(cx);
            cx.stop_propagation();
        } else if self.group_menu_open {
            self.group_menu_open = false;
            cx.notify();
            cx.stop_propagation();
        } else if self.repo_drawer_open {
            self.close_repo_drawer(cx);
            cx.stop_propagation();
        } else if self.workbench_open() {
            self.select_section(NavSection::Overview, cx);
            cx.stop_propagation();
        }
    }

    /// Give the list keyboard focus, e.g. after a row click.
    pub fn focus_repo_list(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.repo_list_focus, cx);
    }

    /// The repository list's focus handle, so the list view can make it the
    /// active key context.
    pub fn repo_list_focus(&self) -> FocusHandle {
        self.repo_list_focus.clone()
    }

    /// Focus handle for one summary filter pill, so it can take keyboard focus
    /// and paint a visible ring.
    pub fn summary_filter_focus(&self, filter: SummaryFilter) -> FocusHandle {
        match filter.index() {
            Some(index) => self.summary_focus[index].clone(),
            // Overview-only chips are not part of the legacy summary strip.
            None => self.repo_list_focus.clone(),
        }
    }

    /// ⌘K: put the caret in the inventory search without disturbing its text.
    pub fn focus_repo_search(&mut self, cx: &mut Context<Self>) {
        if self.has_modal_open() {
            return;
        }
        self.pending_focus = Some(FocusTarget::Field(FieldId::RepoSearch));
        cx.notify();
    }

    /// Clear the inventory search. The keyboard stays where it is; the caller
    /// decides whether to hand it back to the list.
    pub fn clear_repo_search(&mut self, cx: &mut Context<Self>) {
        self.repo_search.clear();
        self.repo_scroll_to_selection = false;
        cx.notify();
    }

    /// New Group toggles the inline field and puts the caret in it.
    pub fn toggle_new_group(&mut self, cx: &mut Context<Self>) {
        self.is_adding_group = !self.is_adding_group;
        if self.is_adding_group {
            self.pending_focus = Some(FocusTarget::Field(FieldId::NewGroup));
        } else {
            self.group_field.clear();
        }
        cx.notify();
    }

    /// Escape closes the topmost dialog, whatever control inside it has focus.
    pub fn dismiss_modal(&mut self, cx: &mut Context<Self>) {
        // Topmost first: this mirrors the order dialogs are painted in `render`.
        if self.update_dialog_open {
            self.close_update_dialog(cx);
        } else if self.is_settings_open {
            self.close_settings(cx);
        } else if self.is_add_modal_open {
            self.close_add_modal(cx);
        } else if self.tag_prompt.is_some() {
            self.cancel_tag_prompt(cx);
        } else if self.author_prompt.is_some() {
            self.cancel_author_prompt(cx);
        } else if self.branch_prompt.is_some() {
            self.cancel_branch_prompt(cx);
        } else if self.worktree_prompt.is_some() {
            self.cancel_worktree_prompt(cx);
        } else if self.alias_prompt.is_some() {
            self.cancel_alias_prompt(cx);
        } else if self.checkout_prompt.is_some() {
            self.cancel_checkout_prompt(cx);
        } else if self.lfs_prompt.is_some() {
            self.dismiss_lfs_prompt(cx);
        } else if self.squash_prompt.is_some() {
            self.cancel_squash_prompt(cx);
        } else if self.cherry_prompt.is_some() {
            self.cancel_cherry_prompt(cx);
        } else if self.confirm.is_some() {
            self.cancel_confirm(cx);
        } else if self.conflict_dialog.is_some() {
            self.close_conflict_dialog(cx);
        } else if self.is_clone_modal_open {
            self.close_clone_modal(cx);
        } else if self.is_new_repo_modal_open {
            self.close_new_repo_modal(cx);
        } else if self.stash_modal.is_some() {
            self.close_stash_modal(cx);
        } else if self.recovery_modal.is_some() {
            self.close_recovery_modal(cx);
        }
    }

    /// Tab and Shift+Tab move between the dialog's tab stops only. No field
    /// behind the dialog is a tab stop, so this cannot escape it.
    pub fn focus_modal_tab_stop(&self, forward: bool, window: &mut Window, cx: &mut App) {
        if !self.has_modal_open() {
            return;
        }
        if forward {
            window.focus_next(cx);
        } else {
            window.focus_prev(cx);
        }
    }

    /// Tab on a dialog card moves into (or around) the dialog's fields.
    pub fn handle_modal_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "tab" {
            self.focus_modal_tab_stop(!event.keystroke.modifiers.shift, window, cx);
        }
    }

    pub fn field_state_mut(&mut self, id: FieldId) -> &mut FieldState {
        match id {
            FieldId::NewGroup => &mut self.group_field,
            FieldId::ModalPath => &mut self.modal_path,
            FieldId::ModalCustomGroup => &mut self.modal_custom_group,
            FieldId::SettingsBranch => &mut self.settings_branch_field,
            FieldId::SettingsShell => &mut self.settings_shell_field,
            FieldId::CommitMessage => &mut self.composers.active_mut().message,
            FieldId::CommitBody => &mut self.composers.active_mut().body,
            FieldId::SquashSummary => &mut self.squash_summary,
            FieldId::SquashBody => &mut self.squash_body,
            FieldId::SettingsEditor => &mut self.settings_editor_field,
            FieldId::SettingsAlternateEditor => &mut self.settings_alternate_editor_field,
            FieldId::SettingsIdentityName => &mut self.settings_identity_name,
            FieldId::SettingsIdentityEmail => &mut self.settings_identity_email,
            FieldId::SettingsRemoteUrl => &mut self.settings_remote_field,
            FieldId::SettingsProxy => &mut self.settings_proxy_field,
            FieldId::BranchName => &mut self.branch_field,
            FieldId::RepoAlias => &mut self.alias_field,
            FieldId::CherryBranch => &mut self.cherry_field,
            FieldId::CloneUrl => &mut self.clone_url,
            FieldId::CloneParent => &mut self.clone_parent,
            FieldId::NewRepoName => &mut self.new_repo_name,
            FieldId::NewRepoParent => &mut self.new_repo_parent,
            FieldId::RepoSearch => &mut self.repo_search,
            FieldId::DiffSearch => &mut self.diff_search,
            FieldId::ChangesFilter => &mut self.changes_filter,
            FieldId::TagName => &mut self.tag_name_field,
            FieldId::TagMessage => &mut self.tag_message_field,
            FieldId::WorktreeBranch => &mut self.worktree_branch,
            FieldId::WorktreePath => &mut self.worktree_path,
            FieldId::WorktreeFilter => &mut self.worktree_filter,
            FieldId::CoAuthor => &mut self.composers.active_mut().co_author_input,
            FieldId::AuthorName => {
                &mut self
                    .author_prompt
                    .as_mut()
                    .expect("author name field exists only while its dialog is open")
                    .name
            }
            FieldId::AuthorEmail => {
                &mut self
                    .author_prompt
                    .as_mut()
                    .expect("author email field exists only while its dialog is open")
                    .email
            }
        }
    }

    pub fn field_state(&self, id: FieldId) -> &FieldState {
        match id {
            FieldId::NewGroup => &self.group_field,
            FieldId::ModalPath => &self.modal_path,
            FieldId::ModalCustomGroup => &self.modal_custom_group,
            FieldId::SettingsBranch => &self.settings_branch_field,
            FieldId::SettingsShell => &self.settings_shell_field,
            FieldId::CommitMessage => &self.composers.active().message,
            FieldId::CommitBody => &self.composers.active().body,
            FieldId::SquashSummary => &self.squash_summary,
            FieldId::SquashBody => &self.squash_body,
            FieldId::SettingsEditor => &self.settings_editor_field,
            FieldId::SettingsAlternateEditor => &self.settings_alternate_editor_field,
            FieldId::SettingsIdentityName => &self.settings_identity_name,
            FieldId::SettingsIdentityEmail => &self.settings_identity_email,
            FieldId::SettingsRemoteUrl => &self.settings_remote_field,
            FieldId::SettingsProxy => &self.settings_proxy_field,
            FieldId::BranchName => &self.branch_field,
            FieldId::RepoAlias => &self.alias_field,
            FieldId::CherryBranch => &self.cherry_field,
            FieldId::CloneUrl => &self.clone_url,
            FieldId::CloneParent => &self.clone_parent,
            FieldId::NewRepoName => &self.new_repo_name,
            FieldId::NewRepoParent => &self.new_repo_parent,
            FieldId::RepoSearch => &self.repo_search,
            FieldId::DiffSearch => &self.diff_search,
            FieldId::ChangesFilter => &self.changes_filter,
            FieldId::TagName => &self.tag_name_field,
            FieldId::TagMessage => &self.tag_message_field,
            FieldId::WorktreeBranch => &self.worktree_branch,
            FieldId::WorktreePath => &self.worktree_path,
            FieldId::WorktreeFilter => &self.worktree_filter,
            FieldId::CoAuthor => &self.composers.active().co_author_input,
            FieldId::AuthorName => {
                &self
                    .author_prompt
                    .as_ref()
                    .expect("author name field exists only while its dialog is open")
                    .name
            }
            FieldId::AuthorEmail => {
                &self
                    .author_prompt
                    .as_ref()
                    .expect("author email field exists only while its dialog is open")
                    .email
            }
        }
    }

    pub fn field_focus(&self, id: FieldId) -> FocusHandle {
        match id {
            FieldId::NewGroup => self.group_field_focus.clone(),
            FieldId::ModalPath => self.modal_path_focus.clone(),
            FieldId::ModalCustomGroup => self.modal_custom_group_focus.clone(),
            FieldId::SettingsBranch => self.settings_branch_focus.clone(),
            FieldId::SettingsEditor => self.settings_editor_focus.clone(),
            FieldId::SettingsAlternateEditor => self.settings_alternate_editor_focus.clone(),
            FieldId::SettingsIdentityName => self.settings_identity_name_focus.clone(),
            FieldId::SettingsIdentityEmail => self.settings_identity_email_focus.clone(),
            FieldId::SettingsRemoteUrl => self.settings_remote_focus.clone(),
            FieldId::SettingsProxy => self.settings_proxy_focus.clone(),
            FieldId::SettingsShell => self.settings_shell_focus.clone(),
            FieldId::CommitMessage => self.commit_focus.clone(),
            FieldId::CommitBody => self.commit_body_focus.clone(),
            FieldId::SquashSummary => self.squash_summary_focus.clone(),
            FieldId::SquashBody => self.squash_body_focus.clone(),
            FieldId::BranchName => self.branch_focus.clone(),
            FieldId::RepoAlias => self.alias_focus.clone(),
            FieldId::CherryBranch => self.cherry_focus.clone(),
            FieldId::CloneUrl => self.clone_url_focus.clone(),
            FieldId::CloneParent => self.clone_parent_focus.clone(),
            FieldId::NewRepoName => self.new_repo_name_focus.clone(),
            FieldId::NewRepoParent => self.new_repo_parent_focus.clone(),
            FieldId::RepoSearch => self.repo_search_focus.clone(),
            FieldId::DiffSearch => self.diff_search_focus.clone(),
            FieldId::ChangesFilter => self.changes_filter_focus.clone(),
            FieldId::TagName => self.tag_name_focus.clone(),
            FieldId::TagMessage => self.tag_message_focus.clone(),
            FieldId::WorktreeBranch => self.worktree_branch_focus.clone(),
            FieldId::WorktreePath => self.worktree_path_focus.clone(),
            FieldId::WorktreeFilter => self.worktree_filter_focus.clone(),
            FieldId::CoAuthor => self.co_author_focus.clone(),
            FieldId::AuthorName => self.author_name_focus.clone(),
            FieldId::AuthorEmail => self.author_email_focus.clone(),
        }
    }

    /// Apply a keystroke to the field. Returns whether the field consumed it,
    /// so the caller can stop it bubbling to list-level handlers.
    pub fn handle_field_key(
        &mut self,
        id: FieldId,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Search navigation owns Enter and the arrows while the query field is
        // focused: they step matches instead of moving the caret.
        if id == FieldId::DiffSearch {
            match event.keystroke.key.as_str() {
                "enter" => {
                    self.step_diff_search(!event.keystroke.modifiers.shift, cx);
                    return true;
                }
                "up" => {
                    self.step_diff_search(false, cx);
                    return true;
                }
                "down" => {
                    self.step_diff_search(true, cx);
                    return true;
                }
                _ => {}
            }
        }

        // Tab walks the dialog's own fields; the window's tab stops outside it
        // are not tab stops while a dialog is open.
        if id.is_modal() && event.keystroke.key == "tab" {
            self.focus_modal_tab_stop(!event.keystroke.modifiers.shift, window, cx);
            return true;
        }

        let outcome = {
            let state = self.field_state_mut(id);
            apply_field_key(state, event, cx)
        };

        match outcome {
            FieldKey::Ignored => false,
            FieldKey::Changed => {
                if id == FieldId::DiffSearch {
                    // A new query invalidates the old position in the list.
                    self.diff_search_current = 0;
                }
                cx.notify();
                true
            }
            FieldKey::Cancel => {
                self.cancel_field(id, cx);
                if id == FieldId::RepoSearch {
                    self.focus_repo_list(window, cx);
                } else if matches!(id, FieldId::DiffSearch | FieldId::ChangesFilter) {
                    window.focus(&self.workbench_focus, cx);
                }
                true
            }
            FieldKey::Submit => {
                self.submit_field(id, cx);
                true
            }
        }
    }

    /// Escape in a field: close whichever surface owns it.
    fn cancel_field(&mut self, id: FieldId, cx: &mut Context<Self>) {
        if id == FieldId::RepoSearch {
            self.repo_search.clear();
            self.repo_scroll_to_selection = false;
            cx.notify();
            return;
        }
        if id == FieldId::DiffSearch {
            self.clear_diff_search(cx);
            return;
        }
        if id == FieldId::ChangesFilter {
            self.changes_filter.clear();
            cx.notify();
            return;
        }
        if id == FieldId::WorktreeFilter {
            self.worktree_filter.clear();
            cx.notify();
            return;
        }
        if matches!(id, FieldId::WorktreeBranch | FieldId::WorktreePath) {
            self.cancel_worktree_prompt(cx);
            return;
        }
        if id == FieldId::BranchName {
            self.branch_prompt = None;
            self.branch_field.clear();
            cx.notify();
            return;
        }
        if id == FieldId::TagName || id == FieldId::TagMessage {
            self.cancel_tag_prompt(cx);
            return;
        }
        if id == FieldId::RepoAlias {
            self.cancel_alias_prompt(cx);
            return;
        }
        if id == FieldId::CoAuthor {
            let composer = self.composers.active_mut();
            composer.co_author_input.clear();
            composer.co_author_error = None;
            cx.notify();
            return;
        }
        if matches!(id, FieldId::AuthorName | FieldId::AuthorEmail) {
            self.cancel_author_prompt(cx);
            return;
        }
        if id == FieldId::CherryBranch {
            self.cancel_cherry_prompt(cx);
            return;
        }
        if matches!(id, FieldId::SquashSummary | FieldId::SquashBody) {
            self.cancel_squash_prompt(cx);
            return;
        }
        if id == FieldId::CommitMessage && self.composer().amending {
            self.cancel_amend(cx);
            return;
        }
        if id == FieldId::NewGroup {
            self.is_adding_group = false;
            self.group_field.clear();
        } else if self.is_settings_open {
            self.close_settings(cx);
        } else if self.is_add_modal_open {
            self.close_add_modal(cx);
        } else if self.selected_repo_id.is_some() {
            self.close_inspector(cx);
        }
        cx.notify();
    }

    /// Enter in a field: run the action that field belongs to.
    fn submit_field(&mut self, id: FieldId, cx: &mut Context<Self>) {
        match id {
            FieldId::NewGroup => {
                let name = self.group_field.value.clone();
                self.group_field.clear();
                self.is_adding_group = false;
                self.create_group(name, cx);
            }
            FieldId::ModalPath | FieldId::ModalCustomGroup => {
                if self.modal_group_choice == "__new__"
                    && self.modal_custom_group.value.trim().is_empty()
                {
                    self.modal_error = Some("Enter a group name.".to_string());
                    cx.notify();
                } else {
                    self.submit_add_modal(cx);
                }
            }
            FieldId::SettingsBranch => self.commit_settings_branch(cx),
            FieldId::SettingsEditor => self.commit_settings_editor(cx),
            FieldId::SettingsAlternateEditor => self.commit_settings_alternate_editor(cx),
            FieldId::SettingsIdentityName | FieldId::SettingsIdentityEmail => {
                self.commit_settings_identity(cx)
            }
            FieldId::SettingsRemoteUrl => self.commit_settings_remote(cx),
            FieldId::SettingsProxy => self.commit_settings_proxy(cx),
            FieldId::SettingsShell => self.commit_settings_shell(cx),
            FieldId::CommitMessage => self.commit_selected(cx),
            FieldId::BranchName => self.submit_branch_prompt(cx),
            FieldId::RepoAlias => self.submit_alias_prompt(cx),
            FieldId::CherryBranch => self.submit_cherry_prompt(cx),
            FieldId::CommitBody => self.commit_selected(cx),
            FieldId::SquashSummary | FieldId::SquashBody => self.submit_squash_prompt(cx),
            FieldId::CloneUrl => self.submit_clone(cx),
            FieldId::CloneParent => self.submit_clone(cx),
            FieldId::NewRepoName => self.submit_new_repo(cx),
            FieldId::NewRepoParent => self.submit_new_repo(cx),
            FieldId::TagName | FieldId::TagMessage => self.submit_tag_prompt(cx),
            FieldId::WorktreeBranch | FieldId::WorktreePath => self.submit_worktree_prompt(cx),
            FieldId::CoAuthor => self.add_co_author(cx),
            FieldId::AuthorName | FieldId::AuthorEmail => self.submit_author_prompt(cx),
            // The search fields have no submit action of their own; Enter is
            // handled by the field wrapper (diff search) or ignored.
            FieldId::RepoSearch
            | FieldId::DiffSearch
            | FieldId::ChangesFilter
            | FieldId::WorktreeFilter => {}
        }
    }

    /// Focus-tracking text field element.
    pub fn text_field(
        &self,
        id: FieldId,
        placeholder: &'static str,
        variant: crate::ui::FieldVariant,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let focus = self.field_focus(id).tab_stop(id.is_modal());
        let focused = focus.is_focused(window);
        let state = self.field_state(id).clone();
        let theme = self.theme;
        let text_id = gpui::ElementId::named_usize("field-text", id as u8 as usize);

        let row = crate::ui::field(&theme, &state, placeholder, focused, variant, text_id)
            .id(gpui::ElementId::named_usize("field", id as u8 as usize))
            .track_focus(&focus)
            .key_context(TEXT_FIELD_KEY_CONTEXT)
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    if matches!(id, FieldId::ModalPath | FieldId::ModalCustomGroup) {
                        this.modal_group_menu_open = false;
                    }
                    // This press belongs to a text field, so the window-level
                    // handler must leave focus alone.
                    this.text_click_claimed = true;
                    window.focus(&this.field_focus(id), cx);
                    let state = this.field_state_mut(id);
                    if event.click_count >= 2 {
                        // No glyph metrics here, so a double-click selects the
                        // whole line rather than guessing a word boundary.
                        state.select_all();
                    } else {
                        state.end();
                    }
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if this.handle_field_key(id, event, window, cx) {
                    cx.stop_propagation();
                }
            }));

        row
    }

    /// Actions for the current commit selection: combined diff, cherry-pick
    /// and clear. Rendered by the workbench and the inspector Commits lists.
    pub fn render_commit_selection_bar(
        &self,
        repo: &Repository,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let count = self.selected_commit_count(repo);
        if count == 0 {
            return None;
        }
        let theme = self.theme;
        let t = theme.repoglance;
        let noun = if count == 1 { "commit" } else { "commits" };
        let repo_view = repo.clone();
        let repo_pick = repo.clone();
        Some(
            div()
                .debug_selector(|| "commit-selection-bar".to_string())
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(alpha(t.accent_primary, 0.35))
                .bg(t.surface_subtle)
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(W_SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(format!("{count} {noun} selected")),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_shrink_0()
                        .child(
                            crate::ui::secondary_button(&theme, "View changes", None)
                                .id("commit-selection-view")
                                .on_click(cx.listener(move |this, _e, _w, cx| {
                                    this.open_commit_range_view(&repo_view, cx);
                                })),
                        )
                        .child(
                            crate::ui::secondary_button(&theme, "Cherry-pick…", None)
                                .id("commit-selection-cherry")
                                .on_click(cx.listener(move |this, _e, _w, cx| {
                                    this.open_cherry_pick_for_selection(&repo_pick, cx);
                                })),
                        )
                        .child(
                            crate::ui::secondary_button(&theme, "Clear", None)
                                .id("commit-selection-clear")
                                .on_click(cx.listener(|this, _e, _w, cx| {
                                    this.clear_commit_selection(cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Render for VantageApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        self.sync_focus(window, cx);

        let base = if self.workbench_open() {
            let workbench_focus = self.workbench_focus.clone();
            div()
                .size_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .track_focus(&workbench_focus)
                .child(self.render_workbench(window, cx))
                .into_any_element()
        } else {
            let list_focus = self.repo_list_focus();
            div()
                .size_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .track_focus(&list_focus)
                .key_context(REPO_LIST_KEY_CONTEXT)
                .child(self.render_repo_tiles_dashboard(window, cx))
                .into_any_element()
        };

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(theme.bg_app)
            .fg(theme.text_app)
            .font_family(crate::theme::FONT_SANS)
            .text_size(crate::theme::scaled_px(
                crate::theme::TEXT_SM,
                crate::theme::TextArea::Interface,
            ))
            .line_height(crate::theme::LH_SM);
        if let Some(notice) = self.render_state_recovery(cx) {
            root = root.child(notice);
        }
        let mut root = root
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .w_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(base),
            )
            // Any press a text field did not claim drops focus, so clicking into
            // empty space leaves the commit box blurred instead of still taking
            // keystrokes.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event: &gpui::MouseDownEvent, window, cx| {
                    this.drag_over_repo = None;
                    if std::mem::take(&mut this.text_click_claimed) {
                        return;
                    }
                    window.blur(cx);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::handle_root_key))
            // Finder drops arrive as ExternalPaths on the window root; every
            // folder is scanned for repositories and the batch is added at
            // once. Dropping a single repository folder adds just it.
            .on_drop::<gpui::ExternalPaths>(cx.listener(
                |this, paths: &gpui::ExternalPaths, _window, cx| {
                    // Dropping while a group is being viewed files the new
                    // repositories there, like the add dialog's group default.
                    let group = (this.active_group != "All").then(|| this.active_group.clone());
                    this.add_repos_from_paths(paths.paths().to_vec(), group, false, cx);
                },
            ));

        // A transparent full-window catcher behind the deferred group menu:
        // any press outside the menu closes it. The menu itself is painted in
        // the deferred layer, so its own options still receive the click.
        if self.group_menu_open {
            root = root.child(
                div()
                    .id("group-menu-dismiss")
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .size_full()
                    .bg(rgba(0x00000000))
                    .on_click(cx.listener(|this, _e, _w, cx| {
                        this.group_menu_open = false;
                        cx.notify();
                    })),
            );
        }
        // A right-click menu: a press anywhere else dismisses it, and the panel
        // paints above everything in the deferred layer.
        if let Some(menu) = self.context_menu.clone() {
            let t = theme.repoglance;
            let bounds = window.bounds();
            if let ContextMenu::Branches {
                repo_id,
                branches,
                x: anchor_x,
                y: anchor_y,
            } = &menu
            {
                let width = 300.0;
                let max_height = (f32::from(bounds.size.height) - 16.0).min(420.0);
                let height = (90.0 + 34.0 * branches.len() as f32).min(max_height);
                let x = (*anchor_x)
                    .min(f32::from(bounds.size.width) - width - 8.0)
                    .max(8.0);
                let y = (*anchor_y)
                    .min(f32::from(bounds.size.height) - height - 8.0)
                    .max(8.0);
                let panel = div()
                    .id("card-branch-menu-scroll")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .max_h(px(max_height))
                    .flex()
                    .flex_col()
                    .p(px(8.0))
                    .overflow_y_scroll()
                    .bg(t.tile)
                    .text_color(t.text)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(13.0))
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(OVERLAY_PANEL_RADIUS))
                    .shadow(vec![overlay_shadow(&theme)])
                    .child(crate::views::repo_drawer::render_branch_list(
                        t,
                        branches,
                        repo_id,
                        "card-branch-menu",
                        true,
                        cx,
                    ));
                let animated = panel.with_animation(
                    "card-branch-menu-anim",
                    Animation::new(Duration::from_millis(OVERLAY_ANIM_MS))
                        .with_easing(ease_out_quint()),
                    move |panel, delta| {
                        let delta = anim_delta(delta);
                        panel.opacity(delta).top(px(y + (1.0 - delta) * 4.0))
                    },
                );
                root = root
                    .child(
                        div()
                            .id("context-menu-dismiss")
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .size_full()
                            .bg(rgba(0x00000000))
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.close_file_menu(cx);
                            })),
                    )
                    .child(deferred(animated));
            } else {
                let (anchor_x, anchor_y, title) = match &menu {
                    ContextMenu::File { path, x, y, .. } => {
                        let name = path
                            .rsplit_once('/')
                            .map_or(path.as_str(), |(_, name)| name)
                            .to_string();
                        (*x, *y, name)
                    }
                    ContextMenu::Repo { name, x, y, .. } => (*x, *y, name.clone()),
                    ContextMenu::Branch { name, x, y, .. } => (*x, *y, name.clone()),
                    ContextMenu::Branches { x, y, .. } => (*x, *y, "Switch branch".to_string()),
                    ContextMenu::Commit {
                        short,
                        subject,
                        x,
                        y,
                        ..
                    } => (*x, *y, format!("{short}  {subject}")),
                    ContextMenu::Tag { name, x, y, .. } => (*x, *y, name.clone()),
                };
                let items = menu.rows();
                let width = CONTEXT_MENU_WIDTH;
                let height = 62.0 + OVERLAY_ROW_HEIGHT * items.len() as f32;
                let x = anchor_x
                    .min(f32::from(bounds.size.width) - width - 8.0)
                    .max(8.0);
                let y = anchor_y
                    .min(f32::from(bounds.size.height) - height - 8.0)
                    .max(8.0);

                let mut panel = div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .p(px(8.0))
                    .bg(t.tile)
                    .text_color(t.text)
                    .font_family(REPOGLANCE_FONT_SANS)
                    .text_size(px(13.0))
                    .border_1()
                    .border_color(t.line)
                    .rounded(px(12.0))
                    .shadow(vec![overlay_shadow(&theme)])
                    .child(
                        div()
                            .px(px(10.0))
                            .pt(px(4.0))
                            .pb(px(6.0))
                            .text_size(px(12.5))
                            .font_weight(W_BOLD)
                            .text_color(t.text)
                            .truncate()
                            .child(title),
                    )
                    .child(div().h(px(1.0)).mx(px(2.0)).my(px(4.0)).bg(t.line));

                for (label, action, destructive) in items {
                    let label: gpui::SharedString = match &action {
                        ContextAction::SwitchToBranch { branch, .. } => {
                            gpui::SharedString::from(branch.clone())
                        }
                        _ => gpui::SharedString::from(label),
                    };
                    let row = div()
                        .id(gpui::SharedString::from(format!("ctx-{label}")))
                        .flex()
                        .items_center()
                        .w_full()
                        .min_h(px(OVERLAY_ROW_HEIGHT))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(8.0))
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .font_weight(W_MEDIUM)
                        .text_color(if destructive { t.diverged.fg } else { t.text })
                        .child(div().flex_1().min_w(px(0.0)).truncate().child(label))
                        .on_click(cx.listener(move |this, _e, _w, cx| {
                            this.run_context_action(&action, cx);
                        }));
                    let row = if destructive {
                        row.hover(move |s| s.bg(t.diverged.bg))
                    } else {
                        row.hover(move |s| s.bg(t.hover))
                    };
                    panel = panel.child(row);
                }

                let animated = panel.with_animation(
                    "context-menu-anim",
                    Animation::new(Duration::from_millis(OVERLAY_ANIM_MS))
                        .with_easing(ease_out_quint()),
                    move |panel, delta| {
                        let delta = anim_delta(delta);
                        panel.opacity(delta).top(px(y + (1.0 - delta) * 4.0))
                    },
                );
                root = root
                    .child(
                        div()
                            .id("context-menu-dismiss")
                            .absolute()
                            .top(px(0.0))
                            .left(px(0.0))
                            .size_full()
                            .bg(rgba(0x00000000))
                            .on_click(cx.listener(|this, _e, _w, cx| {
                                this.close_file_menu(cx);
                            })),
                    )
                    .child(deferred(animated));
            }
        }
        if self.stash_modal.is_some() {
            let modal = self.render_stash_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.recovery_modal.is_some() {
            let modal = self.render_recovery_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.is_new_repo_modal_open {
            let modal = self.render_new_repo_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.is_clone_modal_open {
            let modal = self.render_clone_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.conflict_dialog.is_some() {
            let modal = self.render_conflict_dialog(window, cx);
            root = root.child(deferred(modal));
        }
        if self.confirm.is_some() {
            let modal = self.render_confirm_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.lfs_prompt.is_some() {
            let modal = self.render_lfs_prompt_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.branch_prompt.is_some() {
            let modal = self.render_branch_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.tag_prompt.is_some() {
            let modal = self.render_tag_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.worktree_prompt.is_some() {
            let modal = self.render_worktree_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.alias_prompt.is_some() {
            let modal = self.render_alias_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.author_prompt.is_some() {
            let modal = self.render_author_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.checkout_prompt.is_some() {
            let modal = self.render_checkout_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.squash_prompt.is_some() {
            let modal = self.render_squash_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if self.cherry_prompt.is_some() {
            let modal = self.render_cherry_prompt(window, cx);
            root = root.child(deferred(modal));
        }
        if self.is_add_modal_open {
            root = root.child(self.render_add_repo_modal(window, cx));
        }
        if self.is_settings_open {
            root = root.child(self.render_settings_modal(window, cx));
        }
        if self.update_dialog_open {
            let modal = self.render_update_modal(window, cx);
            root = root.child(deferred(modal));
        }
        if let Some(toast) = self.render_toast(window, cx) {
            root = root.child(toast);
        }
        if let Some(details) = self.render_toast_details(cx) {
            root = root.child(deferred(details));
        }
        root
    }
}

/// Identity of an asynchronous commit, comparison or stash load.
///
/// `generation` makes even a reload of the same target distinct, `repo_id`
/// pins the load to one repository and `kind` names the exact target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadRequest {
    pub generation: u64,
    pub repo_id: String,
    pub kind: LoadKind,
}

/// What a [`LoadRequest`] is loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadKind {
    Commit { sha: String },
    Range { oldest: String, newest: String },
    Compare { base: String, other: String },
    Stashes,
    Conflicts,
    Recovery,
}

/// Why a clone attempt did not register a repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloneFailure {
    Cancelled,
    Failed(String),
}

impl CloneFailure {
    pub fn message(&self) -> &str {
        match self {
            Self::Cancelled => "Clone cancelled. Nothing was added to the workspace.",
            Self::Failed(message) => message,
        }
    }
}

/// Messages from the background clone to its UI loop.
enum CloneMessage {
    Progress(String),
    Done(Box<anyhow::Result<Repository>>),
}

/// Turn a backend error into the state the clone dialog shows.
fn clone_failure(error: &anyhow::Error) -> CloneFailure {
    match error.downcast_ref::<vantage_core::AppError>() {
        Some(error) if error.is_cancelled() => CloneFailure::Cancelled,
        Some(error) => CloneFailure::Failed(format!("Clone failed: {}", error.message)),
        None => CloneFailure::Failed(format!("Clone failed: {error}")),
    }
}

/// The stash list, opened as a dialog.
#[derive(Clone, Debug)]
pub struct StashModal {
    pub repo_id: String,
    pub entries: Vec<vantage_core::state::StashEntry>,
    pub loading: bool,
    pub error: Option<String>,
    /// The load this dialog is waiting on; a result for any other request is
    /// discarded.
    pub request: LoadRequest,
}

impl StashModal {
    fn loading(request: LoadRequest, repo_id: &str) -> Self {
        Self {
            repo_id: repo_id.to_string(),
            entries: Vec::new(),
            loading: true,
            error: None,
            request,
        }
    }
}

/// The recovery browser: backup refs and trashed untracked files.
#[derive(Clone, Debug)]
pub struct RecoveryModal {
    pub repo_id: String,
    pub backups: Vec<vantage_core::state::BackupInfo>,
    pub trash: Vec<vantage_core::state::TrashEntry>,
    pub loading: bool,
    pub error: Option<String>,
    pub request: LoadRequest,
}

impl RecoveryModal {
    fn loading(request: LoadRequest, repo_id: &str) -> Self {
        Self {
            repo_id: repo_id.to_string(),
            backups: Vec::new(),
            trash: Vec::new(),
            loading: true,
            error: None,
            request,
        }
    }
}

/// Apply a finished recovery load only while the dialog still waits on it.
fn apply_recovery_result(
    modal: Option<&mut RecoveryModal>,
    request: &LoadRequest,
    result: Result<
        (
            Vec<vantage_core::state::BackupInfo>,
            Vec<vantage_core::state::TrashEntry>,
        ),
        String,
    >,
) -> bool {
    let Some(modal) = modal else {
        return false;
    };
    if modal.request != *request {
        return false;
    }
    modal.loading = false;
    match result {
        Ok((backups, trash)) => {
            modal.backups = backups;
            modal.trash = trash;
            modal.error = None;
        }
        Err(error) => {
            modal.backups.clear();
            modal.trash.clear();
            modal.error = Some(error);
        }
    }
    true
}

/// Apply a finished stash load only while the dialog still waits on it.
///
/// Returns whether the result was applied. A dialog that was closed (or
/// replaced by a newer request) ignores the result instead of reopening.
fn apply_stash_result(
    modal: Option<&mut StashModal>,
    request: &LoadRequest,
    result: Result<Vec<vantage_core::state::StashEntry>, String>,
) -> bool {
    let Some(modal) = modal else {
        return false;
    };
    if modal.request != *request {
        return false;
    }
    modal.loading = false;
    match result {
        Ok(entries) => {
            modal.entries = entries;
            modal.error = None;
        }
        Err(error) => {
            modal.entries.clear();
            modal.error = Some(error);
        }
    }
    true
}

/// The conflict list, opened as a dialog.
#[derive(Clone, Debug)]
pub struct ConflictDialog {
    pub repo_id: String,
    pub entries: Vec<ConflictEntry>,
    pub loading: bool,
    pub error: Option<String>,
    /// The load this dialog is waiting on; a result for any other request is
    /// discarded.
    pub request: LoadRequest,
}

impl ConflictDialog {
    fn loading(request: LoadRequest, repo_id: &str) -> Self {
        Self {
            repo_id: repo_id.to_string(),
            entries: Vec::new(),
            loading: true,
            error: None,
            request,
        }
    }
}

/// Apply a finished conflict load only while the dialog still waits on it.
///
/// Returns whether the result was applied. A dialog that was closed (or
/// replaced by a newer request) ignores the result instead of reopening.
fn apply_conflict_result(
    dialog: Option<&mut ConflictDialog>,
    request: &LoadRequest,
    result: Result<Vec<ConflictEntry>, String>,
) -> bool {
    let Some(dialog) = dialog else {
        return false;
    };
    if dialog.request != *request {
        return false;
    }
    dialog.loading = false;
    match result {
        Ok(entries) => {
            dialog.entries = entries;
            dialog.error = None;
        }
        Err(error) => {
            dialog.entries.clear();
            dialog.error = Some(error);
        }
    }
    true
}

/// Drop one resolved path from an open dialog, leaving the other rows alone.
///
/// The dialog must belong to the repository the resolution ran in: if the
/// selection (and the dialog) moved on while git was working, the result is for
/// a list that is no longer on screen. Returns whether a row was removed.
fn apply_resolved_conflict(dialog: Option<&mut ConflictDialog>, repo_id: &str, path: &str) -> bool {
    let Some(dialog) = dialog else {
        return false;
    };
    if dialog.repo_id != repo_id {
        return false;
    }
    let before = dialog.entries.len();
    dialog.entries.retain(|entry| entry.path != path);
    dialog.entries.len() != before
}

/// A squash merge that stopped on conflicts, kept so the operation banner can
/// finish it with the prepared message or abandon it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingSquashMerge {
    pub repo_id: String,
    pub branch: String,
    pub message: String,
}

/// What the operation banner offers for one repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationBanner {
    /// A merge, rebase, cherry-pick or revert is in progress.
    InProgress {
        kind: vantage_core::state::OperationKind,
        has_conflicts: bool,
    },
    /// A squash merge from this branch stopped on conflicts.
    SquashMerge { branch: String, has_conflicts: bool },
    /// History was rewritten and the upstream moved, so a normal push would be
    /// rejected.
    ForcePush,
}

/// Pick the banner for `repo`: an in-progress operation first, then a paused
/// squash merge, then a pending force push.
pub fn operation_banner(
    repo: &Repository,
    pending_squash: Option<&PendingSquashMerge>,
    force_push_hinted: bool,
) -> Option<OperationBanner> {
    let has_conflicts = repo
        .uncommitted_files
        .iter()
        .any(|file| file.status == FileChangeStatus::Conflicted);
    if let Some(kind) = repo.operation {
        return Some(OperationBanner::InProgress {
            kind,
            has_conflicts,
        });
    }
    if let Some(pending) = pending_squash {
        return Some(OperationBanner::SquashMerge {
            branch: pending.branch.clone(),
            has_conflicts,
        });
    }
    force_push_hinted.then_some(OperationBanner::ForcePush)
}

/// A set of commits ticked in the Commits list, pinned to one repository.
///
/// Selection is by full SHA so a background rescan cannot make a row point at
/// a different commit. `anchor` is the row a Shift-click extends from.
#[derive(Clone, Debug, Default)]
pub struct CommitSelection {
    pub repo_id: String,
    pub anchor: Option<String>,
    pub selected: HashSet<String>,
}

impl CommitSelection {
    fn contains(&self, repo_id: &str, full_sha: &str) -> bool {
        self.repo_id == repo_id && self.selected.contains(full_sha)
    }
}

/// Where the cherry-pick dialog will land the selected commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CherryPickTargetChoice {
    CurrentBranch,
    Branch(String),
    NewBranch,
}

/// Confirmation and target picker for cherry-picking one commit or a range.
#[derive(Clone, Debug)]
pub struct CherryPickPrompt {
    pub repo_id: String,
    /// Oldest first, the order Git must replay them in.
    pub shas: Vec<String>,
    pub target: CherryPickTargetChoice,
}

/// A destructive action waiting for confirmation.
#[derive(Clone, Debug)]
pub struct ConfirmPrompt {
    pub title: String,
    pub body: String,
    pub label: &'static str,
    pub action: ConfirmAction,
}

/// Offer to initialize Git LFS for a repository that was just added or cloned.
#[derive(Clone, Debug)]
pub struct LfsPrompt {
    pub repo_id: String,
    pub repo_name: String,
    pub info: LfsInfo,
}

/// A squash waiting for its editable message.
#[derive(Clone, Debug)]
pub struct SquashPrompt {
    pub repo_id: String,
    /// Full SHA of the oldest commit in the range (the clicked row).
    pub up_to: String,
    pub count: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    DiscardRepository {
        repo_id: String,
        paths: Vec<String>,
    },
    /// Throw away selected lines of one file, after the diff was re-verified.
    DiscardLines {
        repo_id: String,
        path: String,
        selection: Vec<SelectedLine>,
    },
    ForgetRepository {
        repo_id: String,
    },
    MergeBranch {
        repo_id: String,
        target: String,
    },
    RebaseBranch {
        repo_id: String,
        target: String,
    },
    SquashMergeBranch {
        repo_id: String,
        branch: String,
        message: String,
    },
    UpdateFromDefault {
        repo_id: String,
    },
    ResetToCommit {
        repo_id: String,
        sha: String,
    },
    CheckoutCommit {
        repo_id: String,
        sha: String,
    },
    UndoCommit {
        repo_id: String,
        sha: String,
    },
    ResolveConflict {
        repo_id: String,
        path: String,
        side: ConflictSide,
    },
    ContinueOperation {
        repo_id: String,
    },
    ForcePush {
        repo_id: String,
    },
    AbortOperation {
        repo_id: String,
    },
    /// Remove a worktree folder. `force` discards uncommitted files.
    RemoveWorktree {
        repo_id: String,
        path: String,
        force: bool,
    },
    /// Drop metadata for worktrees whose folders are gone.
    PruneWorktrees {
        repo_id: String,
    },
    /// The composer opted into an empty commit and the user confirmed it.
    EmptyCommit {
        repo_id: String,
    },
    MoveCommit {
        repo_id: String,
        sha: String,
        up: bool,
    },
    RestoreBackup {
        repo_id: String,
        backup_ref: String,
    },
    DeleteBackup {
        repo_id: String,
        backup_ref: String,
    },
    PruneBackups {
        repo_id: String,
    },
    RestoreTrash {
        repo_id: String,
        trash_id: String,
        original_path: String,
        overwrite: bool,
    },
    DeleteTrash {
        repo_id: String,
        trash_id: String,
        original_path: String,
    },
    /// Git refused an operation because of dirty changes; confirm stashing
    /// (with an opt-in for untracked files) and retrying the same operation.
    StashAndContinue {
        repo_id: String,
        operation: StashOperation,
        include_untracked: bool,
    },
    /// A commit/amend hook rejected the change; confirm retrying that exact
    /// request once with `--no-verify`.
    BypassHook {
        request: CommitRequest,
    },
}

/// A commit opened in the detail view: its files, and which one is on screen.
#[derive(Clone, Debug)]
pub struct CommitView {
    pub repo_id: String,
    pub sha: String,
    pub subject: String,
    pub author: String,
    pub author_email: String,
    pub time: String,
    pub files: Vec<crate::model::CommitFile>,
    pub selected: usize,
    pub loading: bool,
    /// True when this is a branch comparison rather than one commit.
    pub comparing: bool,
    /// True when this is a combined diff for a selected commit range.
    pub range: bool,
    /// The load this view is waiting on; a result for any other request is
    /// discarded.
    pub request: LoadRequest,
    /// Git's message when the load failed, shown instead of an empty diff.
    pub error: Option<String>,
}

impl CommitView {
    fn commit(request: LoadRequest, repo: &Repository, commit: &crate::model::CommitEntry) -> Self {
        Self {
            repo_id: repo.id.clone(),
            sha: commit.sha.clone(),
            subject: commit.message.clone(),
            author: commit.author.clone(),
            author_email: commit.author_email.clone(),
            time: commit.relative_time.clone(),
            files: Vec::new(),
            selected: 0,
            loading: true,
            comparing: false,
            range: false,
            request,
            error: None,
        }
    }

    fn range(
        request: LoadRequest,
        repo: &Repository,
        oldest: &str,
        newest: &str,
        count: usize,
    ) -> Self {
        let oldest_entry = repo
            .recent_commits
            .iter()
            .find(|commit| commit.full_sha == oldest);
        let newest_entry = repo
            .recent_commits
            .iter()
            .find(|commit| commit.full_sha == newest);
        let (subject, sha) = if count == 1 {
            match oldest_entry {
                Some(commit) => (commit.message.clone(), commit.sha.clone()),
                None => (format!("Changes in {oldest}"), oldest.to_string()),
            }
        } else {
            let oldest_sha = oldest_entry
                .map(|commit| commit.sha.clone())
                .unwrap_or_else(|| oldest.chars().take(7).collect());
            let newest_sha = newest_entry
                .map(|commit| commit.sha.clone())
                .unwrap_or_else(|| newest.chars().take(7).collect());
            let oldest_subject = oldest_entry
                .map(|commit| commit.message.clone())
                .unwrap_or_else(|| oldest_sha.clone());
            let newest_subject = newest_entry
                .map(|commit| commit.message.clone())
                .unwrap_or_else(|| newest_sha.clone());
            (
                format!("{count} commits · {newest_subject} … {oldest_subject}"),
                format!("{oldest_sha}..{newest_sha}"),
            )
        };
        Self {
            repo_id: repo.id.clone(),
            sha,
            subject,
            author: String::new(),
            author_email: String::new(),
            time: String::new(),
            files: Vec::new(),
            selected: 0,
            loading: true,
            comparing: false,
            range: true,
            request,
            error: None,
        }
    }

    fn comparison(request: LoadRequest, repo: &Repository, base: &str, other: &str) -> Self {
        Self {
            repo_id: repo.id.clone(),
            sha: format!("{base}\u{2026}{other}"),
            subject: format!("Changes from {base} to {other}"),
            author: String::new(),
            author_email: String::new(),
            time: String::new(),
            files: Vec::new(),
            selected: 0,
            loading: true,
            comparing: true,
            range: false,
            request,
            error: None,
        }
    }
}

/// Apply a finished commit or comparison load only while the view still waits
/// on it.
///
/// Returns whether the result was applied. A view that was closed (or replaced
/// by a newer request) ignores the result, so A's files can never land under
/// B's header.
fn apply_commit_result(
    view: Option<&mut CommitView>,
    request: &LoadRequest,
    result: Result<Vec<crate::model::CommitFile>, String>,
) -> bool {
    let Some(view) = view else {
        return false;
    };
    if view.request != *request {
        return false;
    }
    view.loading = false;
    match result {
        Ok(files) => {
            view.files = files;
            view.selected = 0;
            view.error = None;
        }
        Err(error) => {
            view.files.clear();
            view.error = Some(error);
        }
    }
    true
}

/// The repository whose display alias is being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AliasPrompt {
    pub repo_id: String,
}

/// An in-progress branch action, answered by the inline row in the Branches tab.
///
/// `repo_id` is captured when the prompt opens. Submission always resolves that
/// repository, never the current selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPrompt {
    pub repo_id: String,
    pub kind: BranchPromptKind,
}

/// The branch action a prompt is asking for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchPromptKind {
    /// Create a branch from an existing one.
    Create { base: String },
    /// Create a branch at a commit captured from the history list. The commit
    /// is re-checked on submit because history can be rewritten meanwhile.
    CreateFromCommit { sha: String, short: String },
    /// Rename the current branch.
    Rename { from: String },
    /// Delete a branch after a confirm.
    Delete { name: String },
    /// Retry the delete with `-D` after git refused `-d` because the branch
    /// has unmerged commits. Only reached through the second confirmation.
    ForceDelete { name: String },
}

/// An in-progress tag action, answered by the tag dialog.
///
/// `repo_id` is captured when the prompt opens. Submission always resolves that
/// repository, never the current selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagPrompt {
    pub repo_id: String,
    pub kind: TagPromptKind,
}

/// The tag action a prompt is asking for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TagPromptKind {
    /// Create a tag at `target` (full SHA), or at HEAD when `None`.
    Create { target: Option<String> },
    /// Delete a local tag after a confirm.
    Delete { name: String },
    /// Retry the delete after the tag was found on origin. Deletes the local
    /// ref only; the remote tag stays.
    ForceDelete { name: String },
}

/// The commit author dialog for one repository: what identity the next commit
/// will use, where it comes from, and the repository-local override being
/// edited.
#[derive(Clone)]
pub struct AuthorPrompt {
    pub repo_id: String,
    pub name: FieldState,
    pub email: FieldState,
    pub error: Option<String>,
    /// Loaded from git when the dialog opens; `None` while it is in flight or
    /// when the read failed.
    pub identity: Option<GitIdentity>,
}

/// The branch operation waiting on a dirty-tree decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckoutKind {
    /// Switch to an existing branch.
    Checkout { branch: String },
    /// Create a new branch at `base` (a branch name or commit SHA) and switch.
    CreateBranch {
        name: String,
        base: String,
        base_is_commit: bool,
    },
}

impl CheckoutKind {
    fn target_name(&self) -> &str {
        match self {
            Self::Checkout { branch } => branch,
            Self::CreateBranch { name, .. } => name,
        }
    }
}

/// Uncommitted changes are blocking a switch; the user picks what happens to
/// them. `repo_id` and the target are captured when the prompt opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckoutPrompt {
    pub repo_id: String,
    pub source_branch: String,
    pub kind: CheckoutKind,
    pub choice: DirtyAction,
    pub include_untracked: bool,
    /// Git's refusal when a Bring switch collided with the target, shown in
    /// place so the stash option is clearly the next step.
    pub error: Option<String>,
}

/// What a switch request resolves to before any git call runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CheckoutDecision {
    Direct {
        action: DirtyAction,
        include_untracked: bool,
    },
    Ask,
}

fn repo_has_untracked(repo: &Repository) -> bool {
    repo.uncommitted_files
        .iter()
        .any(|file| file.status == FileChangeStatus::Untracked)
}

/// Decide whether a switch needs the chooser or can use the saved default.
fn plan_checkout(repo: &Repository, default: CheckoutDefault) -> CheckoutDecision {
    if repo.uncommitted_files.is_empty() {
        return CheckoutDecision::Direct {
            action: DirtyAction::Bring,
            include_untracked: false,
        };
    }
    match default.action() {
        Some(action) => CheckoutDecision::Direct {
            action,
            include_untracked: repo_has_untracked(repo),
        },
        None => CheckoutDecision::Ask,
    }
}

/// Whether a failed checkout was Git refusing to overwrite local changes.
fn is_dirty_checkout_error(error: &anyhow::Error) -> bool {
    if let Some(app_error) = error.downcast_ref::<vantage_core::AppError>() {
        if app_error.code == "Dirty" {
            return true;
        }
    }
    let message = error.to_string();
    message.contains("local changes") || message.contains("would be overwritten")
}

/// Human summary of a completed switch/create, including where a stash went.
fn checkout_success_message(
    kind: &CheckoutKind,
    action: DirtyAction,
    source: &str,
    outcome: &CheckoutResult,
) -> String {
    let target = kind.target_name();
    if let Some(stash) = &outcome.stash {
        let verb = match action {
            DirtyAction::Leave => format!("Left changes on {source}"),
            DirtyAction::Stash => format!("Stashed changes from {source}"),
            DirtyAction::Bring => format!("Stashed changes from {source}"),
        };
        let switch = match kind {
            CheckoutKind::Checkout { .. } => format!("checked out {target}"),
            CheckoutKind::CreateBranch { .. } => format!("created and checked out {target}"),
        };
        return format!(
            "{verb} as stash@{{{}}}, then {switch}. Restore them later from Manage stashes.",
            stash.index
        );
    }
    match kind {
        CheckoutKind::CreateBranch { base, .. } => {
            if outcome.carried_changes {
                format!("Created and checked out {target} from {base} with uncommitted changes")
            } else {
                format!("Created {target} from {base}")
            }
        }
        CheckoutKind::Checkout { .. } => {
            if outcome.carried_changes {
                format!("Checked out {target} with uncommitted changes")
            } else {
                format!("Checked out {target}")
            }
        }
    }
}

/// Refuse a prompt whose branch has changed state since the menu opened.
///
/// `branches` is a fresh listing from git for the prompt's repository. Git
/// still has the final say when the write runs; this catches the common case of
/// a branch that was deleted or checked out elsewhere while the dialog was open
/// and gives a message that names the branch.
fn validate_branch_prompt(
    kind: &BranchPromptKind,
    branches: &[vantage_core::state::BranchInfo],
) -> Result<(), String> {
    match kind {
        BranchPromptKind::Create { base } => {
            if branches.iter().any(|branch| branch.name == *base) {
                Ok(())
            } else {
                Err(format!(
                    "Branch '{base}' no longer exists, so nothing was created."
                ))
            }
        }
        BranchPromptKind::CreateFromCommit { .. } => Ok(()),
        BranchPromptKind::Rename { from } => match branches.iter().find(|b| b.name == *from) {
            None => Err(format!(
                "Branch '{from}' no longer exists, so nothing was renamed."
            )),
            Some(branch) if !branch.is_head => Err(format!(
                "'{from}' is no longer the checked-out branch; switch back to it before renaming."
            )),
            Some(_) => Ok(()),
        },
        BranchPromptKind::Delete { name } | BranchPromptKind::ForceDelete { name } => {
            match branches.iter().find(|b| b.name == *name) {
                None => Err(format!(
                    "Branch '{name}' no longer exists, so nothing was deleted."
                )),
                Some(branch) if branch.is_head => Err(format!(
                    "'{name}' is now the checked-out branch; switch to another branch first."
                )),
                Some(_) => Ok(()),
            }
        }
    }
}

/// Refuse a tag prompt whose tag has changed state since the menu opened.
///
/// `tags` is a fresh listing from git for the prompt's repository and `name`
/// the name about to be written. Git still has the final say when the write
/// runs; this catches the common case of a duplicate create or a tag that was
/// deleted elsewhere while the dialog was open.
fn validate_tag_prompt(kind: &TagPromptKind, tags: &[TagInfo], name: &str) -> Result<(), String> {
    match kind {
        TagPromptKind::Create { .. } => {
            if tags.iter().any(|tag| tag.name == name) {
                Err(format!("A tag named '{name}' already exists."))
            } else {
                Ok(())
            }
        }
        TagPromptKind::Delete { name } | TagPromptKind::ForceDelete { name } => {
            if tags.iter().any(|tag| tag.name == *name) {
                Ok(())
            } else {
                Err(format!(
                    "Tag '{name}' no longer exists, so nothing was deleted."
                ))
            }
        }
    }
}

/// The worktree-create dialog, fixed to the repository it was opened from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreePrompt {
    pub repo_id: String,
}

/// Validate the dialog's branch field and turn it into an engine request.
///
/// This only catches what can be checked from the loaded row; git still has the
/// final say when the worktree is created (a branch checked out elsewhere, a
/// remote ref that moved, …).
fn worktree_branch_source(
    mode: WorktreeSourceMode,
    branch: &str,
    local_branches: &[crate::model::BranchInfo],
) -> Result<WorktreeBranchSource, String> {
    let branch = branch.trim();
    if branch.is_empty() {
        return Err("Type a branch name first.".to_string());
    }
    match mode {
        WorktreeSourceMode::New => {
            vantage_core::state::validate_branch_name(branch)?;
            Ok(WorktreeBranchSource::NewBranch {
                name: branch.to_string(),
                start_point: None,
            })
        }
        WorktreeSourceMode::Local => {
            if !local_branches.iter().any(|known| known.name == branch) {
                return Err(format!(
                    "No local branch named '{branch}'. Pick one from the Branches tab, or use New branch."
                ));
            }
            Ok(WorktreeBranchSource::ExistingBranch {
                name: branch.to_string(),
            })
        }
        WorktreeSourceMode::Remote => {
            if !branch.contains('/') {
                return Err(
                    "Type the remote-tracking branch as git names it, e.g. origin/feature."
                        .to_string(),
                );
            }
            Ok(WorktreeBranchSource::RemoteBranch {
                remote_ref: branch.to_string(),
                local_name: None,
            })
        }
    }
}

/// Whether a backend failure is the engine's typed "worktree is dirty"
/// refusal, which the UI answers with a force confirmation.
fn is_dirty_error(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<vantage_core::AppError>()
        .is_some_and(|error| error.code == "Dirty")
}

/// The forced-removal confirmation for a dirty worktree, or `None` when the
/// failure is something else (a locked checkout, a vanished folder, …).
fn force_remove_worktree_prompt(
    error: &anyhow::Error,
    repo_id: &str,
    path: &str,
) -> Option<ConfirmPrompt> {
    if !is_dirty_error(error) {
        return None;
    }
    Some(ConfirmPrompt {
        title: "Remove a worktree with uncommitted changes?".to_string(),
        body: format!(
            "{error}\n\nThe folder and every uncommitted file in it are deleted. \
             This cannot be undone."
        ),
        label: "Force remove",
        action: ConfirmAction::RemoveWorktree {
            repo_id: repo_id.to_string(),
            path: path.to_string(),
            force: true,
        },
    })
}

/// A right-click menu, anchored at the pointer.
#[derive(Clone, Debug)]
pub enum ContextMenu {
    /// Actions for one repository row.
    Repo {
        repo_id: String,
        name: String,
        uncommitted: usize,
        stashes: usize,
        /// Opened from the Changes header: stash/discard belong there; the
        /// repository menu itself only carries repository actions.
        with_changes: bool,
        /// Opened from the inspector header, which adds the panel-close row.
        from_inspector: bool,
        x: f32,
        y: f32,
    },
    /// Actions for one changed file.
    File {
        repo_id: String,
        path: String,
        /// An alternate editor is configured, so its one-off action applies.
        has_alternate: bool,
        x: f32,
        y: f32,
    },
    /// Actions for one branch.
    Branch {
        repo_id: String,
        name: String,
        is_current: bool,
        is_default: bool,
        x: f32,
        y: f32,
    },
    /// Picker listing the local branches a card can switch to.
    Branches {
        repo_id: String,
        branches: Vec<crate::model::BranchInfo>,
        x: f32,
        y: f32,
    },
    /// Actions for one commit.
    Commit {
        repo_id: String,
        /// Full SHA the actions target; the row only displays `short`.
        sha: String,
        short: String,
        /// The full object name, the only safe target for a new tag.
        full_sha: String,
        subject: String,
        /// The original description, carried so amend does not delete it.
        body: String,
        /// The tip commit is the only one that can be amended.
        can_amend: bool,
        /// The tip can be undone only while it has not been pushed.
        can_undo: bool,
        /// At least one newer commit exists to squash into this one.
        can_squash: bool,
        /// A newer commit exists to swap with.
        can_move_up: bool,
        /// This commit has a parent to swap with.
        can_move_down: bool,
        x: f32,
        y: f32,
    },
    /// Actions for one tag.
    Tag {
        repo_id: String,
        name: String,
        /// Push rows are hidden when there is no origin to push to.
        has_remote: bool,
        x: f32,
        y: f32,
    },
}

/// One row of a context menu: its label, the typed action a click runs, and
/// whether the row is styled as destructive.
type ContextMenuRow = (&'static str, ContextAction, bool);

impl ContextMenu {
    /// The rows this menu shows, in display order.
    ///
    /// Labels and destructive styling are derived from the action, so they
    /// cannot drift from what a click actually does.
    fn rows(&self) -> Vec<ContextMenuRow> {
        let actions: Vec<ContextAction> = match self {
            Self::File {
                repo_id,
                path,
                has_alternate,
                ..
            } => {
                let mut actions = vec![ContextAction::OpenFileInEditor {
                    repo_id: repo_id.clone(),
                    path: path.clone(),
                }];
                if *has_alternate {
                    actions.push(ContextAction::OpenFileInAlternateEditor {
                        repo_id: repo_id.clone(),
                        path: path.clone(),
                    });
                }
                actions.push(ContextAction::IgnoreFile {
                    repo_id: repo_id.clone(),
                    path: path.clone(),
                });
                actions.push(ContextAction::DiscardFile {
                    repo_id: repo_id.clone(),
                    path: path.clone(),
                });
                actions
            }
            Self::Repo {
                repo_id,
                uncommitted,
                stashes,
                with_changes,
                from_inspector,
                ..
            } => {
                // One menu, one subject: the working tree where it was opened
                // from the Changes header, the repository elsewhere.
                let mut actions = Vec::new();
                if *with_changes {
                    if *uncommitted > 0 {
                        actions.push(ContextAction::StashAll {
                            repo_id: repo_id.clone(),
                        });
                    }
                    if *stashes > 0 {
                        actions.push(ContextAction::RestoreStash {
                            repo_id: repo_id.clone(),
                        });
                    }
                    if *uncommitted > 0 {
                        actions.push(ContextAction::DiscardRepo {
                            repo_id: repo_id.clone(),
                        });
                    }
                    actions.push(ContextAction::RecoverChanges {
                        repo_id: repo_id.clone(),
                    });
                } else {
                    actions.push(ContextAction::UpdateFromDefault {
                        repo_id: repo_id.clone(),
                    });
                    actions.push(ContextAction::UpdateSubmodules {
                        repo_id: repo_id.clone(),
                    });
                    if *stashes > 0 {
                        actions.push(ContextAction::ManageStashes {
                            repo_id: repo_id.clone(),
                        });
                    }
                    actions.push(ContextAction::RecoverChanges {
                        repo_id: repo_id.clone(),
                    });
                    actions.push(ContextAction::ViewOnGitHub {
                        repo_id: repo_id.clone(),
                    });
                    actions.push(ContextAction::RemoveFromList {
                        repo_id: repo_id.clone(),
                    });
                    actions.push(ContextAction::RevealInFinder {
                        repo_id: repo_id.clone(),
                    });
                    actions.push(ContextAction::OpenInTerminal {
                        repo_id: repo_id.clone(),
                    });
                    actions.push(ContextAction::OpenInEditor {
                        repo_id: repo_id.clone(),
                    });
                }
                // Renaming is a workspace action, so it stays available from
                // the working-tree menu too.
                actions.push(ContextAction::RenameRepo {
                    repo_id: repo_id.clone(),
                });
                if *from_inspector {
                    actions.push(ContextAction::CloseDetailsPanel {
                        repo_id: repo_id.clone(),
                    });
                }
                actions
            }
            Self::Branches {
                repo_id, branches, ..
            } => branches
                .iter()
                .filter(|branch| !branch.is_current)
                .map(|branch| ContextAction::SwitchToBranch {
                    repo_id: repo_id.clone(),
                    branch: branch.name.clone(),
                })
                .collect(),
            Self::Branch {
                repo_id,
                name,
                is_current,
                is_default,
                ..
            } => {
                let mut actions = Vec::new();
                if !*is_current {
                    actions.push(ContextAction::CheckoutBranch {
                        repo_id: repo_id.clone(),
                        branch: name.clone(),
                    });
                    actions.push(ContextAction::MergeBranch {
                        repo_id: repo_id.clone(),
                        branch: name.clone(),
                    });
                    actions.push(ContextAction::RebaseCurrentOnto {
                        repo_id: repo_id.clone(),
                        branch: name.clone(),
                    });
                    actions.push(ContextAction::SquashMergeBranch {
                        repo_id: repo_id.clone(),
                        branch: name.clone(),
                    });
                    actions.push(ContextAction::CompareWithCurrent {
                        repo_id: repo_id.clone(),
                        branch: name.clone(),
                    });
                }
                actions.push(ContextAction::NewBranchFrom {
                    repo_id: repo_id.clone(),
                    base: name.clone(),
                });
                if *is_current {
                    actions.push(ContextAction::RenameCurrentBranch {
                        repo_id: repo_id.clone(),
                        from: name.clone(),
                    });
                }
                if !*is_current && !*is_default {
                    actions.push(ContextAction::DeleteBranch {
                        repo_id: repo_id.clone(),
                        name: name.clone(),
                    });
                }
                actions
            }
            Self::Commit {
                repo_id,
                sha,
                short,
                full_sha,
                subject,
                body,
                can_amend,
                can_undo,
                can_squash,
                can_move_up,
                can_move_down,
                ..
            } => {
                // Safest first: undo and amend only ever touch the tip, and
                // only while it is still local; checkout and branch-from work
                // on any commit; the history-rewriting rows come last.
                let mut actions = Vec::new();
                if *can_undo {
                    actions.push(ContextAction::UndoCommit {
                        repo_id: repo_id.clone(),
                    });
                }
                if *can_amend {
                    actions.push(ContextAction::AmendCommit {
                        repo_id: repo_id.clone(),
                        subject: subject.clone(),
                        body: body.clone(),
                    });
                }
                actions.push(ContextAction::CheckoutCommit {
                    repo_id: repo_id.clone(),
                    sha: sha.clone(),
                });
                actions.push(ContextAction::CreateBranchFromCommit {
                    repo_id: repo_id.clone(),
                    sha: sha.clone(),
                });
                actions.push(ContextAction::CherryPickCommit {
                    repo_id: repo_id.clone(),
                    sha: short.clone(),
                });
                actions.push(ContextAction::RevertCommit {
                    repo_id: repo_id.clone(),
                    sha: sha.clone(),
                });
                actions.push(ContextAction::ResetBranchHere {
                    repo_id: repo_id.clone(),
                    sha: sha.clone(),
                });
                actions.push(ContextAction::CreateTag {
                    repo_id: repo_id.clone(),
                    target: Some(full_sha.clone()),
                });
                if *can_squash {
                    actions.push(ContextAction::SquashCommits {
                        repo_id: repo_id.clone(),
                        sha: short.clone(),
                    });
                }
                if *can_move_up {
                    actions.push(ContextAction::MoveCommitUp {
                        repo_id: repo_id.clone(),
                        sha: short.clone(),
                    });
                }
                if *can_move_down {
                    actions.push(ContextAction::MoveCommitDown {
                        repo_id: repo_id.clone(),
                        sha: short.clone(),
                    });
                }
                actions
            }
            Self::Tag {
                repo_id,
                name,
                has_remote,
                ..
            } => {
                let mut actions = Vec::new();
                if *has_remote {
                    actions.push(ContextAction::PushTag {
                        repo_id: repo_id.clone(),
                        name: name.clone(),
                    });
                }
                actions.push(ContextAction::DeleteTag {
                    repo_id: repo_id.clone(),
                    name: name.clone(),
                });
                actions
            }
        };

        actions
            .into_iter()
            .map(|action| {
                let label = action.label();
                let destructive = action.is_destructive();
                (label, action, destructive)
            })
            .collect()
    }
}

/// An action a context-menu row performs, with the subject it was opened for.
///
/// Dispatching on this value instead of the row's English label means renaming
/// a label can never silently disable an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContextAction {
    OpenFileInEditor {
        repo_id: String,
        path: String,
    },
    OpenFileInAlternateEditor {
        repo_id: String,
        path: String,
    },
    RenameRepo {
        repo_id: String,
    },
    IgnoreFile {
        repo_id: String,
        path: String,
    },
    DiscardFile {
        repo_id: String,
        path: String,
    },
    StashAll {
        repo_id: String,
    },
    RestoreStash {
        repo_id: String,
    },
    DiscardRepo {
        repo_id: String,
    },
    UpdateFromDefault {
        repo_id: String,
    },
    UpdateSubmodules {
        repo_id: String,
    },
    ManageStashes {
        repo_id: String,
    },
    RecoverChanges {
        repo_id: String,
    },
    ViewOnGitHub {
        repo_id: String,
    },
    RemoveFromList {
        repo_id: String,
    },
    RevealInFinder {
        repo_id: String,
    },
    OpenInTerminal {
        repo_id: String,
    },
    OpenInEditor {
        repo_id: String,
    },
    CloseDetailsPanel {
        repo_id: String,
    },
    CheckoutBranch {
        repo_id: String,
        branch: String,
    },
    SwitchToBranch {
        repo_id: String,
        branch: String,
    },
    MergeBranch {
        repo_id: String,
        branch: String,
    },
    RebaseCurrentOnto {
        repo_id: String,
        branch: String,
    },
    SquashMergeBranch {
        repo_id: String,
        branch: String,
    },
    CompareWithCurrent {
        repo_id: String,
        branch: String,
    },
    NewBranchFrom {
        repo_id: String,
        base: String,
    },
    RenameCurrentBranch {
        repo_id: String,
        from: String,
    },
    DeleteBranch {
        repo_id: String,
        name: String,
    },
    AmendCommit {
        repo_id: String,
        subject: String,
        body: String,
    },
    CheckoutCommit {
        repo_id: String,
        sha: String,
    },
    CreateBranchFromCommit {
        repo_id: String,
        sha: String,
    },
    UndoCommit {
        repo_id: String,
    },
    CherryPickCommit {
        repo_id: String,
        sha: String,
    },
    RevertCommit {
        repo_id: String,
        sha: String,
    },
    ResetBranchHere {
        repo_id: String,
        sha: String,
    },
    CreateTag {
        repo_id: String,
        /// Full SHA of the commit to tag; `None` tags HEAD.
        target: Option<String>,
    },
    PushTag {
        repo_id: String,
        name: String,
    },
    DeleteTag {
        repo_id: String,
        name: String,
    },
    SquashCommits {
        repo_id: String,
        sha: String,
    },
    MoveCommitUp {
        repo_id: String,
        sha: String,
    },
    MoveCommitDown {
        repo_id: String,
        sha: String,
    },
}

impl ContextAction {
    /// The row text this action shows.
    fn label(&self) -> &'static str {
        match self {
            Self::OpenFileInEditor { .. } => "Open in editor",
            Self::OpenFileInAlternateEditor { .. } => "Open in alternate editor",
            Self::RenameRepo { .. } => "Rename repository…",
            Self::IgnoreFile { .. } => "Add to .gitignore",
            Self::DiscardFile { .. } => "Discard changes",
            Self::StashAll { .. } => "Stash all changes",
            Self::RestoreStash { .. } => "Restore latest stash",
            Self::DiscardRepo { .. } => "Discard all changes",
            Self::UpdateFromDefault { .. } => "Update from default branch",
            Self::UpdateSubmodules { .. } => "Update submodules",
            Self::ManageStashes { .. } => "Manage stashes…",
            Self::RecoverChanges { .. } => "Recover changes…",
            Self::ViewOnGitHub { .. } => "View on GitHub",
            Self::RemoveFromList { .. } => "Remove from list",
            Self::RevealInFinder { .. } => "Reveal in Finder",
            Self::OpenInTerminal { .. } => "Open in Terminal",
            Self::OpenInEditor { .. } => "Open in editor",
            Self::CloseDetailsPanel { .. } => "Close details panel",
            Self::CheckoutBranch { .. } => "Checkout branch",
            Self::SwitchToBranch { .. } => "Switch branch",
            Self::MergeBranch { .. } => "Merge into current branch",
            Self::RebaseCurrentOnto { .. } => "Rebase current onto this",
            Self::SquashMergeBranch { .. } => "Squash merge into current",
            Self::CompareWithCurrent { .. } => "Compare with current",
            Self::NewBranchFrom { .. } => "New branch from this branch",
            Self::RenameCurrentBranch { .. } => "Rename current branch",
            Self::DeleteBranch { .. } => "Delete branch",
            Self::AmendCommit { .. } => "Amend commit",
            Self::CheckoutCommit { .. } => "Checkout commit",
            Self::CreateBranchFromCommit { .. } => "Create branch from commit",
            Self::UndoCommit { .. } => "Undo last commit",
            Self::CherryPickCommit { .. } => "Cherry-pick…",
            Self::RevertCommit { .. } => "Revert commit",
            Self::ResetBranchHere { .. } => "Reset branch here",
            Self::CreateTag { .. } => "Create tag here…",
            Self::PushTag { .. } => "Push tag",
            Self::DeleteTag { .. } => "Delete tag",
            Self::SquashCommits { .. } => "Squash commits up to here",
            Self::MoveCommitUp { .. } => "Move commit up",
            Self::MoveCommitDown { .. } => "Move commit down",
        }
    }

    fn is_destructive(&self) -> bool {
        matches!(
            self,
            Self::DiscardFile { .. }
                | Self::DiscardRepo { .. }
                | Self::RemoveFromList { .. }
                | Self::DeleteBranch { .. }
                | Self::ResetBranchHere { .. }
                | Self::DeleteTag { .. }
                | Self::SquashCommits { .. }
                | Self::MoveCommitUp { .. }
                | Self::MoveCommitDown { .. }
        )
    }

    #[cfg(test)]
    fn repo_id(&self) -> &str {
        match self {
            Self::OpenFileInEditor { repo_id, .. }
            | Self::OpenFileInAlternateEditor { repo_id, .. }
            | Self::RenameRepo { repo_id }
            | Self::IgnoreFile { repo_id, .. }
            | Self::DiscardFile { repo_id, .. }
            | Self::StashAll { repo_id }
            | Self::RestoreStash { repo_id }
            | Self::DiscardRepo { repo_id }
            | Self::UpdateFromDefault { repo_id }
            | Self::UpdateSubmodules { repo_id }
            | Self::ManageStashes { repo_id }
            | Self::RecoverChanges { repo_id }
            | Self::ViewOnGitHub { repo_id }
            | Self::RemoveFromList { repo_id }
            | Self::RevealInFinder { repo_id }
            | Self::OpenInTerminal { repo_id }
            | Self::OpenInEditor { repo_id }
            | Self::CloseDetailsPanel { repo_id }
            | Self::CheckoutBranch { repo_id, .. }
            | Self::SwitchToBranch { repo_id, .. }
            | Self::MergeBranch { repo_id, .. }
            | Self::RebaseCurrentOnto { repo_id, .. }
            | Self::SquashMergeBranch { repo_id, .. }
            | Self::CompareWithCurrent { repo_id, .. }
            | Self::NewBranchFrom { repo_id, .. }
            | Self::RenameCurrentBranch { repo_id, .. }
            | Self::DeleteBranch { repo_id, .. }
            | Self::AmendCommit { repo_id, .. }
            | Self::CheckoutCommit { repo_id, .. }
            | Self::CreateBranchFromCommit { repo_id, .. }
            | Self::UndoCommit { repo_id }
            | Self::CherryPickCommit { repo_id, .. }
            | Self::RevertCommit { repo_id, .. }
            | Self::ResetBranchHere { repo_id, .. }
            | Self::CreateTag { repo_id, .. }
            | Self::PushTag { repo_id, .. }
            | Self::DeleteTag { repo_id, .. }
            | Self::SquashCommits { repo_id, .. }
            | Self::MoveCommitUp { repo_id, .. }
            | Self::MoveCommitDown { repo_id, .. } => repo_id,
        }
    }
}

/// Which slice of the list the summary strip is showing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryFilter {
    All,
    Uncommitted,
    Unpushed,
    Clean,
    /// Everything that is not fully clean and in sync.
    // These three are no longer set from the overview (its status chips were
    // removed), but the filter model and `filtered_repos` still understand
    // them, so they stay reachable from state.
    #[allow(dead_code)]
    NeedsAction,
    /// Repositories with commits to pull.
    #[allow(dead_code)]
    Behind,
    /// Repositories with local commits to push.
    #[allow(dead_code)]
    Ahead,
}

impl SummaryFilter {
    /// Pills in the legacy summary strip, in rendering order; also the order
    /// their focus handles are stored.
    pub const ALL: [Self; 4] = [Self::All, Self::Uncommitted, Self::Unpushed, Self::Clean];

    /// Position in the legacy summary strip, if this filter has a pill there.
    /// The overview-only filters have no pill there.
    fn index(self) -> Option<usize> {
        match self {
            Self::All => Some(0),
            Self::Uncommitted => Some(1),
            Self::Unpushed => Some(2),
            Self::Clean => Some(3),
            Self::NeedsAction | Self::Behind | Self::Ahead => None,
        }
    }
}

/// Repository counts shown above the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RepoSummary {
    pub total: usize,
    pub uncommitted: usize,
    pub unpushed: usize,
    pub clean: usize,
}

/// What the detail pane offers to undo, if anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UndoOffer {
    /// Commit subject the strip shows.
    pub summary: String,
    /// True when this session made the commit, so the strip can say "just now".
    pub just_now: bool,
    /// Local commits that never reached the remote, for the strip's count.
    pub unpushed: u32,
}

/// The implicit bucket for repositories with no group assignment. It is
/// always offered by group selectors, but only stored as a group when it
/// already exists in the configured list.
pub(crate) const UNGROUPED_GROUP: &str = "Ungrouped";

/// Options for a group selector: every configured group plus "Ungrouped",
/// which must be reachable even when an older state never stored it.
pub(crate) fn group_choices(groups: &[String]) -> Vec<String> {
    let mut choices = groups.to_vec();
    if !choices.iter().any(|group| group == UNGROUPED_GROUP) {
        choices.push(UNGROUPED_GROUP.to_string());
    }
    choices
}

/// Group choices that also keep the repository's current group selectable,
/// even when it is missing from the configured list.
pub(crate) fn group_choices_including(groups: &[String], current: &str) -> Vec<String> {
    let mut choices = group_choices(groups);
    if !choices.iter().any(|group| group == current) {
        choices.push(current.to_string());
    }
    choices
}

/// Group a newly added repository starts in. While the user is filtering a
/// specific group, adding into it is the expected default; from "All" there
/// is no such context, so a new repository stays Ungrouped instead of
/// silently joining the first group in the list.
fn default_group_for_new_repo(active_group: &str) -> String {
    if active_group == "All" {
        UNGROUPED_GROUP.to_string()
    } else {
        active_group.to_string()
    }
}

/// Add a user-created group to the configured list. "Ungrouped" is derived
/// from a missing assignment, so a move to it must not create a stored group.
fn add_group_if_missing(groups: &mut Vec<String>, group: &str) {
    if group == UNGROUPED_GROUP {
        return;
    }
    if !groups.iter().any(|existing| existing == group) {
        groups.push(group.to_string());
    }
}

/// Recompute persisted assignments from the rows the engine knows about.
/// "Ungrouped" means no assignment, so it is removed rather than written.
fn sync_assignments(
    repos: &[Repository],
    known: &HashSet<String>,
    assignments: &mut std::collections::BTreeMap<String, String>,
) {
    for repo in repos {
        if !known.contains(&repo.id) {
            continue;
        }
        if repo.workspace == UNGROUPED_GROUP {
            assignments.remove(&repo.id);
        } else {
            assignments.insert(repo.id.clone(), repo.workspace.clone());
        }
    }
}

/// Sort key for "attention first": a conflict, then unpushed work, then
/// uncommitted changes, then anything behind its remote, then the quiet ones.
/// Lower ranks sort first; the second element keeps the newest first within a
/// rank.
fn attention_rank(repo: &Repository) -> (u8, i64) {
    let rank = if repo.sync_state == RepoSyncState::Conflict {
        0
    } else if repo.ahead_count > 0 {
        1
    } else if !repo.uncommitted_files.is_empty() {
        2
    } else if repo.behind_count > 0 {
        3
    } else {
        4
    };
    (rank, repo.last_activity_minutes)
}

/// Sort key for "Recent": minutes since the repository was last opened, or
/// its commit activity for one that was never opened. Lower is more recent.
pub(crate) fn recent_key(repo: &Repository) -> (i64, i64) {
    // A repository with no commits has no useful activity age; it belongs at
    // the end instead of pretending to be brand new.
    let activity = if repo.last_activity_label == "no commits" {
        i64::MAX
    } else {
        repo.last_activity_minutes
    };
    (repo.last_opened_minutes.unwrap_or(activity), activity)
}

/// A repository with nothing to look at: no changes, nothing unpushed, not
/// behind, no conflict.
fn repo_is_clean(repo: &Repository) -> bool {
    repo.uncommitted_files.is_empty()
        && repo.ahead_count <= 0
        && repo.behind_count <= 0
        && repo.sync_state != RepoSyncState::Conflict
}

/// Case-insensitive match for the inventory search. `query` is already
/// lowercased. Name, path and group all count: the group is the closest thing
/// a repository has to a tag.
fn repo_matches_search(repo: &Repository, query: &str) -> bool {
    repo.name.to_lowercase().contains(query)
        || repo.local_path.to_lowercase().contains(query)
        || repo.workspace.to_lowercase().contains(query)
}

/// Resolve which files a commit includes: the user's tick wins over the flag the
/// last scan reported, so a rescan landing between a tick and the commit cannot
/// drop that file from the commit.
fn ticked_paths(
    overrides: Option<&std::collections::HashMap<String, bool>>,
    repo: &Repository,
) -> Vec<String> {
    repo.uncommitted_files
        .iter()
        .filter(|file| {
            overrides
                .and_then(|chosen| chosen.get(&file.path))
                .copied()
                .unwrap_or(file.staged)
        })
        .map(|file| file.path.clone())
        .collect()
}

/// A normal commit needs at least one ticked path unless the composer opted
/// into an empty commit; an amend can rewrite only the message, so it is valid
/// on a clean tree.
fn commit_needs_selected_paths(amending: bool, allow_empty: bool) -> bool {
    !amending && !allow_empty
}

/// Refuse a squash range from the row model, before opening the dialog.
///
/// The engine repeats every check under the repository lock; this only avoids
/// showing a dialog for a range git would immediately reject.
fn squash_refusal(repo: &Repository, range: &[CommitEntry]) -> Option<String> {
    if range.len() < 2 {
        return Some("Select at least two commits to squash.".to_string());
    }
    if !repo.uncommitted_files.is_empty() {
        let count = repo.uncommitted_files.len();
        let noun = if count == 1 { "change" } else { "changes" };
        return Some(format!(
            "Cannot squash commits: {count} uncommitted {noun} in the working tree. \
             Commit or discard them first."
        ));
    }
    if let Some(merge) = range.iter().find(|commit| commit.is_merge) {
        return Some(format!(
            "Cannot squash a range that includes merge commit {}.",
            merge.sha
        ));
    }
    if let Some(oldest) = range.last() {
        if !oldest.has_parent {
            return Some(
                "The range includes the initial commit; squashing it is not supported.".to_string(),
            );
        }
    }
    if let Some(pushed) = range.iter().find(|commit| commit_pushed(repo, commit)) {
        return Some(format!(
            "Commit {} is already on the remote. Squashing published history is not allowed; \
             revert it instead.",
            pushed.sha
        ));
    }
    None
}

/// The prepared, editable squash message: newest commit's subject as the
/// summary, plus an oldest-to-newest list of the squashed commits as body.
fn squash_message_prefill(range: &[CommitEntry]) -> (String, String) {
    let summary = range
        .first()
        .map(|commit| commit.message.clone())
        .unwrap_or_default();
    let mut body = String::from("Squashed commits:");
    for commit in range.iter().rev() {
        body.push_str(&format!("\n- {} {}", commit.sha, commit.message));
    }
    (summary, body)
}

/// Whether a row is known to be reachable from a remote branch.
fn commit_pushed(repo: &Repository, commit: &CommitEntry) -> bool {
    repo.has_remote && !repo.commit_is_local_only(commit)
}

/// Which history-rewrite actions a commit row offers in its context menu,
/// derived from its position in the loaded newest-first history.
pub(crate) fn commit_menu_flags(repo: &Repository, index: usize) -> (bool, bool, bool) {
    let Some(commit) = repo.recent_commits.get(index) else {
        return (false, false, false);
    };
    let no_merge_upto = |end: usize| {
        !repo
            .recent_commits
            .iter()
            .take(end + 1)
            .any(|entry| entry.is_merge)
    };
    let can_squash = index > 0 && commit.has_parent && no_merge_upto(index);
    let can_move_up = index > 0 && commit.has_parent && no_merge_upto(index);
    let can_move_down = commit.has_parent
        && no_merge_upto(index)
        && repo
            .recent_commits
            .get(index + 1)
            .is_none_or(|neighbor| !neighbor.is_merge && neighbor.has_parent);
    (can_squash, can_move_up, can_move_down)
}

/// Refuse a reorder from the row model, before opening the confirmation.
fn move_refusal(repo: &Repository, index: usize, up: bool) -> Option<String> {
    let Some(commit) = repo.recent_commits.get(index) else {
        return Some("The commit is no longer in the recent history.".to_string());
    };
    if !repo.uncommitted_files.is_empty() {
        let count = repo.uncommitted_files.len();
        let noun = if count == 1 { "change" } else { "changes" };
        return Some(format!(
            "Cannot reorder commits: {count} uncommitted {noun} in the working tree. \
             Commit or discard them first."
        ));
    }
    if commit.is_merge {
        return Some(format!("Cannot reorder merge commit {}.", commit.sha));
    }
    if up {
        if index == 0 {
            return Some("The newest commit is already at the top and cannot move up.".to_string());
        }
        if !commit.has_parent {
            return Some("The initial commit cannot be moved up.".to_string());
        }
        let neighbor = &repo.recent_commits[index - 1];
        if neighbor.is_merge {
            return Some(format!(
                "Cannot move a commit across merge commit {}.",
                neighbor.sha
            ));
        }
        if let Some(merge) = repo
            .recent_commits
            .iter()
            .take(index + 1)
            .find(|entry| entry.is_merge)
        {
            return Some(format!(
                "Cannot reorder commits while merge commit {} is in the rewritten history.",
                merge.sha
            ));
        }
        for involved in [commit, neighbor] {
            if commit_pushed(repo, involved) {
                return Some(format!(
                    "Commit {} is already on the remote. Reordering published history is not \
                     allowed; revert it instead.",
                    involved.sha
                ));
            }
        }
        None
    } else {
        if !commit.has_parent {
            return Some("The initial commit cannot be moved down.".to_string());
        }
        let rewrite_end = if repo.recent_commits.get(index + 1).is_some() {
            index + 1
        } else {
            index
        };
        if let Some(merge) = repo
            .recent_commits
            .iter()
            .take(rewrite_end + 1)
            .find(|entry| entry.is_merge)
        {
            return Some(format!(
                "Cannot reorder commits while merge commit {} is in the rewritten history.",
                merge.sha
            ));
        }
        if let Some(neighbor) = repo.recent_commits.get(index + 1) {
            if neighbor.is_merge {
                return Some(format!(
                    "Cannot move a commit across merge commit {}.",
                    neighbor.sha
                ));
            }
            if !neighbor.has_parent {
                return Some("A commit cannot be moved below the initial commit.".to_string());
            }
            if commit_pushed(repo, neighbor) {
                return Some(format!(
                    "Commit {} is already on the remote. Reordering published history is not \
                     allowed; revert it instead.",
                    neighbor.sha
                ));
            }
        }
        if commit_pushed(repo, commit) {
            return Some(format!(
                "Commit {} is already on the remote. Reordering published history is not \
                 allowed; revert it instead.",
                commit.sha
            ));
        }
        None
    }
}

/// What the reorder confirmation tells the user before rewriting history.
fn move_confirmation_body(short: &str, up: bool) -> String {
    let direction = if up {
        "one place up (newer)"
    } else {
        "one place down (older)"
    };
    format!(
        "Moves {short} {direction} by swapping it with its neighboring commit. This rewrites \
         local history: pushed commits, merge commits and a dirty working tree are refused, \
         and a backup ref of the current tip is kept first."
    )
}

/// The contract shown before a reset: the branch and the tracked working tree
/// move to the selected commit, which is a hard reset.
/// Bound hook output inside the bypass confirmation. The full output stays in
/// the error toast and its Details dialog.
fn prompt_output(output: &str) -> String {
    const MAX_CHARS: usize = 1400;
    if output.chars().count() <= MAX_CHARS {
        return output.to_string();
    }
    let mut preview: String = output.chars().take(MAX_CHARS).collect();
    preview.push_str("\n… (full output is in the error toast's Details)");
    preview
}

fn reset_confirmation_body(sha: &str) -> String {
    format!(
        "The branch tip and tracked files move to {sha}. A clean working tree is required: \
         uncommitted and untracked changes are refused, never discarded. A backup ref of the \
         current tip is kept first."
    )
}

/// Why a reset cannot start, from the files the last scan reported. A clean
/// tree has no refusal; the reset itself re-checks under the repository lock.
fn reset_refusal(repo: &Repository) -> Option<String> {
    let count = repo.uncommitted_files.len();
    if count == 0 {
        return None;
    }
    let noun = if count == 1 { "change" } else { "changes" };
    let first = &repo.uncommitted_files[0].path;
    Some(format!(
        "Cannot reset {}: {count} uncommitted {noun} in the working tree (first: {first}). \
         Commit or discard them first.",
        repo.current_branch
    ))
}

/// What Continue will actually make git do, per operation.
fn continue_operation_body(kind: OperationKind) -> String {
    let body = match kind {
        OperationKind::Merge => {
            "Git records the merge commit with everything currently staged. The message git \
             prepared is kept."
        }
        OperationKind::Rebase => {
            "Git continues replaying the remaining commits on top of the new base. An empty \
             commit stops the rebase with git's own message; resolve or skip it as git asks."
        }
        OperationKind::CherryPick => {
            "Git continues the cherry-pick with the staged resolution and records the commit."
        }
        OperationKind::Revert => {
            "Git continues the revert with the staged resolution and records the revert commit."
        }
        OperationKind::Am => "Git continues applying the patch series from the staged resolution.",
    };
    format!("{body} Unstaged edits are left alone; git reports anything it cannot continue with.")
}

/// What Abort discards, per operation.
fn abort_operation_body(kind: OperationKind) -> String {
    let origin = match kind {
        OperationKind::Merge => "the commit the merge started from",
        OperationKind::Rebase => "the branch that was being rebased",
        OperationKind::CherryPick => "the commit the cherry-pick started from",
        OperationKind::Revert => "the commit the revert started from",
        OperationKind::Am => "the branch the patch series started on",
    };
    format!(
        "Every resolution made so far is discarded and the working tree returns to {origin}. \
         Staged and unstaged edits made while resolving are lost."
    )
}

/// Small bordered action inside a conflict row.
fn conflict_action(theme: &Theme, id: String, label: &'static str) -> gpui::Stateful<gpui::Div> {
    let t = theme.repoglance;
    div()
        .id(gpui::SharedString::from(id))
        .flex()
        .items_center()
        .justify_center()
        .h(px(crate::ui::HIT_TARGET_MIN))
        .px(px(10.0))
        .rounded(px(OVERLAY_ROW_RADIUS))
        .border_1()
        .border_color(t.line)
        .bg(t.tile)
        .cursor_pointer()
        .text_size(px(12.0))
        .font_weight(W_MEDIUM)
        .text_color(t.text2)
        .hover(move |s| s.bg(t.hover))
        .child(label)
}

/// The commit an Undo would reset, given the row's state and this session's
/// last commit.
///
/// The offer exists whenever the branch has commits the remote does not, which
/// is exactly when a soft reset is safe to offer. The session record widens it
/// by one rescan: right after committing, the row still shows the commit we
/// replaced, so without it the strip would appear a beat late.
fn undo_offer(record: Option<&LastCommit>, repo: &Repository) -> Option<UndoOffer> {
    // Undo soft-resets the tip onto its parent: a detached HEAD has no branch
    // tip to move.
    if repo.is_detached {
        return None;
    }
    let tip = repo.recent_commits.first()?;

    if let Some(record) = record {
        if record.repo_id == repo.id {
            // Our commit, before the row list caught up with it. The row still
            // shows the commit we replaced, which is exactly the parent undo
            // resets to, so this is safe even when that parent is the root.
            if record.previous_tip.as_deref() == Some(tip.sha.as_str()) {
                return Some(UndoOffer {
                    summary: record.summary.clone(),
                    just_now: true,
                    unpushed: repo.ahead_count.max(1) as u32,
                });
            }
            // The row caught up with our commit; the root commit has no parent.
            if record.short == tip.sha && repo.recent_commits.len() >= 2 {
                return Some(UndoOffer {
                    summary: tip.message.clone(),
                    just_now: true,
                    unpushed: repo.ahead_count.max(1) as u32,
                });
            }
        }
    }

    // Any other commit that is still local — including one made before this
    // session, or from a terminal. The tip needs a parent to reset to.
    if repo.recent_commits.len() < 2 {
        return None;
    }
    (repo.ahead_count > 0).then(|| UndoOffer {
        summary: tip.message.clone(),
        just_now: false,
        unpushed: repo.ahead_count as u32,
    })
}

/// Relative fetch age in the overview's words: "just now", "1 minute ago",
/// "3 hours ago", "2 days ago".
pub(crate) fn relative_fetch_age(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    match minutes {
        0 => "just now".to_string(),
        1..=59 => ago(minutes, "minute"),
        60..=1_439 => ago(minutes / 60, "hour"),
        _ => ago(minutes / 1_440, "day"),
    }
}

fn ago(count: u64, noun: &str) -> String {
    if count == 1 {
        format!("1 {noun} ago")
    } else {
        format!("{count} {noun}s ago")
    }
}

/// Run a platform launch command and flatten both detection and spawn errors
/// into a message the UI can show.
fn spawn_external(
    command: Result<vantage_core::detect::LaunchCommand, vantage_core::detect::LaunchError>,
) -> Result<(), String> {
    command
        .map_err(|error| error.to_string())?
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// One line naming the repositories a batch add could not add, capped so the
/// modal stays readable when a whole folder is broken.
/// Short label for an ISO-8601 backup/trash timestamp: `YYYY-MM-DD HH:MM`.
fn recovery_time_label(iso: &str) -> String {
    if iso.len() >= 16 && iso.as_bytes().get(10) == Some(&b'T') && iso.is_ascii() {
        format!("{} {}", &iso[..10], &iso[11..16])
    } else {
        iso.to_string()
    }
}

/// Human-readable size for a trashed file.
fn format_trash_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let value = bytes as f64;
    if value < KB {
        format!("{bytes} B")
    } else if value < MB {
        format!("{:.1} KB", value / KB)
    } else if value < GB {
        format!("{:.1} MB", value / MB)
    } else {
        format!("{:.1} GB", value / GB)
    }
}

fn scan_failure_message(added: usize, failures: &[(String, String)]) -> String {
    let total = added + failures.len();
    let mut message = if added == 0 {
        format!("None of the {total} selected repositories could be added. ")
    } else {
        format!("Added {added} of {total} repositories. ")
    };

    let shown: Vec<String> = failures
        .iter()
        .take(3)
        .map(|(path, error)| {
            let name = std::path::Path::new(path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.clone());
            format!("{name}: {error}")
        })
        .collect();
    message.push_str(&shown.join("; "));
    if failures.len() > shown.len() {
        message.push_str(&format!("; and {} more", failures.len() - shown.len()));
    }
    message
}

/// `~` expansion for repo paths that come back from the UI model.
pub fn expand_home(path: &str) -> std::path::PathBuf {
    if let Some(home) = dirs::home_dir() {
        if path == "~" {
            return home;
        }
        if let Some(rest) = path.strip_prefix("~/") {
            return home.join(rest);
        }
    }
    std::path::PathBuf::from(path)
}

#[cfg(test)]
mod tests {

    use base64::Engine as _;
    use gpui::{AppContext, Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::model::{ChangedFile, FileChangeStatus, PreviewKind, PreviewLine};
    use crate::root::RootView;
    use vantage_core::state::OperationKind;

    fn temp_state_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "vantage_app_state_{name}_{}_{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file(path: &str, staged: bool) -> ChangedFile {
        ChangedFile {
            path: path.to_string(),
            status: FileChangeStatus::Modified,
            additions: 1,
            deletions: 0,
            staged,
            orig_path: None,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        }
    }

    fn repo_with(files: Vec<ChangedFile>) -> Repository {
        Repository {
            id: "repo-1".to_string(),
            name: "fixture".to_string(),
            alias: None,
            workspace: "Ungrouped".to_string(),
            local_path: "/tmp/fixture".to_string(),
            head_sha: Some("abc1234".to_string()),
            has_remote: true,
            stash_count: 0,
            current_branch: "main".to_string(),
            branch_count: 0,
            worktree_count: 0,
            author: None,
            sync_state: RepoSyncState::Modified,
            operation: None,
            ahead_count: 0,
            behind_count: 0,
            has_upstream: true,
            is_detached: false,
            last_activity_label: "just now".to_string(),
            last_activity_minutes: 0,
            last_opened_minutes: None,
            uncommitted_files: files,
            branches: Vec::new(),
            recent_commits: Vec::new(),
            tags: Vec::new(),
            worktrees: Vec::new(),
            uses_lfs: false,
            lfs: None,
            submodules: Vec::new(),
            local_only_commits: std::collections::HashSet::new(),
        }
    }

    fn root(name: &str) -> PathBuf {
        PathBuf::from(format!("/tmp/{name}"))
    }

    #[test]
    fn dirty_scan_requests_are_coalesced_into_one_follow_up() {
        let mut pending = PendingScans::default();
        pending.push(Some(vec![root("one"), root("two")]), false);
        pending.push(Some(vec![root("two"), root("three")]), false);

        let (roots, silent) = pending.take().expect("one follow-up scan");
        let mut roots = roots.expect("dirty roots stay dirty");
        roots.sort();
        assert_eq!(roots, vec![root("one"), root("three"), root("two")]);
        assert!(!silent);
        assert!(
            pending.take().is_none(),
            "taking the follow-up must empty the queue"
        );
    }

    #[test]
    fn a_full_scan_supersedes_queued_dirty_roots() {
        let mut pending = PendingScans::default();
        pending.push(Some(vec![root("one")]), true);
        pending.push(None, true);

        let (roots, silent) = pending.take().expect("the full scan is queued");
        assert!(roots.is_none(), "one full scan replaces the dirty subset");
        assert!(silent);
    }

    #[test]
    fn a_visible_request_makes_the_coalesced_scan_visible() {
        let mut pending = PendingScans::default();
        pending.push(Some(vec![root("one")]), true);
        pending.push(Some(vec![root("two")]), false);

        let (_, silent) = pending.take().expect("the dirty scan is queued");
        assert!(
            !silent,
            "a scan is shown when any request behind it asked for the spinner"
        );
    }

    #[test]
    fn a_preview_only_matches_the_row_and_options_it_was_read_for() {
        let preview = FilePreview {
            staged: false,
            status: FileChangeStatus::Modified,
            additions: 2,
            deletions: 1,
            lines: Vec::new(),
            truncated: false,
            error: None,
            options: DiffOptions::default(),
        };
        let mut matching = file("src/lib.rs", false);
        matching.additions = 2;
        matching.deletions = 1;
        assert!(preview.matches(&matching, DiffOptions::default()));

        matching.additions = 3;
        assert!(
            !preview.matches(&matching, DiffOptions::default()),
            "a rescan with new counts must not show the old patch"
        );

        let mut matching = file("src/lib.rs", false);
        matching.additions = 2;
        matching.deletions = 1;
        let other_options = DiffOptions {
            ignore_whitespace: true,
            ..DiffOptions::default()
        };
        assert!(
            !preview.matches(&matching, other_options),
            "a whitespace toggle must re-read the patch, not reuse the old one"
        );
    }

    fn details() -> RepoDetails {
        RepoDetails {
            has_remote: true,
            stash_count: 1,
            author: None,
            branches: Vec::new(),
            recent_commits: Vec::new(),
            tags: Vec::new(),
            worktrees: Vec::new(),
            local_only_commits: std::collections::HashSet::new(),
            submodules: Vec::new(),
            lfs: LfsInfo::default(),
        }
    }

    #[test]
    fn details_are_loaded_once_per_head_and_branch() {
        let repo = repo_with_commits(&["abc1234"]);
        let mut store = DetailsStore::default();
        assert!(store.needs_load(&repo), "nothing cached for this HEAD");

        let (key, version) = store.begin(&repo).expect("start the first load");
        assert!(
            !store.needs_load(&repo),
            "a running request must not be duplicated"
        );
        store.finish(&repo.id, key, version, Ok(details()));

        assert!(store.cached(&repo).is_some());
        assert!(
            !store.needs_load(&repo),
            "the same HEAD and branch reuse the cached details"
        );
        assert!(
            store.begin(&repo).is_none(),
            "selecting the same row again must not start another load"
        );

        let mut moved = repo.clone();
        moved.head_sha = Some("def5678".to_string());
        assert!(
            store.needs_load(&moved),
            "moving HEAD makes the cached details stale"
        );

        let mut rebased = repo;
        rebased.current_branch = "feature".to_string();
        assert!(
            store.needs_load(&rebased),
            "checking out another branch makes the cached details stale"
        );
    }

    #[test]
    fn invalidating_details_discards_an_in_flight_result() {
        let repo = repo_with_commits(&["abc1234"]);
        let mut store = DetailsStore::default();
        let (key, version) = store.begin(&repo).expect("start the load");

        store.invalidate(&repo.id);
        store.finish(&repo.id, key, version, Ok(details()));

        assert!(
            store.cached(&repo).is_none(),
            "a result started before the operation must not fill the cache"
        );
        assert!(
            store.is_loading(&repo.id),
            "the row stays in its loading state until a fresh overview arrives"
        );
        assert!(!store.needs_load(&repo), "do not read against the old HEAD");
        store.observed(std::slice::from_ref(&repo.id));
        assert!(store.needs_load(&repo));
    }

    #[test]
    fn a_failed_detail_load_stays_visible_until_the_key_changes() {
        let repo = repo_with_commits(&["abc1234"]);
        let mut store = DetailsStore::default();
        let (key, version) = store.begin(&repo).expect("start the load");
        store.finish(
            &repo.id,
            key,
            version,
            Err("git for-each-ref failed".to_string()),
        );

        assert_eq!(store.error(&repo.id), Some("git for-each-ref failed"));
        assert!(
            !store.needs_load(&repo),
            "the same key is not retried in a loop; the error is shown instead"
        );

        let mut moved = repo;
        moved.head_sha = Some("def5678".to_string());
        assert!(
            store.needs_load(&moved),
            "a new HEAD retries the failed load"
        );
    }

    fn repo_with_commits(shas: &[&str]) -> Repository {
        let mut repo = repo_with(Vec::new());
        repo.recent_commits = shas
            .iter()
            .map(|sha| crate::model::CommitEntry {
                sha: sha.to_string(),
                full_sha: sha.to_string(),
                message: format!("subject of {sha}"),
                body: format!("body of {sha}"),
                author: "QA".to_string(),
                author_email: "qa@example.com".to_string(),
                relative_time: "just now".to_string(),
                is_merge: false,
                has_parent: true,
            })
            .collect();
        repo
    }

    fn record(short: &str, previous_tip: Option<&str>) -> LastCommit {
        LastCommit {
            repo_id: "repo-1".to_string(),
            short: short.to_string(),
            summary: "Added commit ability".to_string(),
            previous_tip: previous_tip.map(str::to_string),
        }
    }

    #[test]
    fn undo_is_offered_for_a_local_commit_that_was_never_pushed() {
        let mut repo = repo_with_commits(&["abc1234", "older99"]);
        repo.ahead_count = 1;
        let offer = undo_offer(None, &repo).expect("an unpushed commit can be undone");
        assert_eq!(offer.summary, "subject of abc1234");
        assert!(!offer.just_now, "it was not made from this session");
        assert_eq!(offer.unpushed, 1);
    }

    #[test]
    fn undo_is_not_offered_when_every_commit_is_pushed() {
        let mut repo = repo_with_commits(&["abc1234", "older99"]);
        repo.ahead_count = 0;
        assert_eq!(undo_offer(None, &repo), None);
    }

    #[test]
    fn undo_is_not_offered_on_a_detached_head_or_root_commit() {
        let mut detached = repo_with_commits(&["abc1234", "older99"]);
        detached.ahead_count = 2;
        detached.is_detached = true;
        assert_eq!(
            undo_offer(None, &detached),
            None,
            "a detached HEAD has no branch tip to reset"
        );

        let mut root = repo_with_commits(&["abc1234"]);
        root.ahead_count = 1;
        assert_eq!(
            undo_offer(None, &root),
            None,
            "the initial commit has no parent to reset to"
        );
        let caught_up = record("abc1234", None);
        assert_eq!(
            undo_offer(Some(&caught_up), &root),
            None,
            "a just-committed root has no parent either"
        );
    }

    #[test]
    fn undo_is_offered_immediately_after_committing() {
        // The tip our row still shows; the record's own commit is newer.
        let mut repo = repo_with_commits(&["older99"]);
        repo.ahead_count = 0;
        let record = record("abc1234", Some("older99"));
        let offer = undo_offer(Some(&record), &repo).expect("own commit is undoable at once");
        assert!(offer.just_now);
        assert_eq!(offer.summary, "Added commit ability");
    }

    #[test]
    fn undo_uses_the_tip_subject_once_the_row_catches_up() {
        let mut repo = repo_with_commits(&["abc1234", "older99"]);
        repo.ahead_count = 1;
        let record = record("abc1234", Some("older99"));
        let offer = undo_offer(Some(&record), &repo).expect("tip is our commit");
        assert!(offer.just_now);
        assert_eq!(offer.summary, "subject of abc1234");
    }

    #[test]
    fn commits_from_another_repository_do_not_hide_a_local_commit() {
        let mut repo = repo_with_commits(&["abc1234", "older99"]);
        repo.id = "repo-2".to_string();
        repo.ahead_count = 2;
        let record = record("abc1234", None);
        let offer = undo_offer(Some(&record), &repo).expect("repo-2 has its own unpushed work");
        assert!(!offer.just_now);
        assert_eq!(offer.unpushed, 2);
    }

    fn overrides(pairs: &[(&str, bool)]) -> std::collections::HashMap<String, bool> {
        pairs
            .iter()
            .map(|(path, staged)| (path.to_string(), *staged))
            .collect()
    }

    #[test]
    fn attention_first_puts_the_loud_repositories_on_top() {
        let rank = |repo: &Repository| attention_rank(repo).0;

        let mut conflict = repo_with_commits(&["a"]);
        conflict.sync_state = RepoSyncState::Conflict;
        let mut unpushed = repo_with_commits(&["b"]);
        unpushed.ahead_count = 2;
        let mut dirty = repo_with_commits(&["c"]);
        dirty.uncommitted_files = vec![file("x.rs", false)];
        let mut behind = repo_with_commits(&["d"]);
        behind.behind_count = 1;
        let quiet = repo_with_commits(&["e"]);

        let mut ordered = [&quiet, &behind, &dirty, &unpushed, &conflict];
        ordered.sort_by_key(|repo| rank(repo));
        assert_eq!(
            ordered.map(|repo| repo.recent_commits[0].sha.as_str()),
            ["a", "b", "c", "d", "e"],
            "conflict, unpushed, changes, behind, quiet"
        );
    }

    #[test]
    fn commit_includes_the_files_git_reported_as_staged() {
        let repo = repo_with(vec![
            file("staged.rs", true),
            file("untracked.rs", false),
            file("also-staged.md", true),
        ]);
        assert_eq!(
            ticked_paths(None, &repo),
            vec!["staged.rs".to_string(), "also-staged.md".to_string()],
            "unstaged work must never be swept into a commit"
        );
    }

    #[test]
    fn a_tick_survives_a_scan_that_still_reports_the_file_unstaged() {
        // The tick was applied, the git write had not landed when the rescan
        // ran, and the row came back saying "unstaged". The commit must still
        // include it — this was the bug where ticked files stayed behind.
        let repo = repo_with(vec![file("late.rs", false)]);
        let chosen = overrides(&[("late.rs", true)]);
        assert_eq!(
            ticked_paths(Some(&chosen), &repo),
            vec!["late.rs".to_string()]
        );
    }

    #[test]
    fn an_untick_survives_a_scan_that_still_reports_the_file_staged() {
        let repo = repo_with(vec![file("staged.rs", true)]);
        let chosen = overrides(&[("staged.rs", false)]);
        assert!(ticked_paths(Some(&chosen), &repo).is_empty());
    }

    #[test]
    fn commit_with_nothing_ticked_yields_no_paths() {
        let repo = repo_with(vec![file("untracked.rs", false)]);
        assert!(ticked_paths(None, &repo).is_empty());
        assert!(ticked_paths(Some(&overrides(&[("untracked.rs", false)])), &repo).is_empty());
    }

    #[gpui::test]
    fn corrupt_state_warning_is_visible_and_lists_backups(cx: &mut TestAppContext) {
        let dir = temp_state_dir("corrupt");
        let path = dir.join("state.json");
        std::fs::write(&path, "{ not json").unwrap();

        let backend = Backend::with_state_path(path).expect("backend with a temp state file");
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));

        let warning = cx.read(|cx| app.read(cx).state_warning.clone());
        let warning = warning.expect("the startup warning must reach the app");
        assert!(
            warning.contains("could not read its saved state"),
            "{warning}"
        );

        let backup_count = cx.read(|cx| app.read(cx).state_backups.len());
        assert_eq!(
            backup_count, 1,
            "the corrupt file must be listed for recovery"
        );

        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(
            cx.debug_bounds("state-recovery-banner").is_some(),
            "a corrupt state must show a recovery notice, not a silent empty dashboard"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn lfs_initialization_prompt_renders_and_can_be_dismissed(cx: &mut TestAppContext) {
        let dir = temp_state_dir("lfs_prompt");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.lfs_prompt = Some(LfsPrompt {
                    repo_id: "repo-1".to_string(),
                    repo_name: "assets".to_string(),
                    info: LfsInfo {
                        available: true,
                        uses_lfs: true,
                        initialized: false,
                        tracked_files: vec!["hero.psd".to_string()],
                    },
                });
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        assert!(
            cx.debug_bounds("lfs-prompt-card").is_some(),
            "an LFS repository must offer initialization in a dialog"
        );
        assert!(
            cx.read(|cx| app.read(cx).has_modal_open()),
            "the LFS prompt is a dialog that owns the keyboard"
        );

        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.dismiss_modal(cx));
            window.draw(cx).clear(cx);
        });
        assert!(cx.read(|cx| app.read(cx).lfs_prompt.is_none()));
        assert!(cx.debug_bounds("lfs-prompt-card").is_none());
        assert!(!cx.read(|cx| app.read(cx).has_modal_open()));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn warning_from_the_main_thread_is_kept_for_the_banner(cx: &mut TestAppContext) {
        let dir = temp_state_dir("main_warning");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| {
            VantageApp::with_backend_and_warning(
                cx,
                backend,
                "state.json was corrupt; backup at /tmp/state.corrupt-1.json".to_string(),
            )
        });

        let warning = cx.read(|cx| app.read(cx).state_warning.clone());
        assert_eq!(
            warning.as_deref(),
            Some("state.json was corrupt; backup at /tmp/state.corrupt-1.json")
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn failed_workspace_save_is_reported_instead_of_succeeding_silently(cx: &mut TestAppContext) {
        let dir = temp_state_dir("failed_save");
        let blocker = dir.join("not-a-directory");
        std::fs::write(&blocker, "blocked").unwrap();
        let backend = Backend::with_state_path(blocker.join("state.json"))
            .expect("backend with an unwritable state path");
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));

        let saved = cx.update(|cx| app.update(cx, |app, cx| app.persist(cx)));
        assert!(!saved, "persist must report a failed write");
        let toast = cx
            .read(|cx| {
                app.read(cx)
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
            })
            .unwrap_or_default();
        assert!(
            toast.contains("not saved") && toast.contains("save the workspace state"),
            "the failed save must be visible: {toast}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    fn sample_release(version: &str) -> crate::update_check::ReleaseInfo {
        crate::update_check::ReleaseInfo {
            version: crate::update_check::SemVer::parse(version).unwrap(),
            tag: format!("v{version}"),
            name: Some(format!("Vantage {version}")),
            notes: "## Features\n\n- A newer release".to_string(),
            html_url: format!("https://github.com/beingbalveer/Vantage/releases/tag/v{version}"),
            update: None,
        }
    }

    fn sample_manifest(version: &str) -> crate::updater::UpdateManifest {
        crate::updater::UpdateManifest {
            version: crate::update_check::SemVer::parse(version).unwrap(),
            pub_date: "2026-12-23T00:00:00Z".to_string(),
            download_url: format!(
                "https://github.com/beingbalveer/Vantage/releases/download/v{version}/Vantage_{version}_universal.app.zip"
            ),
            sha256: "a".repeat(64),
            signature: base64::engine::general_purpose::STANDARD.encode([0u8; 64]),
        }
    }

    fn sample_installable_release(version: &str) -> crate::update_check::ReleaseInfo {
        let mut release = sample_release(version);
        release.update = Some(sample_manifest(version));
        release
    }

    #[gpui::test]
    fn update_icon_is_shown_on_overview_and_workbench_only_when_relevant(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);
        assert!(
            window.debug_bounds("overview-update").is_none(),
            "no update icon when there is nothing to install"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.update_state = UpdateState::Available(sample_installable_release("9.9.9"));
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("overview-update").is_some(),
            "the overview header offers an update icon"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("workbench-update").is_some(),
            "the workbench toolbar mirrors the update icon"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.update_state = UpdateState::Failed("offline".to_string());
                cx.notify();
            });
        });
        draw(window);
        assert!(window.debug_bounds("workbench-update").is_none());

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = None;
                app.update_state = UpdateState::ReadyToRestart {
                    release: sample_installable_release("9.9.9"),
                    app_path: PathBuf::from("/Applications/Vantage.app"),
                };
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("overview-update").is_some(),
            "a ready-to-restart update keeps the icon visible"
        );
    }

    #[gpui::test]
    fn update_now_starts_install_and_modal_reaches_restart_prompt(cx: &mut TestAppContext) {
        let dir = temp_state_dir("update_install_ui");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        let release = sample_installable_release("9.9.9");
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(
                    Ok(UpdateOutcome::Available {
                        current: crate::update_check::SemVer::parse("0.0.1").unwrap(),
                        release,
                    }),
                    true,
                    cx,
                )
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("update-install").is_some());
        assert!(cx.debug_bounds("update-download").is_some());
        assert!(cx.debug_bounds("update-later").is_some());

        cx.update(|_window, cx| {
            app.update(cx, |app, _cx| {
                app.update_install_hook = Some(|app, cx| {
                    let Some(release) = app.update_state.release().cloned() else {
                        return;
                    };
                    app.apply_update_install_state(UpdateState::Installing(release), cx);
                });
            });
        });
        let install = cx
            .debug_bounds("update-install")
            .expect("Update Now button");
        cx.simulate_click(install.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(matches!(
            cx.read(|cx| app.read(cx).update_state.clone()),
            UpdateState::Installing(_)
        ));
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(
            cx.debug_bounds("update-progress").is_some(),
            "install progress replaces the available actions"
        );
        assert!(cx.debug_bounds("update-install").is_none());

        let release = cx
            .read(|cx| app.read(cx).update_state.release().cloned())
            .expect("installing release");
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_installed(release, PathBuf::from("/Applications/Vantage.app"), cx);
            });
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(
            cx.debug_bounds("update-restart").is_some(),
            "ReadyToRestart offers Restart to Update"
        );
        assert!(cx.debug_bounds("update-install").is_none());

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn failed_update_install_shows_the_error_and_retry_starts_again(cx: &mut TestAppContext) {
        let dir = temp_state_dir("update_failed_install_ui");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        let release = sample_installable_release("9.9.9");
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.update_state = UpdateState::Available(release.clone());
                app.apply_update_install_failed(
                    &release,
                    "update signature verification failed".to_string(),
                    cx,
                );
            });
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("update-error").is_some());
        assert!(cx.debug_bounds("update-retry").is_some());
        assert!(cx.debug_bounds("update-download").is_some());
        assert!(
            matches!(
                cx.read(|cx| app.read(cx).update_state.clone()),
                UpdateState::InstallFailed { error, .. } if error.contains("signature")
            ),
            "the failed install state carries the error"
        );

        cx.update(|_window, cx| {
            app.update(cx, |app, _cx| {
                app.update_install_hook = Some(|app, cx| {
                    let Some(release) = app.update_state.release().cloned() else {
                        return;
                    };
                    app.apply_update_install_state(UpdateState::Verifying(release), cx);
                });
            });
        });
        let retry = cx.debug_bounds("update-retry").expect("Retry button");
        cx.simulate_click(retry.center(), Modifiers::none());
        cx.run_until_parked();
        assert!(matches!(
            cx.read(|cx| app.read(cx).update_state.clone()),
            UpdateState::Verifying(_)
        ));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn an_available_update_opens_the_download_dialog_and_records_the_check(
        cx: &mut TestAppContext,
    ) {
        let dir = temp_state_dir("update_available");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        let release = sample_release("9.9.9");
        let outcome = UpdateOutcome::Available {
            current: crate::update_check::SemVer::parse("0.0.1").unwrap(),
            release,
        };
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(Ok(outcome), true, cx)
            });
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        assert!(cx.update(|_window, cx| app.read(cx).update_dialog_open));
        assert!(matches!(
            cx.read(|cx| app.read(cx).update_state.clone()),
            UpdateState::Available(release) if release.version.to_string() == "9.9.9"
        ));
        assert!(
            cx.debug_bounds("update-modal").is_some(),
            "a newer release must open the update dialog"
        );
        assert!(
            cx.debug_bounds("update-download").is_some(),
            "the dialog must offer Open download page"
        );
        let last_checked = cx.read(|cx| app.read(cx).settings.last_update_check.clone());
        assert!(
            last_checked.is_some(),
            "a completed check must persist its timestamp"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn an_up_to_date_check_toasts_without_opening_the_dialog(cx: &mut TestAppContext) {
        let dir = temp_state_dir("update_current");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        let latest = sample_release("0.0.1");
        let outcome = UpdateOutcome::UpToDate {
            current: crate::update_check::SemVer::parse("0.0.1").unwrap(),
            latest,
        };
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(Ok(outcome), true, cx)
            });
        });
        cx.run_until_parked();

        assert!(!cx.update(|_window, cx| app.read(cx).update_dialog_open));
        let toast = cx
            .read(|cx| {
                app.read(cx)
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
            })
            .unwrap_or_default();
        assert!(
            toast.contains("up to date"),
            "expected an up-to-date toast: {toast}"
        );
        assert!(cx.read(|cx| app.read(cx).settings.last_update_check.is_some()));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn a_follow_up_check_clears_a_stale_open_update_dialog(cx: &mut TestAppContext) {
        let dir = temp_state_dir("update_stale_dialog");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        let available = UpdateOutcome::Available {
            current: crate::update_check::SemVer::parse("0.0.1").unwrap(),
            release: sample_release("9.9.9"),
        };
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(Ok(available), true, cx)
            });
        });
        assert!(cx.read(|cx| app.read(cx).update_dialog_open));

        let current = UpdateOutcome::UpToDate {
            current: crate::update_check::SemVer::parse("0.0.1").unwrap(),
            latest: sample_release("0.0.1"),
        };
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(Ok(current), true, cx)
            });
        });
        assert!(
            !cx.read(|cx| app.read(cx).update_dialog_open),
            "a newer result must not leave an invisible modal blocking the app"
        );

        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(
                    Ok(UpdateOutcome::Available {
                        current: crate::update_check::SemVer::parse("0.0.1").unwrap(),
                        release: sample_release("9.9.9"),
                    }),
                    true,
                    cx,
                )
            });
        });
        assert!(cx.read(|cx| app.read(cx).update_dialog_open));
        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(Err("offline".to_string()), true, cx)
            });
        });
        assert!(!cx.read(|cx| app.read(cx).update_dialog_open));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn a_manual_update_failure_is_reported_as_an_error_toast(cx: &mut TestAppContext) {
        let dir = temp_state_dir("update_failed");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        cx.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.apply_update_check_result(
                    Err("curl: (6) Could not resolve host".to_string()),
                    true,
                    cx,
                )
            });
        });

        assert!(matches!(
            cx.read(|cx| app.read(cx).update_state.clone()),
            UpdateState::Failed(_)
        ));
        let toast = cx
            .read(|cx| {
                app.read(cx)
                    .toast
                    .as_ref()
                    .map(|toast| (toast.kind, toast.message.clone()))
            })
            .expect("a failure toast");
        assert_eq!(toast.0, ToastKind::Error);
        assert!(
            toast.1.contains("Could not check for updates"),
            "{}",
            toast.1
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn composer_message_is_isolated_per_repository() {
        let mut composers = ComposerStore::default();
        composers.switch_to("alpha");
        composers.active_mut().message.set("alpha work");
        composers.active_mut().body.set("details for alpha");

        composers.switch_to("beta");
        assert!(
            composers.active().message.value.is_empty(),
            "beta must not inherit alpha's message"
        );
        composers.active_mut().message.set("beta work");

        composers.switch_to("alpha");
        assert_eq!(composers.active().message.value, "alpha work");
        assert_eq!(composers.active().body.value, "details for alpha");

        composers.switch_to("beta");
        assert_eq!(
            composers.active().message.value,
            "beta work",
            "switching back restores the unfinished draft"
        );
    }

    #[test]
    fn reset_confirmation_states_the_hard_reset_contract() {
        assert_eq!(
            reset_confirmation_body("c0ffee1"),
            "The branch tip and tracked files move to c0ffee1. A clean working tree is required: \
             uncommitted and untracked changes are refused, never discarded. A backup ref of the \
             current tip is kept first."
        );
    }

    #[test]
    fn a_dirty_tree_is_refused_before_the_reset_confirmation() {
        let repo = repo_with(vec![file("src/a.rs", false), file("notes.md", false)]);
        assert_eq!(
            reset_refusal(&repo),
            Some(
                "Cannot reset main: 2 uncommitted changes in the working tree (first: src/a.rs). \
                 Commit or discard them first."
                    .to_string()
            )
        );
    }

    #[test]
    fn amend_mode_never_survives_a_repository_switch() {
        let mut composers = ComposerStore::default();
        composers.switch_to("alpha");
        composers.active_mut().message.set("alpha work");
        composers.active_mut().amending = true;
        composers.active_mut().base_tip = Some("abc1234".to_string());

        composers.switch_to("beta");
        assert!(!composers.active().amending);
        assert_eq!(composers.active().base_tip, None);

        composers.switch_to("alpha");
        assert!(
            !composers.active().amending,
            "returning to alpha must not resurrect its amend mode"
        );
        assert_eq!(composers.active().base_tip, None);
        assert_eq!(
            composers.active().message.value,
            "alpha work",
            "the plain draft still comes back"
        );
    }

    #[test]
    fn a_normal_commit_targets_the_selected_repository_and_its_tip() {
        let repo = repo_with_commits(&["abc1234"]);
        let mut composer = ComposerState::default();
        composer.message.set("Fix the thing");

        let target = composer.commit_target(&repo);
        assert_eq!(target.repo_id, "repo-1");
        assert_eq!(target.expected_head.as_deref(), Some("abc1234"));
        assert_eq!(
            target.refusal("repo-1", Some("abc1234deadbeef")),
            None,
            "the abbreviated row tip matches the full HEAD"
        );
    }

    #[test]
    fn a_commit_is_refused_when_the_repository_or_head_moved() {
        let repo = repo_with_commits(&["abc1234"]);
        let mut composer = ComposerState::default();
        composer.message.set("Fix the thing");
        let target = composer.commit_target(&repo);

        assert!(
            target.refusal("repo-2", Some("abc1234deadbeef")).is_some(),
            "a job queued for repo-1 must never write to repo-2"
        );
        let refusal = target
            .refusal("repo-1", Some("def5678deadbeef"))
            .expect("a moved HEAD must refuse the write");
        assert!(refusal.contains("different commit"), "{refusal}");
    }

    #[test]
    fn an_amend_targets_the_tip_captured_when_amend_mode_started() {
        let repo = repo_with_commits(&["tip9999"]);
        let composer = ComposerState {
            amending: true,
            base_tip: Some("older11".to_string()),
            ..ComposerState::default()
        };

        let target = composer.commit_target(&repo);
        assert_eq!(target.expected_head.as_deref(), Some("older11"));
        assert!(
            target.refusal("repo-1", Some("tip9999")).is_some(),
            "an amend queued before the tip moved must not rewrite the new tip"
        );
    }

    #[test]
    fn a_successful_commit_spends_only_its_repositorys_draft() {
        let mut composers = ComposerStore::default();
        composers.switch_to("alpha");
        composers.active_mut().message.set("alpha work");
        composers.switch_to("beta");
        composers.active_mut().message.set("beta work");

        composers.clear_for("beta");
        assert!(composers.active().message.value.is_empty());

        composers.switch_to("alpha");
        assert_eq!(
            composers.active().message.value,
            "alpha work",
            "clearing beta's composer must not touch alpha's draft"
        );
    }

    #[test]
    fn amend_does_not_require_a_ticked_file_but_a_commit_does() {
        assert!(
            !commit_needs_selected_paths(true, false),
            "message-only amend must work on a clean tree"
        );
        assert!(
            commit_needs_selected_paths(false, false),
            "a normal commit still needs at least one file"
        );
        assert!(
            !commit_needs_selected_paths(false, true),
            "an empty commit is an explicit opt-in"
        );
    }

    fn repo_named(id: &str, name: &str) -> Repository {
        let mut repo = repo_with(Vec::new());
        repo.id = id.to_string();
        repo.name = name.to_string();
        repo
    }

    fn core_branch(name: &str, is_head: bool) -> vantage_core::state::BranchInfo {
        vantage_core::state::BranchInfo {
            name: name.to_string(),
            upstream: None,
            is_head,
            updated_at: None,
        }
    }

    #[test]
    fn checkout_plan_uses_the_saved_default_or_asks() {
        let clean = repo_with(Vec::new());
        assert_eq!(
            plan_checkout(&clean, CheckoutDefault::Ask),
            CheckoutDecision::Direct {
                action: DirtyAction::Bring,
                include_untracked: false,
            },
            "a clean tree switches without prompting"
        );

        let dirty = repo_with(vec![file("src/lib.rs", false)]);
        assert_eq!(
            plan_checkout(&dirty, CheckoutDefault::Ask),
            CheckoutDecision::Ask
        );
        for (default, action) in [
            (CheckoutDefault::Leave, DirtyAction::Leave),
            (CheckoutDefault::Bring, DirtyAction::Bring),
            (CheckoutDefault::Stash, DirtyAction::Stash),
        ] {
            assert_eq!(
                plan_checkout(&dirty, default),
                CheckoutDecision::Direct {
                    action,
                    include_untracked: false,
                }
            );
        }

        let mut untracked = dirty.clone();
        untracked.uncommitted_files.push(ChangedFile {
            path: "notes.md".to_string(),
            status: FileChangeStatus::Untracked,
            additions: 1,
            deletions: 0,
            staged: false,
            orig_path: None,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        });
        assert_eq!(
            plan_checkout(&untracked, CheckoutDefault::Stash),
            CheckoutDecision::Direct {
                action: DirtyAction::Stash,
                include_untracked: true,
            },
            "default stash includes untracked files when present"
        );
        assert_eq!(
            plan_checkout(&untracked, CheckoutDefault::Ask),
            CheckoutDecision::Ask
        );
    }

    #[test]
    fn checkout_success_messages_name_the_stash_and_target() {
        let stash_entry = vantage_core::state::StashEntry {
            index: 0,
            sha: "abc123".to_string(),
            subject: "On main: Left changes on main".to_string(),
            date: "2026-01-01T00:00:00+00:00".to_string(),
        };
        let checkout = CheckoutKind::Checkout {
            branch: "feature".to_string(),
        };
        let leave = CheckoutResult {
            stash: Some(stash_entry.clone()),
            carried_changes: false,
        };
        let message = checkout_success_message(&checkout, DirtyAction::Leave, "main", &leave);
        assert!(message.contains("Left changes on main"), "{message}");
        assert!(message.contains("stash@{0}"), "{message}");
        assert!(message.contains("Manage stashes"), "{message}");
        assert!(message.contains("checked out feature"), "{message}");

        let stashed = checkout_success_message(&checkout, DirtyAction::Stash, "main", &leave);
        assert!(stashed.contains("Stashed changes from main"), "{stashed}");

        let carried = CheckoutResult {
            stash: None,
            carried_changes: true,
        };
        assert_eq!(
            checkout_success_message(&checkout, DirtyAction::Bring, "main", &carried),
            "Checked out feature with uncommitted changes"
        );

        let create = CheckoutKind::CreateBranch {
            name: "topic".to_string(),
            base: "main".to_string(),
            base_is_commit: false,
        };
        let clean = CheckoutResult {
            stash: None,
            carried_changes: false,
        };
        assert_eq!(
            checkout_success_message(&create, DirtyAction::Bring, "main", &clean),
            "Created topic from main"
        );
        assert_eq!(
            checkout_success_message(&create, DirtyAction::Bring, "main", &carried),
            "Created and checked out topic from main with uncommitted changes"
        );
    }

    #[gpui::test]
    fn switching_with_uncommitted_changes_asks_how_to_handle_them(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![repo_with(vec![file("src/lib.rs", false)])]);
        draw(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.switch_branch("repo-1", "feature", cx));
        });
        draw(window);

        assert!(
            window.debug_bounds("checkout-card").is_some(),
            "the dirty-tree chooser is drawn"
        );
        assert!(
            window.update(|_window, cx| app.read(cx).repo_op("repo-1").is_none()),
            "nothing runs until the user confirms a choice"
        );
        assert_eq!(
            window.update(|_window, cx| app
                .read(cx)
                .checkout_prompt
                .as_ref()
                .map(|prompt| prompt.choice)),
            Some(DirtyAction::Leave),
            "Ask defaults the chooser to Leave"
        );

        let stash = window
            .debug_bounds("checkout-choice-stash")
            .expect("the stash choice is drawn");
        window.simulate_click(stash.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app
                .read(cx)
                .checkout_prompt
                .as_ref()
                .map(|prompt| prompt.choice)),
            Some(DirtyAction::Stash)
        );

        let cancel = window
            .debug_bounds("checkout-cancel")
            .expect("Cancel is drawn");
        window.simulate_click(cancel.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).checkout_prompt.is_none()),
            "Cancel closes the chooser without switching"
        );
    }

    #[gpui::test]
    fn untracked_changes_offer_the_include_toggle_and_escape_cancels(cx: &mut TestAppContext) {
        let mut repo = repo_with(vec![file("src/lib.rs", false)]);
        repo.uncommitted_files.push(ChangedFile {
            path: "notes.md".to_string(),
            status: FileChangeStatus::Untracked,
            additions: 1,
            deletions: 0,
            staged: false,
            orig_path: None,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        });
        let (app, window) = open_test_window(cx, vec![repo]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.switch_branch("repo-1", "feature", cx));
        });
        draw(window);
        assert!(
            window.debug_bounds("checkout-include-untracked").is_none(),
            "Leave always includes untracked files, so it has no toggle"
        );

        let stash = window
            .debug_bounds("checkout-choice-stash")
            .expect("the stash choice is drawn");
        window.simulate_click(stash.center(), Modifiers::none());
        draw(window);
        let toggle = window
            .debug_bounds("checkout-include-untracked")
            .expect("Stash shows the include-untracked toggle");
        assert!(
            window.update(|_window, cx| app
                .read(cx)
                .checkout_prompt
                .as_ref()
                .is_some_and(|prompt| prompt.include_untracked)),
            "including untracked files starts enabled"
        );
        window.simulate_click(toggle.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app
                .read(cx)
                .checkout_prompt
                .as_ref()
                .is_some_and(|prompt| !prompt.include_untracked)),
            "clicking the toggle excludes untracked files"
        );

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).checkout_prompt.is_none()),
            "Escape cancels the chooser"
        );
    }

    #[gpui::test]
    fn creating_a_branch_with_changes_opens_the_same_chooser(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![repo_with(vec![file("src/lib.rs", false)])]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_branch_prompt(
                    "repo-1",
                    BranchPromptKind::Create {
                        base: "main".to_string(),
                    },
                    cx,
                );
                app.branch_field.set("feature");
                app.submit_branch_prompt(cx);

                assert!(app.branch_prompt.is_none());
                assert_eq!(
                    app.checkout_prompt.as_ref().map(|prompt| &prompt.kind),
                    Some(&CheckoutKind::CreateBranch {
                        name: "feature".to_string(),
                        base: "main".to_string(),
                        base_is_commit: false,
                    })
                );
                assert!(
                    app.repo_op("repo-1").is_none(),
                    "the branch is not created before the user picks a strategy"
                );
            });
        });
    }

    #[gpui::test]
    fn saved_checkout_default_runs_without_the_chooser(cx: &mut TestAppContext) {
        let (app, _window) = open_test_window(cx, vec![repo_with(vec![file("src/lib.rs", false)])]);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.settings.checkout_default = CheckoutDefault::Bring;
                app.switch_branch("repo-1", "feature", cx);
                assert!(app.checkout_prompt.is_none());
                assert_eq!(app.repo_op("repo-1"), Some(RepoOp::Branch));
            });
        });
    }

    #[gpui::test]
    fn pull_with_rebase_action_runs_a_pull_for_the_selected_repo(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![repo_with(Vec::new())]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.pull_selected_with_rebase(cx);
                assert_eq!(app.repo_op("repo-1"), Some(RepoOp::Pull));
            });
        });
    }

    #[test]
    fn create_prompt_refuses_a_base_branch_that_disappeared() {
        let error = validate_branch_prompt(
            &BranchPromptKind::Create {
                base: "main".to_string(),
            },
            &[core_branch("feature", false)],
        )
        .expect_err("a missing base branch must be refused");
        assert!(error.contains("'main' no longer exists"), "{error}");
    }

    #[test]
    fn create_from_commit_prompt_needs_no_branch_check() {
        assert_eq!(
            validate_branch_prompt(
                &BranchPromptKind::CreateFromCommit {
                    sha: "abc1234def5678".to_string(),
                    short: "abc1234".to_string(),
                },
                &[],
            ),
            Ok(()),
            "the commit is re-checked on submit; there is no base branch to lose"
        );
    }

    #[test]
    fn rename_prompt_refuses_a_branch_that_is_no_longer_current() {
        let error = validate_branch_prompt(
            &BranchPromptKind::Rename {
                from: "main".to_string(),
            },
            &[core_branch("main", false), core_branch("other", true)],
        )
        .expect_err("a branch that is no longer checked out must not be renamed");
        assert!(
            error.contains("no longer the checked-out branch"),
            "{error}"
        );
    }

    #[test]
    fn delete_prompt_refuses_a_branch_that_is_now_current() {
        let error = validate_branch_prompt(
            &BranchPromptKind::Delete {
                name: "feature".to_string(),
            },
            &[core_branch("feature", true)],
        )
        .expect_err("git refuses to delete the checked-out branch, so say so first");
        assert!(error.contains("now the checked-out branch"), "{error}");
    }

    #[gpui::test]
    fn typing_a_co_author_and_pressing_enter_adds_it(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Changes;
                app.settings.right_panel_open = true;
                cx.notify();
            });
        });
        draw(window);

        let focus = window.update(|_window, cx| app.read(cx).field_focus(FieldId::CoAuthor));
        window.update(|window, cx| window.focus(&focus, cx));
        draw(window);

        // An invalid entry is refused inline instead of being committed.
        window.simulate_keystrokes("abc");
        window.simulate_keystrokes("enter");
        assert!(
            window.update(|_window, cx| app.read(cx).composer().co_author_error.is_some()),
            "invalid input shows an inline error"
        );
        assert!(
            window.update(|_window, cx| app.read(cx).composer().co_authors.is_empty()),
            "invalid input is not added"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, _cx| {
                app.composer_mut()
                    .co_author_input
                    .set("Jane Doe <jane@example.com>".to_string());
            });
        });
        window.simulate_keystrokes("enter");
        assert_eq!(
            window.update(|_window, cx| app.read(cx).composer().co_authors.clone()),
            vec!["Jane Doe <jane@example.com>".to_string()]
        );
    }

    #[gpui::test]
    fn branch_prompt_keeps_its_repository_after_the_selection_changes(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-1", "alpha"), repo_named("repo-2", "beta")];
                app.selected_repo_id = Some("repo-1".to_string());
                app.start_branch_prompt(
                    "repo-1",
                    BranchPromptKind::Delete {
                        name: "feature".to_string(),
                    },
                    cx,
                );
                assert_eq!(
                    app.branch_prompt
                        .as_ref()
                        .map(|prompt| prompt.repo_id.as_str()),
                    Some("repo-1")
                );

                // The user moves to another repository before answering.
                app.selected_repo_id = Some("repo-2".to_string());
                app.submit_branch_prompt(cx);

                assert!(
                    app.busy_repos.contains_key("repo-1"),
                    "the delete must run against the repository that opened the prompt"
                );
                assert!(
                    !app.busy_repos.contains_key("repo-2"),
                    "the selection at submit time must not receive the operation"
                );
                assert!(
                    app.branch_prompt.is_some(),
                    "the delete prompt stays open until git answers or asks for force confirmation"
                );
            });
        });
    }

    #[gpui::test]
    fn branch_prompt_refuses_a_repository_that_is_gone(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-2", "beta")];
                app.selected_repo_id = Some("repo-2".to_string());
                app.start_branch_prompt(
                    "repo-1",
                    BranchPromptKind::Delete {
                        name: "feature".to_string(),
                    },
                    cx,
                );

                app.submit_branch_prompt(cx);

                assert!(
                    app.busy_repos.is_empty(),
                    "nothing may run when the prompt's repository is gone"
                );
                assert!(app.branch_prompt.is_none());
                let toast = app
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
                    .unwrap_or_default();
                assert!(
                    toast.contains("no longer in the workspace"),
                    "expected a target error, got {toast:?}"
                );
            });
        });
    }

    #[gpui::test]
    fn commit_menu_actions_carry_their_repository_into_the_next_dialog(cx: &mut TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut first = repo_with_commits(&["tip1234", "older99"]);
                first.local_only_commits.insert("tip1234".to_string());
                app.repos = vec![first, repo_named("repo-2", "beta")];
                // The user moved the selection after the menu opened.
                app.selected_repo_id = Some("repo-2".to_string());

                app.run_context_action(
                    &ContextAction::CheckoutCommit {
                        repo_id: "repo-1".to_string(),
                        sha: "tip1234".to_string(),
                    },
                    cx,
                );
                match &app.confirm {
                    Some(ConfirmPrompt {
                        action: ConfirmAction::CheckoutCommit { repo_id, sha },
                        ..
                    }) => {
                        assert_eq!(repo_id, "repo-1", "the menu's repository wins");
                        assert_eq!(sha, "tip1234");
                    }
                    other => panic!("expected a checkout confirmation, got {other:?}"),
                }
                app.cancel_confirm(cx);
                assert!(app.confirm.is_none(), "cancel clears the confirmation");

                app.run_context_action(
                    &ContextAction::UndoCommit {
                        repo_id: "repo-1".to_string(),
                    },
                    cx,
                );
                match &app.confirm {
                    Some(ConfirmPrompt {
                        action: ConfirmAction::UndoCommit { repo_id, sha },
                        ..
                    }) => {
                        assert_eq!(repo_id, "repo-1");
                        assert_eq!(sha, "tip1234", "the tip SHA is captured for the confirm");
                    }
                    other => panic!("expected an undo confirmation, got {other:?}"),
                }
                app.cancel_confirm(cx);

                app.run_context_action(
                    &ContextAction::CreateBranchFromCommit {
                        repo_id: "repo-1".to_string(),
                        sha: "tip1234".to_string(),
                    },
                    cx,
                );
                let prompt = app.branch_prompt.as_ref().expect("the branch prompt opens");
                assert_eq!(prompt.repo_id, "repo-1", "the menu's repository is kept");
                assert_eq!(
                    prompt.kind,
                    BranchPromptKind::CreateFromCommit {
                        sha: "tip1234".to_string(),
                        short: "tip1234".to_string(),
                    }
                );
                app.cancel_branch_prompt(cx);
                assert!(app.branch_prompt.is_none(), "cancel clears the prompt");
            });
        });
    }

    #[gpui::test]
    fn undo_confirmation_refuses_a_tip_that_moved(cx: &mut TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut repo = repo_with_commits(&["newtip", "older99"]);
                repo.local_only_commits.insert("newtip".to_string());
                app.repos = vec![repo];
                app.confirm = Some(ConfirmPrompt {
                    title: "Undo commit newtip?".to_string(),
                    body: String::new(),
                    label: "Undo",
                    action: ConfirmAction::UndoCommit {
                        repo_id: "repo-1".to_string(),
                        sha: "staletip".to_string(),
                    },
                });

                app.submit_confirm(cx);

                assert!(app.confirm.is_none(), "the confirmation closes");
                assert!(
                    app.busy_repos.is_empty(),
                    "a moved tip must not start a git operation"
                );
                let toast = app
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
                    .unwrap_or_default();
                assert!(
                    toast.contains("tip moved"),
                    "expected a refusal, got {toast:?}"
                );
            });
        });
    }

    #[gpui::test]
    fn open_commit_menu_gates_rows_from_the_repository_model(cx: &mut TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut repo = repo_with_commits(&["tip1234", "older99"]);
                repo.local_only_commits.insert("tip1234".to_string());
                app.repos = vec![repo];
                let tip = app.repos[0].recent_commits[0].clone();
                let older = app.repos[0].recent_commits[1].clone();

                let flags = |app: &VantageApp| match &app.context_menu {
                    Some(ContextMenu::Commit {
                        sha,
                        can_amend,
                        can_undo,
                        ..
                    }) => (sha.clone(), *can_amend, *can_undo),
                    other => panic!("expected a commit menu, got {other:?}"),
                };

                app.open_commit_menu("repo-1", &tip, 10.0, 20.0, cx);
                assert_eq!(flags(app), ("tip1234".to_string(), true, true));

                app.open_commit_menu("repo-1", &older, 10.0, 20.0, cx);
                assert_eq!(
                    flags(app),
                    ("older99".to_string(), false, false),
                    "only the tip is amendable or undoable"
                );

                // The tip is pushed: neither tip-only row is offered.
                app.repos[0].local_only_commits.clear();
                app.open_commit_menu("repo-1", &tip, 10.0, 20.0, cx);
                assert_eq!(flags(app), ("tip1234".to_string(), false, false));

                // A detached HEAD has no branch tip to undo.
                app.repos[0].is_detached = true;
                app.repos[0]
                    .local_only_commits
                    .insert("tip1234".to_string());
                app.open_commit_menu("repo-1", &tip, 10.0, 20.0, cx);
                let (_, _, can_undo) = flags(app);
                assert!(!can_undo, "a detached HEAD cannot undo");
            });
        });
    }

    #[gpui::test]
    fn detached_banner_offers_the_branch_to_return_to(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos[0].is_detached = true;
                app.repos[0].head_sha = Some("abc1234def5678".to_string());
                app.detached_from
                    .insert("repo-1".to_string(), "main".to_string());
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Commits;
                app.settings.right_panel_open = false;
                cx.notify();
            });
        });
        draw(window);

        assert!(
            window.debug_bounds("detached-banner").is_some(),
            "a detached HEAD shows the banner"
        );
        assert!(
            window.debug_bounds("detached-return").is_some(),
            "the branch the checkout came from is offered"
        );
        assert!(
            window.debug_bounds("detached-switch").is_none(),
            "a known return target replaces the branch-list button"
        );
    }

    #[gpui::test]
    fn detached_banner_without_a_known_branch_switches_to_branches(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos[0].is_detached = true;
                app.repos[0].head_sha = Some("abc1234def5678".to_string());
                app.detached_from.clear();
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Commits;
                app.settings.right_panel_open = false;
                cx.notify();
            });
        });
        draw(window);

        assert!(window.debug_bounds("detached-return").is_none());
        let switch = window
            .debug_bounds("detached-switch")
            .expect("the branch-list button is drawn");
        window.simulate_click(switch.center(), Modifiers::none());
        draw(window);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).inspector_tab),
            InspectorTab::Branches,
            "without a known return target the banner opens the branch list"
        );
    }

    #[gpui::test]
    fn rebase_confirmation_explains_the_rewrite(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-1", "alpha")];
                app.ask_rebase_branch("repo-1", "feature", cx);

                let prompt = app.confirm.clone().expect("rebase asks for confirmation");
                assert_eq!(prompt.title, "Rebase main onto feature?");
                assert!(
                    prompt.body.contains("rewrites history"),
                    "the confirmation must explain the rewrite: {}",
                    prompt.body
                );
                assert!(
                    prompt.body.contains("force push"),
                    "the confirmation warns about the force push: {}",
                    prompt.body
                );
                assert!(matches!(
                    prompt.action,
                    ConfirmAction::RebaseBranch { ref target, .. } if target == "feature"
                ));
            });
        });
    }

    #[gpui::test]
    fn rebase_is_refused_while_another_operation_runs(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut repo = repo_named("repo-1", "alpha");
                repo.operation = Some(OperationKind::Merge);
                app.repos = vec![repo];

                app.ask_rebase_branch("repo-1", "feature", cx);

                assert!(
                    app.confirm.is_none(),
                    "a second history rewrite must not start"
                );
                let toast = app
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
                    .unwrap_or_default();
                assert!(
                    toast.contains("operation in progress"),
                    "expected an explanation, got {toast:?}"
                );
            });
        });
    }

    #[gpui::test]
    fn abort_names_the_operation_in_progress_before_a_paused_squash_merge(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut repo = repo_named("repo-1", "alpha");
                repo.operation = Some(OperationKind::Rebase);
                app.repos = vec![repo];
                app.pending_squash_merges.insert(
                    "repo-1".to_string(),
                    PendingSquashMerge {
                        repo_id: "repo-1".to_string(),
                        branch: "feature".to_string(),
                        message: "Squash merge feature into main".to_string(),
                    },
                );

                app.ask_abort_operation("repo-1", cx);

                let prompt = app.confirm.clone().expect("abort asks for confirmation");
                assert_eq!(
                    prompt.title, "Abort the rebase?",
                    "the running operation owns the tree, not the squash bookkeeping"
                );
            });
        });
    }

    #[gpui::test]
    fn squash_confirmation_shows_the_prepared_message(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-1", "alpha")];
                app.open_squash_merge_confirm(
                    "repo-1",
                    SquashMergePlan {
                        branch: "feature".to_string(),
                        current: "main".to_string(),
                        commit_count: 2,
                        message: "Squash merge feature into main\n\n- feat: one\n- fix: two"
                            .to_string(),
                    },
                    cx,
                );

                let prompt = app.confirm.clone().expect("squash asks for confirmation");
                assert_eq!(prompt.title, "Squash merge feature into main?");
                assert!(prompt.body.contains("2 commits become one commit"));
                assert!(prompt.body.contains("- feat: one"));
                assert!(prompt.body.contains("- fix: two"));
                assert!(matches!(
                    prompt.action,
                    ConfirmAction::SquashMergeBranch { ref branch, .. } if branch == "feature"
                ));
            });
        });
    }

    #[gpui::test]
    fn squash_and_move_prompts_prefill_validate_and_refuse_bad_rows(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut repo = repo_with_commits(&["aaa1111", "bbb2222", "ccc3333"]);
                repo.has_remote = false;
                app.repos = vec![repo];
                app.selected_repo_id = Some("repo-1".to_string());

                // Squash opens with the newest subject and a list of the range.
                app.ask_squash_commits("repo-1", "bbb2222", cx);
                assert!(app.squash_prompt.is_some(), "the squash dialog opens");
                assert_eq!(app.squash_summary.value, "subject of aaa1111");
                assert_eq!(
                    app.squash_body.value,
                    "Squashed commits:\n- bbb2222 subject of bbb2222\n- aaa1111 subject of aaa1111"
                );

                // An empty summary keeps the dialog open with an inline error.
                app.squash_summary.set("   ");
                app.submit_squash_prompt(cx);
                assert!(app.busy_repos.is_empty(), "nothing runs with no summary");
                let error = app
                    .squash_prompt
                    .as_ref()
                    .and_then(|prompt| prompt.error.clone())
                    .unwrap_or_default();
                assert!(
                    error.contains("empty"),
                    "expected an inline error, got {error:?}"
                );

                app.cancel_squash_prompt(cx);
                assert!(app.squash_prompt.is_none());
                assert!(app.squash_summary.value.is_empty());
                assert!(app.squash_body.value.is_empty());

                // Move opens a confirmation for a local middle commit.
                app.ask_move_commit("repo-1", "bbb2222", true, cx);
                let confirm = app.confirm.as_ref().expect("move confirm opens");
                assert!(confirm.title.contains("bbb2222"));
                assert!(matches!(
                    confirm.action,
                    ConfirmAction::MoveCommit { up: true, .. }
                ));
                app.cancel_confirm(cx);

                // The newest commit cannot move up; it is refused before a
                // confirmation is shown.
                app.ask_move_commit("repo-1", "aaa1111", true, cx);
                assert!(app.confirm.is_none());
                let toast = app
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
                    .unwrap_or_default();
                assert!(toast.contains("cannot move up"), "toast: {toast}");
            });
        });
    }

    #[gpui::test]
    fn commit_selection_supports_single_shift_click_checkbox_and_clear(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let repo = repo_with_commits(&["ccc", "bbb", "aaa"]);
                app.repos = vec![repo.clone()];

                app.select_commit(&repo, "ccc", false, cx);
                assert_eq!(app.selected_commit_shas(&repo), vec!["ccc"]);

                app.select_commit(&repo, "aaa", true, cx);
                assert_eq!(
                    app.selected_commit_shas(&repo),
                    vec!["aaa", "bbb", "ccc"],
                    "the selection is ordered oldest first for replay and diffing"
                );

                app.toggle_commit_selected(&repo, "bbb", cx);
                assert_eq!(app.selected_commit_shas(&repo), vec!["aaa", "ccc"]);

                app.clear_commit_selection(cx);
                assert!(app.commit_selection.is_none());
                assert!(app.selected_commit_shas(&repo).is_empty());
            });
        });
    }

    #[gpui::test]
    fn cherry_pick_prompt_uses_selection_oldest_first_and_stays_open_on_empty_new_branch(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let repo = repo_with_commits(&["ccc", "bbb", "aaa"]);
                app.repos = vec![repo.clone()];
                app.selected_repo_id = Some("repo-1".to_string());

                app.select_commit(&repo, "ccc", false, cx);
                app.select_commit(&repo, "bbb", true, cx);
                app.open_cherry_pick_for_commit("repo-1", "bbb", cx);
                let prompt = app
                    .cherry_prompt
                    .clone()
                    .expect("the commit menu opens the dialog");
                assert_eq!(
                    prompt.shas,
                    vec!["bbb", "ccc"],
                    "the selected range is passed oldest first"
                );

                app.set_cherry_target(CherryPickTargetChoice::NewBranch, cx);
                app.selected_repo_id = Some("repo-2".to_string());
                app.submit_cherry_prompt(cx);
                assert!(
                    app.cherry_prompt.is_some(),
                    "an empty new-branch name keeps the dialog open"
                );
                assert!(
                    app.toast
                        .as_ref()
                        .is_some_and(|toast| toast.message.contains("branch name")),
                    "the user is told to type a name"
                );

                // Clicking a commit outside the selection acts on just it.
                app.cancel_cherry_prompt(cx);
                app.open_cherry_pick_for_commit("repo-1", "aaa", cx);
                assert_eq!(app.cherry_prompt.as_ref().unwrap().shas, vec!["aaa"]);
            });
        });
    }

    #[gpui::test]
    fn operation_banner_offers_continue_and_abort_confirm(cx: &mut gpui::TestAppContext) {
        let mut repo = repo_with_commits(&["aaa1111"]);
        repo.operation = Some(OperationKind::CherryPick);
        repo.uncommitted_files = vec![ChangedFile {
            path: "conflict.txt".to_string(),
            status: FileChangeStatus::Conflicted,
            additions: 0,
            deletions: 0,
            staged: false,
            orig_path: None,
            diff_preview: Vec::new(),
            preview_truncated: false,
            lfs: false,
            submodule: false,
        }];
        let (app, window) = open_test_window(cx, vec![repo]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                cx.notify();
            });
        });
        draw(window);

        assert!(
            window.debug_bounds("operation-banner").is_some(),
            "the in-progress banner is visible in the workbench"
        );
        assert!(window.debug_bounds("operation-banner-continue").is_some());
        let abort = window
            .debug_bounds("operation-banner-abort")
            .expect("abort control is drawn");
        window.simulate_click(abort.center(), Modifiers::none());
        draw(window);

        let action = window.update(|_window, cx| {
            app.read(cx)
                .confirm
                .as_ref()
                .map(|prompt| prompt.action.clone())
        });
        assert!(
            matches!(action, Some(ConfirmAction::AbortOperation { .. })),
            "Abort asks for confirmation before rolling back"
        );
    }

    #[test]
    fn a_clean_tree_can_reach_the_reset_confirmation() {
        assert_eq!(reset_refusal(&repo_with(Vec::new())), None);
    }

    #[gpui::test]
    fn destructive_prompts_can_be_turned_off(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![
                    repo_with(vec![file("src/a.rs", false)]),
                    repo_named("repo-2", "beta"),
                ];
                app.selected_repo_id = Some("repo-1".to_string());

                // Discard: the prompt is the default.
                app.settings.confirm_discard = true;
                app.ask_discard_repo("repo-1", cx);
                assert!(app.confirm.is_some(), "discard asks first");
                app.cancel_confirm(cx);

                app.settings.confirm_discard = false;
                app.ask_discard_repo("repo-1", cx);
                assert!(app.confirm.is_none(), "discard runs without a prompt");
                assert!(app.busy_repos.contains_key("repo-1"));
                app.busy_repos.clear();

                // Reset.
                app.selected_repo_id = Some("repo-2".to_string());
                app.settings.confirm_reset = true;
                app.ask_reset_commit("repo-2", "abc1234", cx);
                assert!(app.confirm.is_some(), "reset asks first");
                app.cancel_confirm(cx);

                app.settings.confirm_reset = false;
                app.ask_reset_commit("repo-2", "abc1234", cx);
                assert!(app.confirm.is_none(), "reset runs without a prompt");
                assert!(app.busy_repos.contains_key("repo-2"));
                app.busy_repos.clear();

                // Branch delete: the first prompt can be skipped, but a force
                // delete stays behind its own confirmation.
                app.settings.confirm_branch_delete = true;
                app.request_branch_delete("repo-2", "feature".to_string(), cx);
                assert!(app.branch_prompt.is_some(), "delete asks first");
                app.cancel_branch_prompt(cx);

                app.settings.confirm_branch_delete = false;
                app.request_branch_delete("repo-2", "feature".to_string(), cx);
                assert!(app.branch_prompt.is_none(), "delete runs without a prompt");
                assert!(app.busy_repos.contains_key("repo-2"));
            });
        });
    }

    #[gpui::test]
    fn identity_scope_stays_on_the_layer_the_user_chose(cx: &mut gpui::TestAppContext) {
        let dir = temp_state_dir("identity_scope");
        let repo_path = dir.join("repo");
        std::fs::create_dir_all(&repo_path).unwrap();
        assert!(std::process::Command::new("git")
            .arg("init")
            .arg("-q")
            .arg(&repo_path)
            .status()
            .expect("git init")
            .success());
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let repo = backend.add_repo(repo_path.to_str().unwrap()).unwrap();
        backend
            .write_identity(
                Some(&repo.id),
                IdentityScope::Repo,
                Some("Local Author"),
                Some("local@example.com"),
            )
            .unwrap();
        let id = repo.id.clone();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo];
                app.selected_repo_id = Some(id);
                app.open_settings(cx);
                assert_eq!(app.settings_identity_scope, IdentityScope::Repo);

                app.set_settings_identity_scope(IdentityScope::Global, cx);
                app.reload_settings_identity(cx);
                assert_eq!(
                    app.settings_identity_scope,
                    IdentityScope::Global,
                    "a reload must not jump back to the repository scope"
                );
            });
        });
        std::fs::remove_dir_all(&dir).ok();
    }

    // ---- keyboard context and dialog focus -------------------------------

    fn list_repo(id: &str, name: &str, minutes: i64) -> Repository {
        let mut repo = repo_with(vec![file("src/lib.rs", false)]);
        repo.id = id.to_string();
        repo.name = name.to_string();
        repo.last_activity_minutes = minutes;
        repo
    }

    fn open_test_window(
        cx: &mut TestAppContext,
        repos: Vec<Repository>,
    ) -> (gpui::Entity<VantageApp>, &mut VisualTestContext) {
        let app = cx.new(VantageApp::new);
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.update(|_window, cx| crate::menu::install(cx, app.clone()));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos = repos;
                app.selected_repo_id = None;
                app.settings.right_panel_open = false;
                cx.notify();
            });
        });
        (app, window)
    }

    fn draw(window: &mut VisualTestContext) {
        window.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
    }

    fn focused(window: &mut VisualTestContext, handle: &FocusHandle) -> bool {
        window.update(|window, _cx| handle.is_focused(window))
    }

    fn selected(window: &mut VisualTestContext, app: &gpui::Entity<VantageApp>) -> Option<String> {
        window.update(|_window, cx| app.read(cx).selected_repo_id.clone())
    }

    #[gpui::test]
    fn arrows_in_a_text_field_leave_the_repository_selection_alone(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
            ],
        );
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.settings.right_panel_open = false;
                cx.notify();
            });
        });
        draw(window);

        let message = window.update(|_window, cx| app.read(cx).field_focus(FieldId::CommitMessage));
        window.update(|window, cx| window.focus(&message, cx));
        draw(window);
        assert!(focused(window, &message), "the message field is focused");

        window.simulate_keystrokes("down up");
        assert_eq!(
            selected(window, &app),
            Some("repo-1".to_string()),
            "arrow keys while editing must not walk the repository list"
        );

        window.simulate_keystrokes("a->a b->b");
        assert_eq!(
            window.update(|_window, cx| app.read(cx).composer().message.value.clone()),
            "ab",
            "typed characters land in the focused field"
        );
        assert_eq!(
            selected(window, &app),
            Some("repo-1".to_string()),
            "typing never changes the selection"
        );
    }

    #[gpui::test]
    fn enter_in_a_modal_field_does_not_open_the_repository(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
            ],
        );
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.open_add_modal(cx);
            });
        });
        draw(window);

        let path = window.update(|_window, cx| app.read(cx).field_focus(FieldId::ModalPath));
        assert!(focused(window, &path), "the path field opens focused");

        window.simulate_keystrokes("enter");
        let (error, panel_open) = window.update(|_window, cx| {
            let app = app.read(cx);
            (app.modal_error.clone(), app.settings.right_panel_open)
        });
        assert!(
            error.is_some(),
            "Enter belongs to the field (it asks for a path) and must not open a repository"
        );
        assert!(!panel_open, "no repository view action ran");
    }

    #[gpui::test]
    fn repository_list_keeps_arrow_and_enter_navigation(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
                list_repo("repo-3", "gamma", 2),
            ],
        );
        draw(window);

        let list = window.update(|_window, cx| app.read(cx).repo_list_focus());
        assert!(
            focused(window, &list),
            "an empty selection focuses the list so the keyboard works"
        );

        window.simulate_keystrokes("down");
        assert_eq!(selected(window, &app), Some("repo-1".to_string()));
        window.simulate_keystrokes("down");
        assert_eq!(selected(window, &app), Some("repo-2".to_string()));
        window.simulate_keystrokes("up");
        assert_eq!(selected(window, &app), Some("repo-1".to_string()));

        window.simulate_keystrokes("enter");
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).workbench_open()),
            "Enter opens the highlighted repository's workbench"
        );
        assert!(
            window.debug_bounds("workbench").is_some(),
            "the workbench replaces the dashboard"
        );
    }

    #[gpui::test]
    fn clicking_a_tile_opens_the_workbench(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
                list_repo("repo-3", "gamma", 2),
            ],
        );
        draw(window);

        let name = window
            .debug_bounds("repo-tile-name-repo-2")
            .expect("the second tile's name is drawn");
        window.simulate_click(name.center(), Modifiers::none());
        draw(window);

        assert_eq!(selected(window, &app), Some("repo-2".to_string()));
        assert!(
            window.update(|_window, cx| app.read(cx).workbench_open()),
            "clicking a tile's identity header opens the full-screen workbench"
        );
        assert!(
            !window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "the tile click must not open the details drawer"
        );
        assert!(
            window.debug_bounds("workbench").is_some(),
            "the workbench replaces the dashboard"
        );
        assert!(
            window.debug_bounds("repo-drawer-overlay").is_none(),
            "no drawer shell paints over the workbench"
        );

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            !window.update(|_window, cx| app.read(cx).workbench_open()),
            "Escape leaves the workbench"
        );
        assert!(
            window.debug_bounds("repo-tiles-dashboard").is_some(),
            "Escape returns to the overview"
        );
        assert_eq!(selected(window, &app), None);

        let detail = window
            .debug_bounds("repo-tile-detail-repo-2")
            .expect("the second tile's detail row is drawn");
        window.simulate_click(detail.center(), Modifiers::none());
        draw(window);
        assert!(
            !window.update(|_window, cx| app.read(cx).workbench_open()),
            "clicking the lower part of a tile must not open the workbench"
        );
        assert!(
            !window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "clicking the lower part of a tile must not open the drawer"
        );
        assert_eq!(
            selected(window, &app),
            None,
            "the card body around the controls no longer selects or opens the repository"
        );
    }

    #[gpui::test]
    fn clicking_a_tile_footer_icon_opens_the_details_drawer(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
            ],
        );
        draw(window);

        let icon = window
            .debug_bounds("repo-tile-workspace-repo-2")
            .expect("the second tile's panel icon is drawn");
        window.simulate_click(icon.center(), Modifiers::none());
        draw(window);

        assert_eq!(selected(window, &app), Some("repo-2".to_string()));
        assert!(
            window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "the footer panel icon opens the details drawer"
        );
        assert!(
            !window.update(|_window, cx| app.read(cx).workbench_open()),
            "the drawer must not switch the dashboard to the Changes workbench"
        );
        assert!(
            window.debug_bounds("repo-drawer-overlay").is_some(),
            "the drawer shell paints over the tile grid"
        );
        assert!(
            window.debug_bounds("repo-tile-grid").is_some(),
            "the overview stays behind the drawer"
        );

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            !window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "Escape dismisses the drawer"
        );
        assert_eq!(
            selected(window, &app),
            None,
            "the selection ring is cleared with the drawer"
        );
    }

    #[gpui::test]
    fn clicking_the_scrim_outside_the_drawer_dismisses_it(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
            ],
        );
        draw(window);

        let icon = window
            .debug_bounds("repo-tile-workspace-repo-2")
            .expect("the second tile's panel icon is drawn");
        window.simulate_click(icon.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "the footer panel icon opens the drawer"
        );

        // The first tile sits under the scrim, left of the drawer: the scrim
        // must dismiss the drawer instead of letting the press reach the
        // dashboard underneath.
        let outside = window
            .debug_bounds("repo-tile-repo-1")
            .expect("the first tile is drawn")
            .center();
        let drawer = window
            .debug_bounds("repo-drawer")
            .expect("the drawer card is drawn");
        let window_bounds = window.update(|window, _cx| window.bounds());
        assert_eq!(
            drawer.origin.y, window_bounds.origin.y,
            "the drawer is flush with the window top"
        );
        assert_eq!(
            drawer.origin.x + drawer.size.width,
            window_bounds.origin.x + window_bounds.size.width,
            "the drawer is flush with the window right"
        );
        assert_eq!(
            drawer.origin.y + drawer.size.height,
            window_bounds.origin.y + window_bounds.size.height,
            "the drawer is flush with the window bottom"
        );
        assert!(
            !drawer.contains(&outside),
            "the click point must be clearly outside the drawer"
        );

        window.simulate_click(outside, Modifiers::none());
        draw(window);
        assert!(
            !window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "clicking the scrim outside the drawer dismisses it"
        );
    }

    #[gpui::test]
    fn clicking_inside_the_drawer_keeps_it_open(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        let icon = window
            .debug_bounds("repo-tile-workspace-repo-1")
            .expect("the tile's panel icon is drawn");
        window.simulate_click(icon.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "the footer panel icon opens the drawer"
        );

        // Header padding: inside the card but not on any control.
        let drawer = window
            .debug_bounds("repo-drawer")
            .expect("the drawer card is drawn");
        let header_padding = drawer.origin + point(px(6.0), px(6.0));
        assert!(drawer.contains(&header_padding));
        window.simulate_click(header_padding, Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "a click on the drawer's own background must not dismiss it"
        );

        // The body (a scroll area over non-interactive rows) is inside the
        // card too, and must not fall through to the scrim either.
        window.simulate_click(drawer.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "a click on the drawer body keeps the drawer open"
        );

        // Close is the one in-drawer control that dismisses it. It is a 30x30
        // button in the header's top-right corner (16px padding), and the
        // drawer has no debug selector of its own on that button.
        let close = point(
            drawer.origin.x + drawer.size.width - px(31.0),
            drawer.origin.y + px(31.0),
        );
        window.simulate_click(close, Modifiers::none());
        draw(window);
        assert!(
            !window.update(|_window, cx| app.read(cx).repo_drawer_open),
            "the close button dismisses the drawer"
        );
    }

    #[gpui::test]
    fn right_clicking_a_tile_opens_the_repo_menu_without_opening_the_drawer(
        cx: &mut TestAppContext,
    ) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha-service", 0)]);
        draw(window);

        let tile = window
            .debug_bounds("repo-tile-repo-1")
            .expect("the tile is drawn");
        window.simulate_mouse_down(tile.center(), MouseButton::Right, Modifiers::none());
        draw(window);

        let (menu_open, drawer_open, workbench_open) = window.update(|_window, cx| {
            let app = app.read(cx);
            (
                matches!(app.context_menu, Some(crate::app::ContextMenu::Repo { .. })),
                app.repo_drawer_open,
                app.workbench_open(),
            )
        });
        assert!(menu_open, "right-click opens the repository menu");
        assert!(!drawer_open, "the menu is not a tile click");
        assert!(!workbench_open, "the menu must not open the workbench");
    }

    #[gpui::test]
    fn repository_tiles_show_their_repository_name(cx: &mut TestAppContext) {
        let (_app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha-service", 0),
                list_repo(
                    "repo-2",
                    "a-really-long-repository-name-that-must-truncate-in-the-tile",
                    1,
                ),
            ],
        );
        draw(window);

        for id in ["repo-1", "repo-2"] {
            let tile_selector: &'static str = Box::leak(format!("repo-tile-{id}").into_boxed_str());
            let name_selector: &'static str =
                Box::leak(format!("repo-tile-name-{id}").into_boxed_str());
            let text_selector: &'static str =
                Box::leak(format!("repo-tile-name-text-{id}").into_boxed_str());
            let tile = window
                .debug_bounds(tile_selector)
                .unwrap_or_else(|| panic!("the tile for {id} is drawn"));
            let name = window
                .debug_bounds(name_selector)
                .unwrap_or_else(|| panic!("the name for {id} is drawn"));
            let text = window
                .debug_bounds(text_selector)
                .unwrap_or_else(|| panic!("the name text for {id} is drawn"));

            assert!(
                name.size.width > px(0.0) && name.size.height > px(0.0),
                "the repository name must have visible bounds, got {name:?}"
            );
            assert!(
                text.size.width > px(0.0) && text.size.height > px(0.0),
                "the repository name text must have visible bounds, got {text:?}"
            );
            for (label, bounds) in [("name", name), ("name text", text)] {
                assert!(
                    bounds.origin.x >= tile.origin.x
                        && bounds.origin.y >= tile.origin.y
                        && bounds.origin.x + bounds.size.width <= tile.origin.x + tile.size.width
                        && bounds.origin.y + bounds.size.height <= tile.origin.y + tile.size.height,
                    "the {label} {bounds:?} must sit inside its tile {tile:?}"
                );
            }
        }
    }

    #[gpui::test]
    fn the_overview_offers_pull_all_only_when_several_repos_are_behind(cx: &mut TestAppContext) {
        let mut one = list_repo("repo-1", "alpha", 0);
        one.behind_count = 2;
        let (app, window) = open_test_window(cx, vec![one]);
        draw(window);
        assert!(
            window.debug_bounds("overview-pull-all").is_none(),
            "one behind repository already has its own Pull button"
        );

        let mut two = list_repo("repo-2", "beta", 1);
        two.behind_count = 1;
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos.push(two);
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("overview-pull-all").is_some(),
            "two behind repositories offer a batch pull"
        );
    }

    #[gpui::test]
    fn cmd_k_focuses_the_inventory_search_and_typing_filters_rows(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha-service", 0),
                list_repo("repo-2", "beta-ui", 1),
            ],
        );
        draw(window);

        let search = window.update(|_window, cx| app.read(cx).field_focus(FieldId::RepoSearch));
        window.simulate_keystrokes("cmd-k");
        draw(window);
        assert!(focused(window, &search), "⌘K focuses the inventory search");
        assert!(
            window.debug_bounds("repo-tiles-dashboard").is_some(),
            "the dashboard is the active surface"
        );

        window.simulate_keystrokes("b e t a");
        let matches = window.update(|_window, cx| {
            app.read(cx)
                .filtered_repos()
                .iter()
                .map(|repo| repo.id.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(matches, vec!["repo-2".to_string()]);

        window.simulate_keystrokes("cmd-a z e t a");
        draw(window);
        assert!(
            window.debug_bounds("repo-tiles-no-matches").is_some(),
            "a query that matches nothing shows the search empty state"
        );

        window.simulate_keystrokes("escape");
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).repo_search.value.clone()),
            "",
            "Escape clears the search"
        );
        let list = window.update(|_window, cx| app.read(cx).repo_list_focus());
        assert!(
            focused(window, &list),
            "Escape hands the keyboard back to the list"
        );
        assert_eq!(
            window.update(|_window, cx| app.read(cx).filtered_repos().len()),
            2,
            "clearing the search restores both rows"
        );
    }

    #[gpui::test]
    fn arrow_navigation_walks_the_repository_tiles(cx: &mut TestAppContext) {
        let repos: Vec<Repository> = (0..20)
            .map(|index| {
                list_repo(
                    &format!("repo-{index}"),
                    &format!("repository-{index:02}"),
                    index,
                )
            })
            .collect();
        let (app, window) = open_test_window(cx, repos);
        draw(window);

        for _ in 0..20 {
            window.simulate_keystrokes("down");
        }
        draw(window);

        assert_eq!(selected(window, &app), Some("repo-19".to_string()));
        let list = window.update(|_window, cx| app.read(cx).repo_list_focus());
        assert!(
            focused(window, &list),
            "the tile grid keeps the list keyboard context"
        );
    }

    #[gpui::test]
    fn opening_a_workspace_shows_the_workbench_without_the_details_panel(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.open_workspace("repo-1".to_string(), cx));
        });
        draw(window);

        assert!(
            window.debug_bounds("workbench").is_some(),
            "the ruleset replaces the inventory table"
        );
        assert!(window.debug_bounds("workbench-changes").is_some());
        assert!(window.debug_bounds("workbench-empty-canvas").is_some());
        assert!(
            !window.update(|_window, cx| app.read(cx).settings.right_panel_open),
            "the workbench owns the canvas, so the details panel stays closed"
        );

        let row: &'static str =
            Box::leak(format!("workbench-file-{}", "src/lib.rs").into_boxed_str());
        let bounds = window
            .debug_bounds(row)
            .expect("the changed file is listed in the index column");
        window.simulate_click(bounds.center(), Modifiers::none());
        draw(window);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).expanded_file.clone()),
            Some("src/lib.rs".to_string())
        );
        assert!(
            window.debug_bounds("workbench-canvas").is_some(),
            "selecting a file swaps the empty state for its patch"
        );
    }

    fn preview_line(text: &str) -> crate::model::PreviewLine {
        crate::model::PreviewLine {
            kind: crate::model::PreviewKind::Context,
            old_line: Some(1),
            new_line: Some(1),
            text: text.to_string(),
        }
    }

    /// Open the workbench on a file whose diff has searchable text.
    fn open_preview_workbench<'a>(
        cx: &'a mut TestAppContext,
        lines: &[&str],
    ) -> (gpui::Entity<VantageApp>, &'a mut VisualTestContext) {
        let mut repo = list_repo("repo-1", "alpha", 0);
        repo.uncommitted_files = vec![file("src/lib.rs", false)];
        repo.uncommitted_files[0].diff_preview =
            lines.iter().map(|text| preview_line(text)).collect();
        let (app, window) = open_test_window(cx, vec![repo]);
        draw(window);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.open_workspace("repo-1".to_string(), cx);
                // Select the file without asking the backend for a patch: the
                // fixture repo has no git path, and search reads the scan's
                // own preview until an on-demand one lands.
                app.expanded_file = Some("src/lib.rs".to_string());
                cx.notify();
            });
        });
        draw(window);
        (app, window)
    }

    #[gpui::test]
    fn diff_controls_toggle_whitespace_and_context(cx: &mut TestAppContext) {
        let (app, window) = open_preview_workbench(cx, &["fn one() {}"]);

        let whitespace = window
            .debug_bounds("diff-whitespace-toggle")
            .expect("the whitespace chip is part of the diff controls");
        window.simulate_click(whitespace.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).settings.diff_ignore_whitespace),
            "the chip flips the persisted setting"
        );

        let context = window
            .debug_bounds("diff-context-10")
            .expect("the 10-line context chip");
        window.simulate_click(context.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).settings.diff_context),
            DiffContext::Expanded
        );

        let whole = window
            .debug_bounds("diff-context-all")
            .expect("the whole-file context chip");
        window.simulate_click(whole.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).settings.diff_context),
            DiffContext::WholeFile
        );

        // Toggling back is the same path, not a one-way switch.
        window.simulate_click(whitespace.center(), Modifiers::none());
        draw(window);
        assert!(!window.update(|_window, cx| app.read(cx).settings.diff_ignore_whitespace));
    }

    #[gpui::test]
    fn diff_view_toggles_between_unified_and_split(cx: &mut TestAppContext) {
        let (app, window) = open_preview_workbench(cx, &["fn one() {}", "let x = 1;"]);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).settings.diff_view),
            DiffView::Unified
        );
        assert!(
            window.debug_bounds("diff-body-unified").is_some(),
            "the default canvas is unified"
        );

        let split = window
            .debug_bounds("diff-view-split")
            .expect("the split chip is part of the diff controls");
        window.simulate_click(split.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).settings.diff_view),
            DiffView::Split,
            "the chip flips the persisted setting"
        );
        assert!(
            window.debug_bounds("diff-body-split").is_some(),
            "the canvas renders side-by-side rows"
        );

        let unified = window
            .debug_bounds("diff-view-unified")
            .expect("the unified chip is part of the diff controls");
        window.simulate_click(unified.center(), Modifiers::none());
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).settings.diff_view),
            DiffView::Unified
        );
    }

    #[gpui::test]
    fn cmd_f_focuses_the_diff_search_and_enter_steps_matches(cx: &mut TestAppContext) {
        let (app, window) =
            open_preview_workbench(cx, &["fn one() {}", "let x = 1;", "fn two() {}"]);

        window.simulate_keystrokes("cmd-f");
        draw(window);
        let search = window.update(|_window, cx| app.read(cx).field_focus(FieldId::DiffSearch));
        assert!(
            focused(window, &search),
            "⌘F puts the caret in the in-diff search"
        );
        assert!(
            window.debug_bounds("diff-search-field").is_some(),
            "the search field is rendered in the controls bar"
        );

        window.simulate_keystrokes("f n");
        draw(window);
        window.update(|_window, cx| {
            let app = app.read(cx);
            assert_eq!(app.diff_search.value, "fn");
            assert_eq!(app.diff_matches().len(), 2);
        });

        window.simulate_keystrokes("enter");
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).diff_search_current),
            1,
            "Enter moves to the next match"
        );

        window.simulate_keystrokes("shift-enter");
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).diff_search_current),
            0,
            "Shift+Enter wraps back to the previous match"
        );

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(window.update(|_window, cx| app.read(cx).diff_search.value.is_empty()));
    }

    #[gpui::test]
    fn changes_filter_narrows_the_file_list_and_clearing_restores_it(cx: &mut TestAppContext) {
        let mut repo = list_repo("repo-1", "alpha", 0);
        repo.uncommitted_files = vec![file("src/alpha.rs", false), file("src/beta.rs", false)];
        let (app, window) = open_test_window(cx, vec![repo]);
        draw(window);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.open_workspace("repo-1".to_string(), cx));
        });
        draw(window);

        let filter = window
            .debug_bounds("changes-filter-field")
            .expect("the file filter is pinned above the groups");
        window.simulate_click(filter.center(), Modifiers::none());
        draw(window);
        window.simulate_keystrokes("a l p h a");
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).changes_filter.value.clone()),
            "alpha"
        );

        // A query with no hits shows the hint; GPUI's test debug bounds
        // accumulate across frames, so absence of a row is asserted through
        // the hint rather than by a missing selector.
        window.simulate_keystrokes("z z z");
        draw(window);
        assert!(
            window.debug_bounds("changes-filter-empty").is_some(),
            "a filter that matches nothing says so"
        );

        let clear = window
            .debug_bounds("changes-filter-clear")
            .expect("the clear button appears with a filter");
        window.simulate_click(clear.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).changes_filter.value.is_empty()),
            "the clear button empties the filter"
        );
    }

    /// One changed file whose preview has two hunks with context, so line
    /// selection has something to skip.
    fn repo_with_selectable_diff() -> Repository {
        let mut changed = file("src/lib.rs", false);
        changed.diff_preview = vec![
            PreviewLine {
                kind: PreviewKind::Hunk,
                old_line: None,
                new_line: None,
                text: "@@ -1,3 +1,3 @@".to_string(),
            },
            PreviewLine {
                kind: PreviewKind::Context,
                old_line: Some(1),
                new_line: Some(1),
                text: "keep".to_string(),
            },
            PreviewLine {
                kind: PreviewKind::Removed,
                old_line: Some(2),
                new_line: None,
                text: "old".to_string(),
            },
            PreviewLine {
                kind: PreviewKind::Added,
                old_line: None,
                new_line: Some(2),
                text: "new".to_string(),
            },
            PreviewLine {
                kind: PreviewKind::Hunk,
                old_line: None,
                new_line: None,
                text: "@@ -10,2 +10,2 @@".to_string(),
            },
            PreviewLine {
                kind: PreviewKind::Added,
                old_line: None,
                new_line: Some(10),
                text: "more".to_string(),
            },
            PreviewLine {
                kind: PreviewKind::Removed,
                old_line: Some(11),
                new_line: None,
                text: "gone".to_string(),
            },
        ];
        repo_with(vec![changed])
    }

    fn selected_lines(
        window: &mut VisualTestContext,
        app: &gpui::Entity<VantageApp>,
    ) -> Vec<usize> {
        window.update(|_window, cx| {
            app.read(cx)
                .line_selection
                .as_ref()
                .map(|selection| selection.lines.iter().copied().collect())
                .unwrap_or_default()
        })
    }

    fn center_of(window: &mut VisualTestContext, selector: String) -> gpui::Point<gpui::Pixels> {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        window
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"))
            .center()
    }

    #[gpui::test]
    fn diff_lines_are_selected_with_click_shift_click_and_hunk_click(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![repo_with_selectable_diff()]);
        draw(window);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                // No engine: the scan's own preview stands in for the
                // on-demand read, so the diff is drawn synchronously.
                app.backend = None;
                app.open_workspace("repo-1".to_string(), cx);
            });
        });
        draw(window);

        let file_row = center_of(window, "workbench-file-src/lib.rs".to_string());
        window.simulate_click(file_row, Modifiers::none());
        draw(window);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).expanded_file.clone()),
            Some("src/lib.rs".to_string())
        );
        assert!(window.debug_bounds("workbench-canvas").is_some());

        // Context lines are not selectable: they carry no patch side.
        let context = center_of(window, "workbench-diff-line-1".to_string());
        window.simulate_click(context, Modifiers::none());
        draw(window);
        assert!(selected_lines(window, &app).is_empty());

        let removed = center_of(window, "workbench-diff-line-2".to_string());
        window.simulate_click(removed, Modifiers::none());
        draw(window);
        assert_eq!(selected_lines(window, &app), vec![2]);
        assert!(
            window.debug_bounds("workbench-lines-apply").is_some(),
            "a selection reveals the line actions"
        );

        let added = center_of(window, "workbench-diff-line-5".to_string());
        window.simulate_click(added, Modifiers::shift());
        draw(window);
        assert_eq!(
            selected_lines(window, &app),
            vec![2, 3, 5],
            "shift-click extends to the range, skipping hunk headers and context"
        );

        let hunk = center_of(window, "workbench-diff-hunk-4".to_string());
        window.simulate_click(hunk, Modifiers::none());
        draw(window);
        assert_eq!(
            selected_lines(window, &app),
            vec![2, 3, 5, 6],
            "clicking a hunk header adds all of its changed lines"
        );
        window.simulate_click(hunk, Modifiers::none());
        draw(window);
        assert_eq!(
            selected_lines(window, &app),
            vec![2, 3],
            "clicking it again clears that hunk"
        );

        let clear = center_of(window, "workbench-lines-clear".to_string());
        window.simulate_click(clear, Modifiers::none());
        draw(window);
        assert!(selected_lines(window, &app).is_empty());
    }

    #[gpui::test]
    fn discarding_selected_lines_asks_first_and_keeps_the_request(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![repo_with_selectable_diff()]);
        draw(window);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.backend = None;
                app.open_workspace("repo-1".to_string(), cx);
            });
        });
        draw(window);

        let file_row = center_of(window, "workbench-file-src/lib.rs".to_string());
        window.simulate_click(file_row, Modifiers::none());
        draw(window);

        let removed = center_of(window, "workbench-diff-line-2".to_string());
        window.simulate_click(removed, Modifiers::none());
        draw(window);

        let discard = center_of(window, "workbench-lines-discard".to_string());
        window.simulate_click(discard, Modifiers::none());
        draw(window);

        let prompt = window
            .update(|_window, cx| app.read(cx).confirm.clone())
            .expect("discarding lines goes through the confirmation pattern");
        assert_eq!(prompt.label, "Discard lines");
        match prompt.action {
            ConfirmAction::DiscardLines {
                repo_id,
                path,
                selection,
            } => {
                assert_eq!(repo_id, "repo-1");
                assert_eq!(path, "src/lib.rs");
                assert_eq!(selection.len(), 1);
                assert_eq!(selection[0].text, "old");
                assert_eq!(selection[0].old_no, Some(2));
            }
            other => panic!("unexpected confirmation action: {other:?}"),
        }

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.cancel_confirm(cx));
        });
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).confirm.is_none()),
            "cancelling keeps the file untouched"
        );
    }

    #[gpui::test]
    fn staging_every_file_drops_the_expanded_line_selection(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![repo_with_selectable_diff()]);
        draw(window);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.backend = None;
                app.open_workspace("repo-1".to_string(), cx);
            });
        });
        draw(window);

        let file_row = center_of(window, "workbench-file-src/lib.rs".to_string());
        window.simulate_click(file_row, Modifiers::none());
        draw(window);
        let removed = center_of(window, "workbench-diff-line-2".to_string());
        window.simulate_click(removed, Modifiers::none());
        draw(window);
        assert_eq!(selected_lines(window, &app), vec![2]);

        // The real flow needs an engine, but the side flip happens before the
        // write runs, so an engine with an unknown temp state path is enough.
        let dir = temp_state_dir("stage_all_selection");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.backend = Some(std::sync::Arc::new(backend));
                app.toggle_all_staged("repo-1", cx);
            });
        });

        assert!(
            window.update(|_window, cx| app.read(cx).line_selection.is_none()),
            "flipping every file's staged side invalidates the line selection"
        );
        assert!(
            window.update(|_window, cx| app.read(cx).repos[0].uncommitted_files[0].staged),
            "the optimistic checkbox flip still lands"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn escape_leaves_the_workbench_for_the_dashboard(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.open_workspace("repo-1".to_string(), cx));
        });
        draw(window);
        assert!(window.debug_bounds("workbench").is_some());

        window.simulate_keystrokes("escape");
        draw(window);

        assert!(!window.update(|_window, cx| app.read(cx).workbench_open()));
        assert!(
            window.debug_bounds("repo-tiles-dashboard").is_some(),
            "Esc returns to the dashboard"
        );
        assert_eq!(selected(window, &app), None);
    }

    #[gpui::test]
    fn menu_section_actions_follow_the_dashboard_and_workbench_model(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(
            cx,
            vec![
                list_repo("repo-1", "alpha", 0),
                list_repo("repo-2", "beta", 1),
            ],
        );
        draw(window);

        window.dispatch_action(crate::menu::SectionChanges);
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).active_section),
            NavSection::Changes
        );
        assert_eq!(
            window.update(|_window, cx| app.read(cx).summary_filter),
            Some(SummaryFilter::Uncommitted),
            "Changes with no selected repo filters the dashboard to local changes"
        );
        assert!(window.debug_bounds("repo-tiles-dashboard").is_some());

        window.dispatch_action(crate::menu::SectionOverview);
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).summary_filter),
            None,
            "Overview clears the filter"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.open_workspace("repo-1".to_string(), cx));
            app.update(cx, |app, cx| app.show_changes(cx));
        });
        draw(window);
        assert!(window.update(|_window, cx| app.read(cx).workbench_open()));
        assert!(window.debug_bounds("workbench").is_some());

        window.dispatch_action(crate::menu::SectionAttention);
        draw(window);
        assert!(!window.update(|_window, cx| app.read(cx).workbench_open()));
        assert_eq!(
            window.update(|_window, cx| app.read(cx).active_section),
            NavSection::Attention
        );
        assert!(window.debug_bounds("repo-tiles-dashboard").is_some());
    }

    #[gpui::test]
    fn each_dialog_focuses_its_first_control(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        let handle = |window: &mut VisualTestContext, id| {
            window.update(|_window, cx| app.read(cx).field_focus(id))
        };
        let card = window.update(|_window, cx| app.read(cx).modal_focus.clone());

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.open_new_repo_modal(cx));
        });
        draw(window);
        let name = handle(window, FieldId::NewRepoName);
        assert!(focused(window, &name));

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.close_new_repo_modal(cx));
            app.update(cx, |app, cx| app.open_clone_modal(cx));
        });
        draw(window);
        let url = handle(window, FieldId::CloneUrl);
        assert!(focused(window, &url));

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.close_clone_modal(cx);
                app.start_branch_prompt(
                    "repo-1",
                    BranchPromptKind::Create {
                        base: "main".to_string(),
                    },
                    cx,
                );
            });
        });
        draw(window);
        let branch = handle(window, FieldId::BranchName);
        assert!(focused(window, &branch));

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_branch_prompt(
                    "repo-1",
                    BranchPromptKind::Delete {
                        name: "old".to_string(),
                    },
                    cx,
                );
            });
        });
        draw(window);
        assert!(
            focused(window, &card),
            "a prompt with no field focuses its card"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.cancel_branch_prompt(cx);
                app.confirm = Some(ConfirmPrompt {
                    title: "Remove?".to_string(),
                    body: "Nothing is deleted.".to_string(),
                    label: "Remove",
                    action: ConfirmAction::ForgetRepository {
                        repo_id: "repo-1".to_string(),
                    },
                });
                cx.notify();
            });
        });
        draw(window);
        assert!(focused(window, &card));
    }

    // ---- merge conflict resolution --------------------------------------

    /// A repository with an in-progress operation and `conflicts` unmerged
    /// files, ready to render the workbench banner.
    fn operation_repo(id: &str, operation: OperationKind, conflicts: usize) -> Repository {
        let mut repo = repo_named(id, "alpha");
        repo.operation = Some(operation);
        repo.uncommitted_files = (0..conflicts)
            .map(|index| ChangedFile {
                status: FileChangeStatus::Conflicted,
                ..file(&format!("conflict-{index}.txt"), false)
            })
            .collect();
        repo
    }

    fn show_workbench(window: &mut VisualTestContext, app: &gpui::Entity<VantageApp>) {
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = app.repos.first().map(|repo| repo.id.clone());
                app.active_section = NavSection::Changes;
                cx.notify();
            });
        });
        draw(window);
    }

    fn conflict_dialog_with(entries: Vec<ConflictEntry>) -> ConflictDialog {
        ConflictDialog {
            repo_id: "repo-1".to_string(),
            entries,
            loading: false,
            error: None,
            request: LoadRequest {
                generation: 1,
                repo_id: "repo-1".to_string(),
                kind: LoadKind::Conflicts,
            },
        }
    }

    #[gpui::test]
    fn operation_banner_renders_only_while_an_operation_is_in_progress(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        show_workbench(window, &app);
        assert!(
            window.debug_bounds("operation-banner").is_none(),
            "a repository at rest has no operation banner"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos[0] = operation_repo("repo-1", OperationKind::Merge, 1);
                cx.notify();
            });
        });
        draw(window);

        assert!(
            window.debug_bounds("operation-banner").is_some(),
            "an in-progress merge shows the banner"
        );
        assert!(
            window.debug_bounds("operation-banner-resolve").is_some(),
            "with conflicts, the banner offers the conflict list"
        );
        assert!(window.debug_bounds("operation-banner-continue").is_some());
        assert!(window.debug_bounds("operation-banner-abort").is_some());
    }

    #[gpui::test]
    fn continue_is_inert_while_conflicts_remain_and_confirms_when_clear(cx: &mut TestAppContext) {
        let (app, window) =
            open_test_window(cx, vec![operation_repo("repo-1", OperationKind::Merge, 1)]);
        show_workbench(window, &app);

        let button = window
            .debug_bounds("operation-banner-continue")
            .expect("the banner draws Continue");
        window.simulate_click(button.center(), Modifiers::none());
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).confirm.is_none()),
            "Continue must not offer to run while conflicts remain"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos[0].uncommitted_files.clear();
                cx.notify();
            });
        });
        draw(window);

        let button = window
            .debug_bounds("operation-banner-continue")
            .expect("the banner still draws Continue");
        window.simulate_click(button.center(), Modifiers::none());
        draw(window);
        let action = window.update(|_window, cx| {
            app.read(cx)
                .confirm
                .as_ref()
                .map(|prompt| prompt.action.clone())
        });
        assert!(
            matches!(action, Some(ConfirmAction::ContinueOperation { .. })),
            "with every conflict resolved Continue asks before running: {action:?}"
        );
    }

    #[gpui::test]
    fn abort_asks_before_discarding_the_operation(cx: &mut TestAppContext) {
        let (app, window) =
            open_test_window(cx, vec![operation_repo("repo-1", OperationKind::Rebase, 0)]);
        show_workbench(window, &app);

        let button = window
            .debug_bounds("operation-banner-abort")
            .expect("the banner draws Abort");
        window.simulate_click(button.center(), Modifiers::none());
        draw(window);

        let prompt = window.update(|_window, cx| app.read(cx).confirm.clone());
        let prompt = prompt.expect("Abort asks for confirmation");
        assert!(matches!(
            prompt.action,
            ConfirmAction::AbortOperation { .. }
        ));
        assert!(
            prompt.body.contains("branch that was being rebased"),
            "a rebase abort explains that the original branch comes back: {}",
            prompt.body
        );
    }

    #[gpui::test]
    fn conflict_dialog_rows_confirm_the_chosen_side(cx: &mut TestAppContext) {
        let (app, window) =
            open_test_window(cx, vec![operation_repo("repo-1", OperationKind::Rebase, 0)]);
        show_workbench(window, &app);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.conflict_dialog = Some(conflict_dialog_with(vec![
                    ConflictEntry {
                        path: "both.txt".to_string(),
                        has_base: true,
                        has_ours: true,
                        has_theirs: true,
                    },
                    ConflictEntry {
                        path: "gone.txt".to_string(),
                        has_base: true,
                        has_ours: true,
                        has_theirs: false,
                    },
                ]));
                cx.notify();
            });
        });
        draw(window);

        assert!(window.debug_bounds("conflict-row-both.txt").is_some());
        assert!(window.debug_bounds("conflict-row-gone.txt").is_some());

        let ours = window
            .debug_bounds("conflict-ours-both.txt")
            .expect("the row has an Ours action");
        window.simulate_click(ours.center(), Modifiers::none());
        draw(window);
        let prompt = window
            .update(|_window, cx| app.read(cx).confirm.clone())
            .expect("Ours asks for confirmation");
        assert!(matches!(
            prompt.action,
            ConfirmAction::ResolveConflict {
                side: ConflictSide::Ours,
                ..
            }
        ));
        assert!(
            prompt.body.contains("rebase"),
            "a rebase resolution explains the inverted side names: {}",
            prompt.body
        );

        // Escape closes only the confirm: the conflict dialog stays open.
        window.simulate_keystrokes("escape");
        draw(window);
        assert!(window.update(|_window, cx| app.read(cx).confirm.is_none()));
        assert!(window.update(|_window, cx| app.read(cx).conflict_dialog.is_some()));

        let theirs = window
            .debug_bounds("conflict-theirs-gone.txt")
            .expect("the deletion row has a Theirs action");
        window.simulate_click(theirs.center(), Modifiers::none());
        draw(window);
        let prompt = window
            .update(|_window, cx| app.read(cx).confirm.clone())
            .expect("Theirs asks for confirmation");
        assert!(matches!(
            prompt.action,
            ConfirmAction::ResolveConflict {
                side: ConflictSide::Theirs,
                ..
            }
        ));
        assert!(
            prompt.body.contains("deleted") && prompt.body.contains("removed"),
            "taking the deleting side says the file is removed: {}",
            prompt.body
        );

        // Escape closes the confirm first, then the dialog itself.
        window.simulate_keystrokes("escape");
        draw(window);
        assert!(window.update(|_window, cx| app.read(cx).confirm.is_none()));
        assert!(window.update(|_window, cx| app.read(cx).conflict_dialog.is_some()));
        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).conflict_dialog.is_none()),
            "the second Escape closes the conflict dialog"
        );
    }

    #[test]
    fn a_resolved_conflict_leaves_the_other_rows() {
        let mut dialog = conflict_dialog_with(vec![
            ConflictEntry {
                path: "a.txt".to_string(),
                has_base: true,
                has_ours: true,
                has_theirs: true,
            },
            ConflictEntry {
                path: "b.txt".to_string(),
                has_base: true,
                has_ours: true,
                has_theirs: true,
            },
        ]);

        assert!(apply_resolved_conflict(
            Some(&mut dialog),
            "repo-1",
            "a.txt"
        ));
        assert_eq!(dialog.entries.len(), 1);
        assert_eq!(dialog.entries[0].path, "b.txt");
        assert!(
            !apply_resolved_conflict(Some(&mut dialog), "repo-1", "missing.txt"),
            "an unknown path changes nothing"
        );
        assert!(
            !apply_resolved_conflict(Some(&mut dialog), "repo-2", "b.txt"),
            "a result for another repository's dialog is discarded"
        );
    }

    #[test]
    fn a_stale_conflict_load_never_reopens_the_dialog() {
        let request = LoadRequest {
            generation: 1,
            repo_id: "repo-1".to_string(),
            kind: LoadKind::Conflicts,
        };
        let mut dialog = conflict_dialog_with(Vec::new());
        dialog.request = request.clone();
        dialog.loading = true;

        assert!(
            !apply_conflict_result(None, &request, Ok(Vec::new())),
            "a closed dialog ignores the load it started"
        );

        let newer = LoadRequest {
            generation: 2,
            ..request.clone()
        };
        assert!(!apply_conflict_result(
            Some(&mut dialog),
            &newer,
            Ok(Vec::new())
        ));
        assert!(
            dialog.loading,
            "an older result leaves the newer load waiting"
        );

        assert!(apply_conflict_result(
            Some(&mut dialog),
            &request,
            Ok(vec![ConflictEntry {
                path: "f.txt".to_string(),
                has_base: true,
                has_ours: true,
                has_theirs: true,
            }])
        ));
        assert!(!dialog.loading);
        assert_eq!(dialog.entries.len(), 1);
    }

    #[gpui::test]
    fn a_commit_during_a_merge_keeps_the_selection_until_git_accepts(cx: &mut TestAppContext) {
        let backend = Backend::with_state_path(temp_state_dir("merge_commit")).unwrap();
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                let mut repo = operation_repo("repo-1", OperationKind::Merge, 0);
                // The merge is fully resolved but not committed: one staged file.
                repo.uncommitted_files = vec![file("resolved.txt", true)];
                app.repos = vec![repo];
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.selection.insert(
                    "repo-1".to_string(),
                    std::collections::HashMap::from([("resolved.txt".to_string(), true)]),
                );
                app.composers.switch_to("repo-1");
                app.composers
                    .active_mut()
                    .message
                    .set("resolved merge".to_string());
                cx.notify();
            });
        });
        draw(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.commit_selected(cx));
            assert!(
                app.read(cx).busy_repos.contains_key("repo-1"),
                "the commit is in flight"
            );
        });
        // Nothing is spent while git has not answered.
        assert!(window.update(|_window, cx| app.read(cx).selection.contains_key("repo-1")));
        assert_eq!(
            window.update(|_window, cx| app.read(cx).composer().message.value.clone()),
            "resolved merge"
        );

        window.run_until_parked();
        draw(window);
        // The backend has no such repository, so the commit fails. A failure
        // keeps the ticks and the draft for a retry.
        assert!(
            window.update(|_window, cx| app.read(cx).selection.contains_key("repo-1")),
            "a failed commit must not clear the selection"
        );
        assert_eq!(
            window.update(|_window, cx| app
                .read(cx)
                .composers
                .drafts
                .get("repo-1")
                .map(|composer| composer.message.value.clone())),
            Some("resolved merge".to_string()),
            "a failed commit keeps the draft"
        );
    }

    fn worktree(
        index: usize,
        path: &str,
        main: bool,
        missing: bool,
    ) -> vantage_core::git::worktrees::WorktreeInfo {
        vantage_core::git::worktrees::WorktreeInfo {
            path: path.to_string(),
            head: Some(format!("{index}aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
            branch: if main {
                Some("main".to_string())
            } else {
                Some(format!("feature-{index}"))
            },
            is_main: main,
            is_bare: false,
            is_detached: false,
            is_locked: false,
            lock_reason: None,
            prunable: missing,
            prunable_reason: missing
                .then(|| "gitdir file points to non-existent location".to_string()),
            missing,
        }
    }

    #[gpui::test]
    fn worktree_dialog_opens_on_the_branch_field(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.open_worktree_dialog("repo-1", cx));
        });
        draw(window);

        assert!(window.update(|_window, cx| app.read(cx).worktree_prompt.is_some()));
        let branch = window.update(|_window, cx| app.read(cx).field_focus(FieldId::WorktreeBranch));
        assert!(
            focused(window, &branch),
            "the branch field takes focus when the dialog opens"
        );
        assert!(window.debug_bounds("worktree-modal").is_some());

        // Switching the source clears what was typed for the previous mode.
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.worktree_branch.set("typed-for-new".to_string());
                app.set_worktree_source(WorktreeSourceMode::Local, cx);
            });
        });
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).worktree_branch.value.clone()),
            ""
        );
        assert_eq!(
            window.update(|_window, cx| app.read(cx).worktree_source),
            WorktreeSourceMode::Local
        );
    }

    #[gpui::test]
    fn branches_tab_lists_worktrees_and_warns_about_a_missing_folder(cx: &mut TestAppContext) {
        let mut repo = list_repo("repo-1", "alpha", 0);
        repo.worktrees = vec![
            worktree(0, "/tmp/alpha", true, false),
            worktree(1, "/tmp/alpha-feature", false, false),
            worktree(2, "/tmp/alpha-gone", false, true),
        ];
        let (app, window) = open_test_window(cx, vec![repo]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Branches;
                cx.notify();
            });
        });
        draw(window);

        assert!(window.debug_bounds("worktrees-section").is_some());
        assert!(window.debug_bounds("worktree-row-0").is_some());
        assert!(window.debug_bounds("worktree-row-1").is_some());
        assert!(window.debug_bounds("worktree-row-2").is_some());
        assert!(
            window.debug_bounds("worktree-missing-2").is_some(),
            "a checkout whose folder is gone must be called out"
        );
        assert!(
            window.debug_bounds("worktree-remove-0").is_none(),
            "the main worktree is never removable"
        );
        assert!(
            window.debug_bounds("worktree-remove-1").is_some(),
            "a linked worktree offers Remove"
        );
        assert!(
            window.debug_bounds("worktree-remove-2").is_none(),
            "a missing folder is pruned, not removed"
        );
        assert!(
            window.debug_bounds("prune-worktrees").is_some(),
            "a stale entry offers Prune"
        );

        // A short list shows no filter field.
        assert!(!window.update(|_window, cx| app.read(cx).worktree_filter_visible()));
        assert!(window.debug_bounds("worktree-filter").is_none());
    }

    #[gpui::test]
    fn worktree_filter_narrows_a_long_list(cx: &mut TestAppContext) {
        let mut repo = list_repo("repo-1", "alpha", 0);
        repo.worktrees = (0..8)
            .map(|index| worktree(index, &format!("/tmp/alpha-{index}"), index == 0, false))
            .collect();
        let (app, window) = open_test_window(cx, vec![repo]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Branches;
                cx.notify();
            });
        });
        draw(window);

        assert!(window.update(|_window, cx| app.read(cx).worktree_filter_visible()));
        let filter = window
            .debug_bounds("worktree-filter")
            .expect("a long list shows the filter field");
        window.simulate_click(filter.center(), Modifiers::none());
        window.simulate_keystrokes("f e a t u r e - 3");
        draw(window);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).worktree_filter.value.clone()),
            "feature-3",
            "typing in the filter field reaches its state"
        );
        // The narrowing itself is covered by `filter_worktrees`'s unit test:
        // this harness keeps debug bounds from earlier frames, so asserting
        // that a row disappeared would not prove anything.
    }

    #[test]
    fn worktree_branch_source_validates_each_mode() {
        let local = vec![crate::model::BranchInfo {
            name: "main".to_string(),
            is_current: true,
            is_default: true,
            upstream: None,
            ahead: None,
            behind: None,
            last_commit_time: String::new(),
        }];

        assert_eq!(
            worktree_branch_source(WorktreeSourceMode::New, " ", &local).unwrap_err(),
            "Type a branch name first."
        );
        assert!(
            worktree_branch_source(WorktreeSourceMode::New, "bad branch", &local).is_err(),
            "git's branch rules are checked before the dialog submits"
        );
        assert!(matches!(
            worktree_branch_source(WorktreeSourceMode::New, "feat", &local).unwrap(),
            WorktreeBranchSource::NewBranch { .. }
        ));

        assert!(worktree_branch_source(WorktreeSourceMode::Local, "nope", &local).is_err());
        assert!(matches!(
            worktree_branch_source(WorktreeSourceMode::Local, "main", &local).unwrap(),
            WorktreeBranchSource::ExistingBranch { .. }
        ));

        assert!(worktree_branch_source(WorktreeSourceMode::Remote, "origin", &local).is_err());
        assert!(matches!(
            worktree_branch_source(WorktreeSourceMode::Remote, "origin/feat", &local).unwrap(),
            WorktreeBranchSource::RemoteBranch { .. }
        ));
    }

    #[test]
    fn only_the_engines_dirty_refusal_offers_force_removal() {
        let dirty: anyhow::Error = vantage_core::AppError::dirty("uncommitted changes").into();
        assert!(is_dirty_error(&dirty));

        let prompt = force_remove_worktree_prompt(&dirty, "repo-1", "/tmp/wt")
            .expect("a dirty checkout reopens the confirmation as forced");
        assert_eq!(prompt.label, "Force remove");
        assert!(matches!(
            prompt.action,
            ConfirmAction::RemoveWorktree { force: true, .. }
        ));

        let other: anyhow::Error = vantage_core::AppError::other("not a worktree").into();
        assert!(!is_dirty_error(&other));
        assert!(
            force_remove_worktree_prompt(&other, "repo-1", "/tmp/wt").is_none(),
            "only a dirty refusal gets a force offer"
        );
    }

    #[gpui::test]
    fn shortcut_opens_the_add_dialog_with_the_path_focused(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.simulate_keystrokes("cmd-o");
        draw(window);

        let path = window.update(|_window, cx| app.read(cx).field_focus(FieldId::ModalPath));
        assert!(
            window.update(|_window, cx| app.read(cx).is_add_modal_open),
            "the shortcut opens the dialog"
        );
        assert!(
            focused(window, &path),
            "the first field takes focus when the dialog opens"
        );
    }

    #[gpui::test]
    fn menu_action_opens_the_add_dialog_with_the_path_focused(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.dispatch_action(crate::menu::AddRepository);
        draw(window);

        let path = window.update(|_window, cx| app.read(cx).field_focus(FieldId::ModalPath));
        assert!(window.update(|_window, cx| app.read(cx).is_add_modal_open));
        assert!(focused(window, &path));
    }

    #[gpui::test]
    fn escape_closes_a_dialog_from_a_non_field_control(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.dispatch_action(crate::menu::Settings);
        draw(window);
        let card = window.update(|_window, cx| app.read(cx).modal_focus.clone());
        assert!(
            focused(window, &card),
            "Settings with no field focuses its card"
        );

        window.simulate_keystrokes("escape");
        assert!(
            !window.update(|_window, cx| app.read(cx).is_settings_open),
            "Escape closes the dialog even though no text field is focused"
        );
    }

    #[gpui::test]
    fn tab_cycles_inside_an_open_dialog(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.dispatch_action(crate::menu::CloneRepository);
        draw(window);
        let url = window.update(|_window, cx| app.read(cx).field_focus(FieldId::CloneUrl));
        let parent = window.update(|_window, cx| app.read(cx).field_focus(FieldId::CloneParent));
        assert!(focused(window, &url));

        window.simulate_keystrokes("tab");
        assert!(focused(window, &parent), "Tab moves to the next field");
        window.simulate_keystrokes("tab");
        assert!(
            focused(window, &url),
            "Tab wraps without leaving the dialog"
        );
        window.simulate_keystrokes("shift-tab");
        assert!(
            focused(window, &parent),
            "Shift+Tab walks back inside the dialog"
        );
        assert!(window.update(|_window, cx| app.read(cx).is_clone_modal_open));
    }

    #[gpui::test]
    fn closing_a_dialog_restores_the_previous_field(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.settings.right_panel_open = false;
                cx.notify();
            });
        });
        draw(window);

        let message = window.update(|_window, cx| app.read(cx).field_focus(FieldId::CommitMessage));
        window.update(|window, cx| window.focus(&message, cx));
        draw(window);
        assert!(focused(window, &message));

        window.dispatch_action(crate::menu::Settings);
        draw(window);
        assert!(window.update(|_window, cx| app.read(cx).is_settings_open));

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(!window.update(|_window, cx| app.read(cx).is_settings_open));
        assert!(
            focused(window, &message),
            "closing the dialog puts the caret back where it was"
        );
    }

    #[gpui::test]
    fn new_group_reveals_with_its_input_focused(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.toggle_new_group(cx));
        });
        draw(window);

        let group = window.update(|_window, cx| app.read(cx).field_focus(FieldId::NewGroup));
        assert!(window.update(|_window, cx| app.read(cx).is_adding_group));
        assert!(
            focused(window, &group),
            "the New Group input is ready for typing"
        );
    }

    #[gpui::test]
    fn left_right_arrows_still_edit_inside_the_commit_message(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.settings.right_panel_open = false;
                app.composers
                    .active_mut()
                    .message
                    .set("subject".to_string());
                cx.notify();
            });
        });
        draw(window);

        let message = window.update(|_window, cx| app.read(cx).field_focus(FieldId::CommitMessage));
        window.update(|window, cx| window.focus(&message, cx));
        draw(window);

        window.simulate_keystrokes("left left");
        assert_eq!(
            window.update(|_window, cx| app.read(cx).composer().message.caret),
            5,
            "left/right still edit inside the field"
        );
        assert_eq!(selected(window, &app), Some("repo-1".to_string()));
    }

    #[gpui::test]
    fn checkbox_hit_target_is_at_least_32_square(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext;

        use crate::root::RootView;

        let app = cx.new(VantageApp::new);
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));

        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.open_new_repo_modal(cx));
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let bounds = cx
            .debug_bounds("new-repo-gitignore-target")
            .expect("the checkbox should be rendered in the New Repository dialog");
        assert!(
            f32::from(bounds.size.width) >= 32.0 && f32::from(bounds.size.height) >= 32.0,
            "checkbox target is {}×{}, expected at least 32×32",
            f32::from(bounds.size.width),
            f32::from(bounds.size.height)
        );
    }

    #[test]
    fn friendly_git_error_turns_missing_remote_into_readable_message() {
        let raw = "[Other]: remote: Repository not found.\nfatal: repository 'https://github.com/estbalveer/rag_system.git/' not found\n";
        assert_eq!(
            friendly_git_error(raw),
            "Repository not found. Check the remote URL or your access permissions."
        );
        assert_eq!(
            friendly_git_error("fatal: Authentication failed for 'https://example.test/repo'"),
            "Git needs credentials. Run `git fetch` in a terminal once to sign in."
        );
        assert_eq!(
            friendly_git_error("fatal: unable to access: Could not resolve host: github.com"),
            "Could not reach the remote. Check your network connection."
        );
    }

    #[test]
    fn hook_failure_message_has_a_clear_title_and_stripped_output() {
        let error = anyhow::Error::new(vantage_core::AppError::hook_failed(
            "\u{1b}[31mpre-commit: lint failed\u{1b}[0m\nfix the warning",
        ));
        let message = format_failure_message("Commit failed for alpha", &error);
        assert!(
            message.starts_with("Hook failed: Commit failed for alpha"),
            "toast should lead with the hook failed title: {message}"
        );
        assert!(message.contains("pre-commit: lint failed\nfix the warning"));
        assert!(!message.contains('\u{1b}'), "ANSI must be stripped");
    }

    #[test]
    fn non_hook_failure_includes_git_stderr_once() {
        let app_error = vantage_core::AppError::other("Checkout refused")
            .with_stderr("fatal: something else broke");
        let error = anyhow::Error::new(app_error);
        let message = format_failure_message("Checkout failed for alpha", &error);
        assert_eq!(
            message,
            "Checkout failed for alpha: Checkout refused\n\nfatal: something else broke"
        );

        let duplicated = anyhow::Error::new(
            vantage_core::AppError::other("already has fatal: detail")
                .with_stderr("already has fatal: detail"),
        );
        assert_eq!(
            format_failure_message("Failed", &duplicated),
            "Failed: already has fatal: detail"
        );
    }

    #[gpui::test]
    fn stash_confirm_modal_offers_include_untracked_and_defaults_off(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::AppContext;

        use crate::root::RootView;

        let app = cx.new(VantageApp::new);
        let (_root, cx) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_stash_prompt(
                    "repo-1",
                    StashOperation::Checkout {
                        branch: "feature".to_string(),
                    },
                    cx,
                );
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let prompt = cx.update(|_window, cx| app.read(cx).confirm.clone().expect("prompt"));
        assert!(prompt.title.contains("feature"));
        assert!(matches!(
            prompt.action,
            ConfirmAction::StashAndContinue {
                include_untracked: false,
                ..
            }
        ));
        assert!(
            cx.debug_bounds("confirm-include-untracked-target")
                .is_some(),
            "stash confirmation should show the untracked toggle"
        );

        cx.update(|_window, cx| {
            app.update(cx, |app, cx| app.toggle_confirm_include_untracked(cx));
        });
        let prompt = cx.update(|_window, cx| app.read(cx).confirm.clone().expect("prompt"));
        assert!(matches!(
            prompt.action,
            ConfirmAction::StashAndContinue {
                include_untracked: true,
                ..
            }
        ));
    }

    #[test]
    fn success_toasts_keep_the_short_lifetime() {
        let toast = Toast::info("Repository status refreshed");
        assert_eq!(toast.auto_hide_after(), Some(TOAST_INFO_DURATION));
    }

    #[test]
    fn short_failures_stay_up_longer_than_successes() {
        let toast = Toast::error("Clone failed: authentication required");
        assert_eq!(toast.auto_hide_after(), Some(TOAST_ERROR_DURATION));
        assert!(TOAST_ERROR_DURATION > TOAST_INFO_DURATION);
    }

    #[test]
    fn multi_line_and_long_failures_wait_for_dismissal() {
        assert_eq!(
            Toast::error("error: failed to push\nhint: fetch first").auto_hide_after(),
            None
        );

        let long = "error: ".to_string() + &"detail ".repeat(600);
        assert!(Toast::error(&long).is_detailed());
        assert_eq!(Toast::error(&long).auto_hide_after(), None);
    }

    #[test]
    fn a_long_git_error_keeps_full_copy_text_but_shows_a_bounded_preview() {
        let message = long_git_error();
        let toast = Toast::error(message.clone());

        assert!(toast.is_detailed());
        let preview = toast.preview();
        assert!(preview.chars().count() <= TOAST_PREVIEW_CHARS);
        assert!(preview.lines().count() <= TOAST_PREVIEW_LINES + 1);
        assert!(preview.ends_with('…'));
        assert_eq!(toast.copy_text(), message);
    }

    #[test]
    fn a_single_long_line_is_truncated_to_the_preview_budget() {
        let preview = toast_preview(&"x".repeat(4096));
        assert_eq!(preview.chars().count(), TOAST_PREVIEW_CHARS);
        assert!(preview.ends_with('…'));
        assert!(!preview.contains('\n'));
    }

    #[test]
    fn a_multi_line_error_preview_keeps_the_first_lines_and_marks_the_cut() {
        let preview = toast_preview("error: first\nhint: second\nhint: third\nhint: fourth");
        assert!(preview.starts_with("error: first\nhint: second\nhint: third"));
        assert!(preview.ends_with("\n…"));
        assert_eq!(preview.lines().count(), TOAST_PREVIEW_LINES + 1);
    }

    #[test]
    fn a_short_message_is_shown_in_full() {
        let toast = Toast::info("Saved");
        assert!(!toast.is_detailed());
        assert_eq!(toast.preview(), "Saved");
        assert_eq!(toast.copy_text(), "Saved");
    }

    #[test]
    fn toast_width_stays_inside_the_minimum_window() {
        assert!((420.0..=480.0).contains(&TOAST_MAX_WIDTH));

        let width = toast_max_width(1040.0);
        assert_eq!(width, TOAST_MAX_WIDTH);
        assert!(width + 2.0 * TOAST_EDGE_MARGIN <= 1040.0);

        let narrow = toast_max_width(320.0);
        assert_eq!(narrow, 320.0 - 2.0 * TOAST_EDGE_MARGIN);
        assert!(narrow + 2.0 * TOAST_EDGE_MARGIN <= 320.0);
    }

    fn long_git_error() -> String {
        let mut message = String::from("error: failed to push some refs to 'origin'\n");
        for index in 0..80 {
            message.push_str(&format!(
                "hint: updates were rejected because the remote contains work {index}\n"
            ));
        }
        message
    }

    fn file_menu() -> ContextMenu {
        ContextMenu::File {
            repo_id: "repo-1".to_string(),
            path: "src/lib.rs".to_string(),
            has_alternate: false,
            x: 20.0,
            y: 40.0,
        }
    }

    fn repo_menu(with_changes: bool, uncommitted: usize, stashes: usize) -> ContextMenu {
        ContextMenu::Repo {
            repo_id: "repo-1".to_string(),
            name: "fixture".to_string(),
            uncommitted,
            stashes,
            with_changes,
            from_inspector: false,
            x: 20.0,
            y: 40.0,
        }
    }

    fn inspector_repo_menu() -> ContextMenu {
        ContextMenu::Repo {
            repo_id: "repo-1".to_string(),
            name: "fixture".to_string(),
            uncommitted: 0,
            stashes: 0,
            with_changes: false,
            from_inspector: true,
            x: 20.0,
            y: 40.0,
        }
    }

    fn branch_menu(is_current: bool, is_default: bool) -> ContextMenu {
        ContextMenu::Branch {
            repo_id: "repo-1".to_string(),
            name: "feature".to_string(),
            is_current,
            is_default,
            x: 20.0,
            y: 40.0,
        }
    }

    fn commit_menu(can_amend: bool, can_undo: bool) -> ContextMenu {
        commit_menu_with(can_amend, can_undo, false, false, false)
    }

    fn commit_menu_with(
        can_amend: bool,
        can_undo: bool,
        can_squash: bool,
        can_move_up: bool,
        can_move_down: bool,
    ) -> ContextMenu {
        ContextMenu::Commit {
            repo_id: "repo-1".to_string(),
            sha: "abc1234def5678".to_string(),
            short: "abc1234".to_string(),
            full_sha: "abc1234def5678".to_string(),
            subject: "Tighten the menu".to_string(),
            body: "The original description.".to_string(),
            can_amend,
            can_undo,
            can_squash,
            can_move_up,
            can_move_down,
            x: 20.0,
            y: 40.0,
        }
    }

    fn tag_menu(has_remote: bool) -> ContextMenu {
        ContextMenu::Tag {
            repo_id: "repo-1".to_string(),
            name: "v1.0".to_string(),
            has_remote,
            x: 20.0,
            y: 40.0,
        }
    }

    fn action_rows(menu: &ContextMenu) -> Vec<ContextAction> {
        menu.rows()
            .into_iter()
            .map(|(_, action, _)| action)
            .collect()
    }

    fn styled_labels(menu: &ContextMenu) -> Vec<(&'static str, bool)> {
        menu.rows()
            .into_iter()
            .map(|(label, _, destructive)| (label, destructive))
            .collect()
    }

    #[test]
    fn every_context_menu_variant_carries_typed_actions() {
        // One menu for every variant and every state that changes its rows.
        // `run_context_action` matches every `ContextAction` without a
        // catch-all, so a row that is generated here is always dispatchable.
        let menus = [
            file_menu(),
            repo_menu(true, 2, 1),
            repo_menu(false, 0, 1),
            inspector_repo_menu(),
            branch_menu(false, false),
            branch_menu(true, false),
            branch_menu(false, true),
            commit_menu(true, true),
            commit_menu(true, false),
            commit_menu(false, true),
            commit_menu(false, false),
            tag_menu(true),
            tag_menu(false),
        ];

        for menu in &menus {
            let rows = menu.rows();
            assert!(!rows.is_empty(), "every context menu offers an action");
            for (label, action, destructive) in rows {
                assert_eq!(label, action.label(), "labels are derived from the action");
                assert_eq!(destructive, action.is_destructive());
                assert_eq!(action.repo_id(), "repo-1", "the row targets its own menu");
            }
        }
    }

    #[test]
    fn changes_header_menu_offers_stash_restore_and_discard() {
        let menu = repo_menu(true, 2, 1);
        assert_eq!(
            styled_labels(&menu),
            vec![
                ("Stash all changes", false),
                ("Restore latest stash", false),
                ("Discard all changes", true),
                ("Recover changes…", false),
                ("Rename repository…", false),
            ]
        );
        assert_eq!(
            action_rows(&menu),
            vec![
                ContextAction::StashAll {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RestoreStash {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::DiscardRepo {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RecoverChanges {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RenameRepo {
                    repo_id: "repo-1".to_string(),
                },
            ]
        );
    }

    #[test]
    fn repository_menu_keeps_its_action_order() {
        let menu = repo_menu(false, 0, 1);
        assert_eq!(
            styled_labels(&menu),
            vec![
                ("Update from default branch", false),
                ("Update submodules", false),
                ("Manage stashes…", false),
                ("Recover changes…", false),
                ("View on GitHub", false),
                ("Remove from list", true),
                ("Reveal in Finder", false),
                ("Open in Terminal", false),
                ("Open in editor", false),
                ("Rename repository…", false),
            ]
        );
        assert_eq!(
            action_rows(&menu),
            vec![
                ContextAction::UpdateFromDefault {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::UpdateSubmodules {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::ManageStashes {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RecoverChanges {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::ViewOnGitHub {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RemoveFromList {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RevealInFinder {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::OpenInTerminal {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::OpenInEditor {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::RenameRepo {
                    repo_id: "repo-1".to_string(),
                },
            ]
        );

        let without_stashes = repo_menu(false, 0, 0);
        assert!(
            !action_rows(&without_stashes).contains(&ContextAction::ManageStashes {
                repo_id: "repo-1".to_string(),
            })
        );
    }

    #[test]
    fn the_inspector_menu_carries_the_panel_close_row() {
        let menu = inspector_repo_menu();
        assert_eq!(
            styled_labels(&menu).last(),
            Some(&("Close details panel", false))
        );
        assert_eq!(
            action_rows(&menu).last(),
            Some(&ContextAction::CloseDetailsPanel {
                repo_id: "repo-1".to_string(),
            })
        );
        // The repository's own menu elsewhere must not offer a panel action.
        assert!(!styled_labels(&repo_menu(false, 0, 1))
            .iter()
            .any(|(label, _)| *label == "Close details panel"));
    }

    #[test]
    fn branch_menu_actions_follow_current_and_default_state() {
        let other = branch_menu(false, false);
        assert_eq!(
            styled_labels(&other),
            vec![
                ("Checkout branch", false),
                ("Merge into current branch", false),
                ("Rebase current onto this", false),
                ("Squash merge into current", false),
                ("Compare with current", false),
                ("New branch from this branch", false),
                ("Delete branch", true),
            ]
        );
        assert_eq!(
            action_rows(&other),
            vec![
                ContextAction::CheckoutBranch {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::MergeBranch {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::RebaseCurrentOnto {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::SquashMergeBranch {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::CompareWithCurrent {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::NewBranchFrom {
                    repo_id: "repo-1".to_string(),
                    base: "feature".to_string(),
                },
                ContextAction::DeleteBranch {
                    repo_id: "repo-1".to_string(),
                    name: "feature".to_string(),
                },
            ]
        );

        let current = branch_menu(true, false);
        assert_eq!(
            action_rows(&current),
            vec![
                ContextAction::NewBranchFrom {
                    repo_id: "repo-1".to_string(),
                    base: "feature".to_string(),
                },
                ContextAction::RenameCurrentBranch {
                    repo_id: "repo-1".to_string(),
                    from: "feature".to_string(),
                },
            ]
        );

        let default = branch_menu(false, true);
        assert_eq!(
            action_rows(&default),
            vec![
                ContextAction::CheckoutBranch {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::MergeBranch {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::RebaseCurrentOnto {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::SquashMergeBranch {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::CompareWithCurrent {
                    repo_id: "repo-1".to_string(),
                    branch: "feature".to_string(),
                },
                ContextAction::NewBranchFrom {
                    repo_id: "repo-1".to_string(),
                    base: "feature".to_string(),
                },
            ]
        );
    }

    #[test]
    fn commit_menu_orders_history_actions_by_safety() {
        let tip = commit_menu(true, true);
        assert_eq!(
            styled_labels(&tip),
            vec![
                ("Undo last commit", false),
                ("Amend commit", false),
                ("Checkout commit", false),
                ("Create branch from commit", false),
                ("Cherry-pick…", false),
                ("Revert commit", false),
                ("Reset branch here", true),
                ("Create tag here…", false),
            ]
        );
        assert_eq!(
            action_rows(&tip),
            vec![
                ContextAction::UndoCommit {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::AmendCommit {
                    repo_id: "repo-1".to_string(),
                    subject: "Tighten the menu".to_string(),
                    body: "The original description.".to_string(),
                },
                ContextAction::CheckoutCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateBranchFromCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CherryPickCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234".to_string(),
                },
                ContextAction::RevertCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::ResetBranchHere {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateTag {
                    repo_id: "repo-1".to_string(),
                    target: Some("abc1234def5678".to_string()),
                },
            ]
        );

        let older = commit_menu(false, false);
        assert_eq!(
            styled_labels(&older),
            vec![
                ("Checkout commit", false),
                ("Create branch from commit", false),
                ("Cherry-pick…", false),
                ("Revert commit", false),
                ("Reset branch here", true),
                ("Create tag here…", false),
            ]
        );
        assert_eq!(
            action_rows(&older),
            vec![
                ContextAction::CheckoutCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateBranchFromCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CherryPickCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234".to_string(),
                },
                ContextAction::RevertCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::ResetBranchHere {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateTag {
                    repo_id: "repo-1".to_string(),
                    target: Some("abc1234def5678".to_string()),
                },
            ]
        );

        // A pushed tip, an older commit and a detached HEAD all lose the two
        // tip-only rows; checkout and branch-from stay available everywhere.
        let pushed_tip = commit_menu(false, false);
        assert_eq!(
            styled_labels(&pushed_tip),
            vec![
                ("Checkout commit", false),
                ("Create branch from commit", false),
                ("Cherry-pick…", false),
                ("Revert commit", false),
                ("Reset branch here", true),
                ("Create tag here…", false),
            ]
        );
        assert!(
            styled_labels(&commit_menu(true, false))
                .iter()
                .any(|(label, _)| *label == "Amend commit"),
            "a local tip still offers amend when undo is unavailable"
        );
        assert!(
            styled_labels(&commit_menu(false, true))
                .iter()
                .any(|(label, _)| *label == "Undo last commit"),
            "a local tip still offers undo when amend is unavailable"
        );
    }

    #[test]
    fn operation_banner_prefers_a_running_operation_over_hints() {
        let mut repo = repo_with(Vec::new());
        assert_eq!(operation_banner(&repo, None, false), None);
        assert_eq!(
            operation_banner(&repo, None, true),
            Some(OperationBanner::ForcePush),
            "a pending force push is shown on an otherwise quiet repository"
        );

        let pending = PendingSquashMerge {
            repo_id: repo.id.clone(),
            branch: "feature".to_string(),
            message: "Squash merge feature into main".to_string(),
        };
        assert_eq!(
            operation_banner(&repo, Some(&pending), true),
            Some(OperationBanner::SquashMerge {
                branch: "feature".to_string(),
                has_conflicts: false,
            }),
            "a paused squash merge outranks a force-push hint"
        );

        repo.operation = Some(OperationKind::Rebase);
        assert_eq!(
            operation_banner(&repo, Some(&pending), true),
            Some(OperationBanner::InProgress {
                kind: OperationKind::Rebase,
                has_conflicts: false,
            }),
            "an in-progress operation outranks everything"
        );
    }

    #[test]
    fn operation_banner_flags_conflicted_files() {
        let mut repo = repo_with(vec![ChangedFile {
            status: FileChangeStatus::Conflicted,
            ..file("src/lib.rs", false)
        }]);
        repo.operation = Some(OperationKind::Merge);
        assert_eq!(
            operation_banner(&repo, None, false),
            Some(OperationBanner::InProgress {
                kind: OperationKind::Merge,
                has_conflicts: true,
            })
        );
    }

    #[test]
    fn commit_menu_appends_amend_for_the_tip() {
        let tip = commit_menu(true, true);
        let tip_labels = styled_labels(&tip);
        assert!(
            tip_labels.iter().any(|(label, _)| *label == "Amend commit"),
            "the tip offers amend"
        );
        assert!(
            tip_labels
                .iter()
                .any(|(label, _)| *label == "Undo last commit"),
            "the tip offers undo while it is unpushed"
        );
        assert_eq!(
            action_rows(&tip),
            vec![
                ContextAction::UndoCommit {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::AmendCommit {
                    repo_id: "repo-1".to_string(),
                    subject: "Tighten the menu".to_string(),
                    body: "The original description.".to_string(),
                },
                ContextAction::CheckoutCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateBranchFromCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CherryPickCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234".to_string(),
                },
                ContextAction::RevertCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::ResetBranchHere {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateTag {
                    repo_id: "repo-1".to_string(),
                    target: Some("abc1234def5678".to_string()),
                },
            ]
        );

        let older = commit_menu(false, false);
        assert!(
            !styled_labels(&older)
                .iter()
                .any(|(label, _)| *label == "Amend commit"),
            "an older commit has nothing to amend"
        );
        assert!(
            !action_rows(&older)
                .iter()
                .any(|action| matches!(action, ContextAction::UndoCommit { .. })),
            "an older commit cannot be undone"
        );
    }

    #[test]
    fn tag_menu_offers_push_only_when_a_remote_exists() {
        let with_remote = tag_menu(true);
        assert_eq!(
            styled_labels(&with_remote),
            vec![("Push tag", false), ("Delete tag", true)]
        );
        assert_eq!(
            action_rows(&with_remote),
            vec![
                ContextAction::PushTag {
                    repo_id: "repo-1".to_string(),
                    name: "v1.0".to_string(),
                },
                ContextAction::DeleteTag {
                    repo_id: "repo-1".to_string(),
                    name: "v1.0".to_string(),
                },
            ]
        );

        let local_only = tag_menu(false);
        assert_eq!(
            action_rows(&local_only),
            vec![ContextAction::DeleteTag {
                repo_id: "repo-1".to_string(),
                name: "v1.0".to_string(),
            }],
            "without an origin there is nothing to push to"
        );
    }

    #[test]
    fn repo_op_tag_names_its_progress() {
        assert_eq!(RepoOp::Tag.in_progress_label(), "Updating tags…");
    }

    fn tag_info(name: &str) -> TagInfo {
        TagInfo {
            name: name.to_string(),
            target: "abc1234".to_string(),
            annotated: false,
            message: None,
            date: None,
        }
    }

    #[test]
    fn create_tag_prompt_refuses_a_duplicate_name() {
        let error = validate_tag_prompt(
            &TagPromptKind::Create { target: None },
            &[tag_info("v1.0")],
            "v1.0",
        )
        .expect_err("a duplicate tag must be refused before running git");
        assert!(error.contains("already exists"), "{error}");
    }

    #[test]
    fn create_tag_prompt_allows_head_when_no_commit_is_selected() {
        assert!(
            validate_tag_prompt(&TagPromptKind::Create { target: None }, &[], "v1.0").is_ok(),
            "tagging HEAD needs no commit target"
        );
    }

    #[test]
    fn delete_tag_prompt_refuses_a_tag_that_disappeared() {
        let error = validate_tag_prompt(
            &TagPromptKind::Delete {
                name: "v1.0".to_string(),
            },
            &[tag_info("v2.0")],
            "v1.0",
        )
        .expect_err("a tag deleted elsewhere must not be deleted twice");
        assert!(error.contains("no longer exists"), "{error}");

        assert!(validate_tag_prompt(
            &TagPromptKind::ForceDelete {
                name: "v1.0".to_string()
            },
            &[tag_info("v1.0")],
            "v1.0",
        )
        .is_ok());
    }

    #[test]
    fn commit_menu_offers_rewrite_rows_by_position() {
        let tip = commit_menu_with(true, true, false, false, true);
        assert_eq!(
            styled_labels(&tip),
            vec![
                ("Undo last commit", false),
                ("Amend commit", false),
                ("Checkout commit", false),
                ("Create branch from commit", false),
                ("Cherry-pick…", false),
                ("Revert commit", false),
                ("Reset branch here", true),
                ("Create tag here…", false),
                ("Move commit down", true),
            ]
        );
        assert_eq!(
            action_rows(&tip),
            vec![
                ContextAction::UndoCommit {
                    repo_id: "repo-1".to_string(),
                },
                ContextAction::AmendCommit {
                    repo_id: "repo-1".to_string(),
                    subject: "Tighten the menu".to_string(),
                    body: "The original description.".to_string(),
                },
                ContextAction::CheckoutCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateBranchFromCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CherryPickCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234".to_string(),
                },
                ContextAction::RevertCommit {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::ResetBranchHere {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234def5678".to_string(),
                },
                ContextAction::CreateTag {
                    repo_id: "repo-1".to_string(),
                    target: Some("abc1234def5678".to_string()),
                },
                ContextAction::MoveCommitDown {
                    repo_id: "repo-1".to_string(),
                    sha: "abc1234".to_string(),
                },
            ]
        );

        let older = commit_menu_with(false, false, true, true, true);
        assert_eq!(
            styled_labels(&older),
            vec![
                ("Checkout commit", false),
                ("Create branch from commit", false),
                ("Cherry-pick…", false),
                ("Revert commit", false),
                ("Reset branch here", true),
                ("Create tag here…", false),
                ("Squash commits up to here", true),
                ("Move commit up", true),
                ("Move commit down", true),
            ]
        );

        let root = commit_menu_with(false, false, false, false, false);
        assert_eq!(
            styled_labels(&root),
            vec![
                ("Checkout commit", false),
                ("Create branch from commit", false),
                ("Cherry-pick…", false),
                ("Revert commit", false),
                ("Reset branch here", true),
                ("Create tag here…", false),
            ]
        );
    }

    #[test]
    fn commit_menu_flags_follow_position_and_merge_parentage() {
        let mut repo = repo_with_commits(&["tip0001", "mid0002", "old0003"]);
        repo.has_remote = false;
        assert_eq!(commit_menu_flags(&repo, 0), (false, false, true));
        assert_eq!(commit_menu_flags(&repo, 1), (true, true, true));
        // The oldest loaded row may still have older commits beyond the page;
        // the engine refuses the root commit itself.
        assert_eq!(commit_menu_flags(&repo, 2), (true, true, true));

        // A merge in the rewritten range hides every reorder/squash action.
        repo.recent_commits[1].is_merge = true;
        assert_eq!(commit_menu_flags(&repo, 0), (false, false, false));
        assert_eq!(commit_menu_flags(&repo, 1), (false, false, false));
        assert_eq!(commit_menu_flags(&repo, 2), (false, false, false));

        // The root commit has no parent, so it offers no rewrite actions.
        repo.recent_commits[1].is_merge = false;
        repo.recent_commits[2].has_parent = false;
        assert_eq!(commit_menu_flags(&repo, 2), (false, false, false));
    }

    #[test]
    fn squash_prefill_uses_newest_subject_and_lists_the_range() {
        let repo = repo_with_commits(&["aaa1111", "bbb2222", "ccc3333"]);
        let range = &repo.recent_commits[..2];
        let (summary, body) = squash_message_prefill(range);
        assert_eq!(summary, "subject of aaa1111");
        assert_eq!(
            body,
            "Squashed commits:\n- bbb2222 subject of bbb2222\n- aaa1111 subject of aaa1111"
        );
        assert!(!body.contains("ccc3333"));
    }

    #[test]
    fn squash_refusal_reports_dirty_pushed_merge_and_root_ranges() {
        let mut repo = repo_with_commits(&["tip0001", "mid0002", "old0003"]);
        repo.has_remote = false;
        let range = repo.recent_commits[..2].to_vec();
        assert!(squash_refusal(&repo, &range).is_none());
        assert!(squash_refusal(&repo, &repo.recent_commits[..1])
            .unwrap()
            .contains("two commits"));

        repo.uncommitted_files.push(ChangedFile {
            path: "src/lib.rs".to_string(),
            status: FileChangeStatus::Modified,
            staged: false,
            additions: 1,
            deletions: 0,
            diff_preview: Vec::new(),
            preview_truncated: false,
            orig_path: None,
            lfs: false,
            submodule: false,
        });
        assert!(squash_refusal(&repo, &range)
            .unwrap()
            .contains("uncommitted"));
        repo.uncommitted_files.clear();

        let mut merge = repo.clone();
        merge.recent_commits[0].is_merge = true;
        assert!(squash_refusal(&merge, &merge.recent_commits[..2])
            .unwrap()
            .contains("merge commit"));

        let mut root = repo.clone();
        root.recent_commits[1].has_parent = false;
        assert!(squash_refusal(&root, &root.recent_commits[..2])
            .unwrap()
            .contains("initial commit"));

        repo.has_remote = true;
        repo.local_only_commits.clear();
        assert!(squash_refusal(&repo, &range)
            .unwrap()
            .contains("already on the remote"));
        for commit in &repo.recent_commits {
            repo.local_only_commits.insert(commit.full_sha.clone());
        }
        assert!(squash_refusal(&repo, &range).is_none());
    }

    #[test]
    fn move_refusal_reports_boundaries_pushed_and_merge_neighbors() {
        let mut repo = repo_with_commits(&["tip0001", "mid0002", "old0003"]);
        repo.has_remote = false;
        assert!(move_refusal(&repo, 0, true)
            .unwrap()
            .contains("cannot move up"));
        assert!(move_refusal(&repo, 1, true).is_none());
        assert!(move_refusal(&repo, 1, false).is_none());

        repo.recent_commits[2].has_parent = false;
        assert!(move_refusal(&repo, 1, false)
            .unwrap()
            .contains("below the initial commit"));
        assert!(move_refusal(&repo, 2, false)
            .unwrap()
            .contains("initial commit"));
        assert!(move_refusal(&repo, 2, true)
            .unwrap()
            .contains("initial commit"));
        repo.recent_commits[2].has_parent = true;

        repo.recent_commits[0].is_merge = true;
        assert!(move_refusal(&repo, 1, true)
            .unwrap()
            .contains("merge commit"));
        repo.recent_commits[0].is_merge = false;
        repo.recent_commits[1].is_merge = true;
        assert!(move_refusal(&repo, 2, false)
            .unwrap()
            .contains("merge commit"));
        repo.recent_commits[1].is_merge = false;

        repo.uncommitted_files.push(ChangedFile {
            path: "src/lib.rs".to_string(),
            status: FileChangeStatus::Modified,
            staged: false,
            additions: 1,
            deletions: 0,
            diff_preview: Vec::new(),
            preview_truncated: false,
            orig_path: None,
            lfs: false,
            submodule: false,
        });
        assert!(move_refusal(&repo, 1, true)
            .unwrap()
            .contains("uncommitted"));
        repo.uncommitted_files.clear();

        repo.has_remote = true;
        repo.local_only_commits.clear();
        assert!(move_refusal(&repo, 1, true)
            .unwrap()
            .contains("already on the remote"));
        for commit in &repo.recent_commits {
            repo.local_only_commits.insert(commit.full_sha.clone());
        }
        assert!(move_refusal(&repo, 1, true).is_none());

        let body = move_confirmation_body("abc1234", true);
        assert!(body.contains("abc1234"));
        assert!(body.contains("up (newer)"));
        assert!(body.contains("backup ref"));
        assert!(move_confirmation_body("abc1234", false).contains("down (older)"));
    }

    #[test]
    fn clone_cancellation_is_reported_as_a_cancelled_state() {
        let cancelled = anyhow::Error::new(vantage_core::AppError::cancelled());
        assert_eq!(clone_failure(&cancelled), CloneFailure::Cancelled);

        let failed = anyhow::Error::new(vantage_core::AppError::other("disk full"));
        assert_eq!(
            clone_failure(&failed),
            CloneFailure::Failed("Clone failed: disk full".to_string())
        );
    }

    #[gpui::test]
    fn clone_cancel_button_stops_the_clone_without_closing_the_dialog(
        cx: &mut gpui::TestAppContext,
    ) {
        use gpui::{AppContext, Modifiers};

        let app = cx.new(VantageApp::new);
        let (_root, cx) =
            cx.add_window_view(|_window, _cx| crate::root::RootView::new(app.clone()));
        let cancel = vantage_core::CancelToken::new();

        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_clone_modal(cx);
                app.is_cloning = true;
                app.clone_cancel = Some(cancel.clone());
                app.clone_progress = Some("Receiving objects: 42%".to_string());
                cx.notify();
            });
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let button = cx
            .debug_bounds("clone-cancel")
            .expect("the clone dialog renders a cancel button");
        cx.simulate_click(button.center(), Modifiers::none());

        assert!(
            cancel.is_cancelled(),
            "Cancel must signal the child process"
        );
        let (open, cloning, progress) = cx.update(|_window, cx| {
            let app = app.read(cx);
            (
                app.is_clone_modal_open,
                app.is_cloning,
                app.clone_progress.clone(),
            )
        });
        assert!(open, "the dialog stays open until cancellation completes");
        assert!(cloning, "the UI waits for the child to be reaped");
        assert_eq!(progress.as_deref(), Some("Cancelling\u{2026}"));
    }

    fn scan_preview(paths: &[&str], scanned: usize) -> ScanPreview {
        ScanPreview::new(
            std::path::Path::new("/tmp/workspace"),
            scanned,
            paths.iter().map(PathBuf::from).collect(),
        )
    }

    #[test]
    fn scan_preview_starts_with_every_candidate_ticked() {
        let scan = scan_preview(&["/tmp/workspace/one", "/tmp/workspace/two"], 2);
        assert!(scan.all_selected());
        assert_eq!(scan.selected_count(), 2);
        assert_eq!(
            scan.selected_paths(),
            vec![
                "/tmp/workspace/one".to_string(),
                "/tmp/workspace/two".to_string()
            ]
        );
        assert_eq!(scan.candidates[0].name, "one");
        assert_eq!(scan.folder, "/tmp/workspace");
    }

    #[test]
    fn scan_preview_selection_tracks_rows_and_select_all() {
        let mut scan = scan_preview(&["/tmp/workspace/one", "/tmp/workspace/two"], 2);

        scan.toggle("/tmp/workspace/one");
        assert!(!scan.all_selected());
        assert_eq!(scan.selected_count(), 1);
        assert_eq!(
            scan.selected_paths(),
            vec!["/tmp/workspace/two".to_string()]
        );

        scan.set_all(false);
        assert!(scan.selected_paths().is_empty());
        scan.set_all(true);
        assert!(scan.all_selected());

        // An unknown path is ignored rather than creating a phantom row.
        scan.toggle("/tmp/workspace/missing");
        assert_eq!(scan.candidates.len(), 2);
    }

    #[test]
    fn scan_preview_keeps_only_the_failed_rows_for_a_retry() {
        let mut scan = scan_preview(
            &[
                "/tmp/workspace/one",
                "/tmp/workspace/two",
                "/tmp/workspace/three",
            ],
            3,
        );
        let failed: HashSet<String> = ["/tmp/workspace/two".to_string()].into_iter().collect();
        scan.retain_paths(&failed);

        assert_eq!(scan.candidates.len(), 1);
        assert_eq!(scan.candidates[0].path, "/tmp/workspace/two");
        assert_eq!(scan.scanned, 1);
    }

    #[test]
    fn batch_failure_message_names_the_first_failures_and_caps_the_rest() {
        let failures = vec![
            (
                "/tmp/workspace/a".to_string(),
                "not a repository".to_string(),
            ),
            (
                "/tmp/workspace/b".to_string(),
                "permission denied".to_string(),
            ),
            ("/tmp/workspace/c".to_string(), "path missing".to_string()),
            ("/tmp/workspace/d".to_string(), "already added".to_string()),
        ];

        let all_failed = scan_failure_message(0, &failures);
        assert!(all_failed.starts_with("None of the 4 selected repositories"));
        assert!(all_failed.contains("a: not a repository"));
        assert!(all_failed.contains("c: path missing"));
        assert!(all_failed.ends_with("and 1 more"));

        let partial = scan_failure_message(2, &failures[..1]);
        assert!(partial.starts_with("Added 2 of 3 repositories."));
        assert!(partial.contains("a: not a repository"));
    }

    #[test]
    fn fetch_ages_read_in_words() {
        assert_eq!(relative_fetch_age(Duration::from_secs(0)), "just now");
        assert_eq!(relative_fetch_age(Duration::from_secs(59)), "just now");
        assert_eq!(relative_fetch_age(Duration::from_secs(60)), "1 minute ago");
        assert_eq!(
            relative_fetch_age(Duration::from_secs(2 * 60)),
            "2 minutes ago"
        );
        assert_eq!(
            relative_fetch_age(Duration::from_secs(59 * 60)),
            "59 minutes ago"
        );
        assert_eq!(
            relative_fetch_age(Duration::from_secs(60 * 60)),
            "1 hour ago"
        );
        assert_eq!(
            relative_fetch_age(Duration::from_secs(3 * 3_600)),
            "3 hours ago"
        );
        assert_eq!(
            relative_fetch_age(Duration::from_secs(24 * 3_600)),
            "1 day ago"
        );
        assert_eq!(
            relative_fetch_age(Duration::from_secs(2 * 24 * 3_600)),
            "2 days ago"
        );
    }

    #[test]
    fn inventory_search_matches_name_path_and_group() {
        let mut repo = repo_with(Vec::new());
        repo.name = "Vantage".to_string();
        repo.local_path = "/Users/me/Projects/Vantage".to_string();
        repo.workspace = "Client Work".to_string();

        assert!(repo_matches_search(&repo, "vantage"));
        assert!(repo_matches_search(&repo, "projects"));
        assert!(repo_matches_search(&repo, "client"));
        assert!(!repo_matches_search(&repo, "github"));
    }

    #[gpui::test]
    fn search_narrows_the_inventory_and_survives_section_switches(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        app.update(cx, |app, cx| {
            let mut second = repo_with(Vec::new());
            second.id = "repo-2".to_string();
            second.name = "notes".to_string();
            second.local_path = "/tmp/notes".to_string();
            second.workspace = "Personal".to_string();
            app.repos = vec![repo_with(vec![file("src/lib.rs", false)]), second];
            app.selected_repo_id = None;
            app.repo_search.set("fix");

            assert_eq!(app.filtered_repos().len(), 1);
            assert_eq!(app.filtered_repos()[0].id, "repo-1");

            app.active_section = NavSection::Attention;
            assert_eq!(
                app.repo_search.value, "fix",
                "the query outlives a section switch"
            );
            assert_eq!(app.filtered_repos().len(), 1);

            app.repo_search.set("nothing-matches");
            assert!(app.filtered_repos().is_empty());

            app.repo_search.clear();
            assert_eq!(
                app.filtered_repos().len(),
                1,
                "clearing the search reveals the attention list again"
            );
            cx.notify();
        });
    }

    // ---- tags -------------------------------------------------------------

    fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A real git repository on disk, registered in a real backend.
    struct TagFixture {
        dir: PathBuf,
        work: PathBuf,
        repo_id: String,
    }

    impl TagFixture {
        fn new(name: &str) -> (Self, Backend) {
            let dir = temp_state_dir(name);
            let work = dir.join("work");
            std::fs::create_dir_all(&work).unwrap();
            run_git(&work, &["init", "-q", "-b", "main"]);
            run_git(&work, &["config", "user.name", "QA"]);
            run_git(&work, &["config", "user.email", "qa@example.com"]);
            run_git(&work, &["config", "commit.gpgsign", "false"]);
            std::fs::write(work.join("a.txt"), "one\n").unwrap();
            run_git(&work, &["add", "a.txt"]);
            run_git(&work, &["commit", "-q", "-m", "first"]);

            let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
            let repo = backend.add_repo(work.to_str().unwrap()).unwrap();
            (
                Self {
                    dir,
                    work,
                    repo_id: repo.id,
                },
                backend,
            )
        }

        fn head(&self) -> String {
            run_git(&self.work, &["rev-parse", "HEAD"])
        }

        fn tags(&self) -> Vec<String> {
            run_git(&self.work, &["tag", "-l"])
                .lines()
                .map(str::to_string)
                .collect()
        }

        /// The object type `name` points at: `tag` for annotated, `commit` for
        /// lightweight.
        fn tag_object_type(&self, name: &str) -> String {
            run_git(&self.work, &["cat-file", "-t", name])
        }

        /// Add a bare local origin, so push tests run against a real remote
        /// ref without the network.
        fn origin(&self) -> PathBuf {
            let origin = self.dir.join("origin.git");
            std::fs::create_dir_all(&origin).unwrap();
            run_git(&origin, &["init", "-q", "--bare"]);
            run_git(
                &self.work,
                &["remote", "add", "origin", origin.to_str().unwrap()],
            );
            origin
        }

        /// Add a bare local origin and push `tag` to it.
        fn origin_with_tag(&self, tag: &str) -> PathBuf {
            let origin = self.origin();
            run_git(&self.work, &["tag", tag]);
            let refspec = format!("refs/tags/{tag}:refs/tags/{tag}");
            run_git(&self.work, &["push", "-q", "origin", &refspec]);
            origin
        }
    }

    impl Drop for TagFixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    fn open_tag_window<'a>(
        cx: &'a mut TestAppContext,
        backend: Backend,
        repo_id: &str,
    ) -> (gpui::Entity<VantageApp>, &'a mut VisualTestContext) {
        let repos = backend.snapshot().0;
        let app = cx.new(|cx| VantageApp::with_backend(cx, backend));
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos = repos;
                app.open_workspace(repo_id.to_string(), cx);
            });
        });
        (app, window)
    }

    /// Let the details load and its result reach the UI.
    fn settle(window: &mut VisualTestContext) {
        for _ in 0..3 {
            window.run_until_parked();
            draw(window);
        }
    }

    fn toast_message(window: &mut VisualTestContext, app: &gpui::Entity<VantageApp>) -> String {
        window
            .update(|_window, cx| {
                app.read(cx)
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
            })
            .unwrap_or_default()
    }

    #[gpui::test]
    fn tag_prompt_focuses_the_name_then_tab_reaches_the_message(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        draw(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_tag_prompt("repo-1", TagPromptKind::Create { target: None }, cx);
            });
        });
        draw(window);

        let name = window.update(|_window, cx| app.read(cx).field_focus(FieldId::TagName));
        let message = window.update(|_window, cx| app.read(cx).field_focus(FieldId::TagMessage));
        assert!(
            focused(window, &name),
            "the tag dialog opens on its name field"
        );

        window.simulate_keystrokes("tab");
        assert!(
            focused(window, &message),
            "Tab moves to the optional message"
        );

        window.simulate_keystrokes("shift-tab");
        assert!(focused(window, &name), "Shift+Tab walks back");
    }

    #[gpui::test]
    fn tag_prompt_keeps_its_repository_after_the_selection_changes(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-1", "alpha"), repo_named("repo-2", "beta")];
                app.selected_repo_id = Some("repo-1".to_string());
                app.start_tag_prompt(
                    "repo-1",
                    TagPromptKind::Delete {
                        name: "v1.0".to_string(),
                    },
                    cx,
                );

                // The user moves to another repository before answering.
                app.selected_repo_id = Some("repo-2".to_string());
                app.submit_tag_prompt(cx);

                assert!(
                    app.busy_repos.contains_key("repo-1"),
                    "the delete must run against the repository that opened the prompt"
                );
                assert!(
                    !app.busy_repos.contains_key("repo-2"),
                    "the selection at submit time must not receive the operation"
                );
            });
        });
    }

    #[gpui::test]
    fn tag_prompt_refuses_a_repository_that_is_gone(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-2", "beta")];
                app.selected_repo_id = Some("repo-2".to_string());
                app.start_tag_prompt(
                    "repo-1",
                    TagPromptKind::Delete {
                        name: "v1.0".to_string(),
                    },
                    cx,
                );

                app.submit_tag_prompt(cx);

                assert!(
                    app.busy_repos.is_empty(),
                    "nothing may run when the prompt's repository is gone"
                );
                assert!(app.tag_prompt.is_none());
                let toast = app
                    .toast
                    .as_ref()
                    .map(|toast| toast.message.clone())
                    .unwrap_or_default();
                assert!(
                    toast.contains("no longer in the workspace"),
                    "expected a target error, got {toast:?}"
                );
            });
        });
    }

    #[gpui::test]
    fn enter_in_the_tag_prompt_creates_an_annotated_tag(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_create_annotated");
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_tag_prompt(&fixture.repo_id, TagPromptKind::Create { target: None }, cx);
            });
        });
        draw(window);

        window.simulate_input("v1.0");
        window.simulate_keystrokes("tab");
        window.simulate_input("Release 1.0");
        window.simulate_keystrokes("enter");
        settle(window);

        assert_eq!(fixture.tags(), vec!["v1.0".to_string()]);
        assert_eq!(
            fixture.tag_object_type("v1.0"),
            "tag",
            "a message makes the tag annotated"
        );
        assert_eq!(
            fixture.head(),
            run_git(&fixture.work, &["rev-parse", "v1.0^{commit}"]),
            "the tag points at HEAD"
        );
        assert!(
            toast_message(window, &app).contains("Created v1.0"),
            "a successful create reports itself"
        );
        assert!(
            window.update(|_window, cx| app.read(cx).tag_prompt.is_none()),
            "the dialog closes once the tag is created"
        );
    }

    #[gpui::test]
    fn an_empty_tag_message_creates_a_lightweight_tag(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_create_lightweight");
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_tag_prompt(&fixture.repo_id, TagPromptKind::Create { target: None }, cx);
            });
        });
        draw(window);

        window.simulate_input("v2.0");
        window.update(|_window, cx| {
            app.update(cx, |app, _cx| {
                // Whitespace-only text is not a message: trim decides.
                app.tag_message_field.set("   ".to_string());
            });
        });
        window.simulate_keystrokes("enter");
        settle(window);

        assert_eq!(fixture.tags(), vec!["v2.0".to_string()]);
        assert_eq!(
            fixture.tag_object_type("v2.0"),
            "commit",
            "an empty message keeps the tag lightweight"
        );
    }

    #[gpui::test]
    fn push_all_from_the_tags_header_pushes_every_tag(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_push_all");
        let origin = fixture.origin();
        run_git(&fixture.work, &["tag", "v1.0"]);
        run_git(&fixture.work, &["tag", "v2.0"]);
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.inspector_tab = InspectorTab::Branches;
                cx.notify();
            });
        });
        draw(window);

        let button = window
            .debug_bounds("workbench-tags-push-all")
            .expect("the Push all action is offered while a remote exists");
        window.simulate_click(button.center(), Modifiers::none());
        settle(window);

        let remote = run_git(&origin, &["tag", "-l"]);
        assert!(remote.lines().any(|tag| tag == "v1.0"), "{remote}");
        assert!(remote.lines().any(|tag| tag == "v2.0"), "{remote}");
    }

    #[gpui::test]
    fn branches_section_stays_empty_while_tags_render(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        app.update(cx, |app, _cx| {
            let mut repo = repo_with(Vec::new());
            repo.tags = vec![TagInfo {
                name: "v1.0".to_string(),
                target: "abc1234".to_string(),
                annotated: false,
                message: None,
                date: None,
            }];
            app.repos = vec![repo];
            app.selected_repo_id = Some("repo-1".to_string());
            app.active_section = NavSection::Changes;
            app.inspector_tab = InspectorTab::Branches;
        });
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        draw(window);

        assert!(
            window.debug_bounds("workbench-tags").is_some(),
            "tags still render when there is no branch card"
        );
        assert!(window.debug_bounds("workbench-tag-v1.0").is_some());
    }

    #[gpui::test]
    fn commit_row_menu_targets_the_full_sha(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_commit_menu");
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.inspector_tab = InspectorTab::Commits;
                cx.notify();
            });
        });
        draw(window);

        let short = window.update(|_window, cx| {
            app.read(cx)
                .selected_repo()
                .and_then(|repo| repo.recent_commits.first())
                .map(|commit| commit.sha.clone())
                .expect("the fixture commit is listed")
        });
        let full = fixture.head();
        let selector: &'static str =
            Box::leak(format!("workbench-commit-{short}").into_boxed_str());
        let bounds = window
            .debug_bounds(selector)
            .expect("the commit row is drawn");
        window.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
        draw(window);

        let menu = window
            .update(|_window, cx| app.read(cx).context_menu.clone())
            .expect("right-click opens the commit menu");
        match &menu {
            ContextMenu::Commit { full_sha, .. } => {
                assert_eq!(full_sha, &full, "the menu carries the full object name");
            }
            other => panic!("expected a commit menu, got {other:?}"),
        }

        let action = action_rows(&menu)
            .into_iter()
            .find(|action| matches!(action, ContextAction::CreateTag { .. }))
            .expect("the commit menu offers Create tag here");
        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.run_context_action(&action, cx));
        });

        let prompt = window.update(|_window, cx| app.read(cx).tag_prompt.clone());
        assert_eq!(
            prompt.map(|prompt| prompt.kind),
            Some(TagPromptKind::Create { target: Some(full) }),
            "the prompt tags the commit the menu was opened on"
        );
    }

    #[gpui::test]
    fn tag_row_menu_deletes_after_a_confirm(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_row_delete");
        run_git(&fixture.work, &["tag", "v1.0"]);
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.inspector_tab = InspectorTab::Branches;
                cx.notify();
            });
        });
        draw(window);

        let bounds = window
            .debug_bounds("workbench-tag-v1.0")
            .expect("the tag row is drawn");
        window.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
        draw(window);

        let menu = window
            .update(|_window, cx| app.read(cx).context_menu.clone())
            .expect("right-click opens the tag menu");
        let action = action_rows(&menu)
            .into_iter()
            .find(|action| matches!(action, ContextAction::DeleteTag { .. }))
            .expect("the tag menu offers Delete tag");
        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.run_context_action(&action, cx));
        });
        draw(window);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).tag_prompt.as_ref().map(|p| p.kind.clone())),
            Some(TagPromptKind::Delete {
                name: "v1.0".to_string()
            }),
            "delete asks for a confirmation first"
        );

        let confirm = window
            .debug_bounds("tag-modal-confirm")
            .expect("the confirmation dialog renders its button");
        window.simulate_click(confirm.center(), Modifiers::none());
        settle(window);

        assert!(fixture.tags().is_empty(), "the confirmed tag is gone");
    }

    #[gpui::test]
    fn deleting_a_tag_that_exists_on_origin_asks_for_force(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_delete_force");
        let origin = fixture.origin_with_tag("v1.0");
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_tag_prompt(
                    &fixture.repo_id,
                    TagPromptKind::Delete {
                        name: "v1.0".to_string(),
                    },
                    cx,
                );
                app.submit_tag_prompt(cx);
            });
        });
        settle(window);

        assert_eq!(
            window.update(|_window, cx| app.read(cx).tag_prompt.as_ref().map(|p| p.kind.clone())),
            Some(TagPromptKind::ForceDelete {
                name: "v1.0".to_string()
            }),
            "a tag that is still on origin needs an explicit second confirmation"
        );
        assert_eq!(
            fixture.tags(),
            vec!["v1.0".to_string()],
            "the refused delete leaves the local tag alone"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.submit_tag_prompt(cx));
        });
        settle(window);

        assert!(
            fixture.tags().is_empty(),
            "the forced retry deletes locally"
        );
        assert_eq!(
            run_git(&origin, &["tag", "-l"]),
            "v1.0",
            "the remote tag is deliberately left behind"
        );
        assert!(
            window.update(|_window, cx| app.read(cx).tag_prompt.is_none()),
            "the dialog closes after the forced delete"
        );
    }

    #[gpui::test]
    fn workbench_shows_tags_and_commit_chips(cx: &mut TestAppContext) {
        let (fixture, backend) = TagFixture::new("tag_workbench_render");
        run_git(&fixture.work, &["tag", "v1.0"]);
        let (app, window) = open_tag_window(cx, backend, &fixture.repo_id);
        settle(window);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.inspector_tab = InspectorTab::Branches;
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("workbench-tags").is_some(),
            "the Branches tab renders the Tags section"
        );
        assert!(
            window.debug_bounds("workbench-tag-v1.0").is_some(),
            "each tag gets its own row"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.inspector_tab = InspectorTab::Commits;
                cx.notify();
            });
        });
        draw(window);
        assert!(
            window.debug_bounds("workbench-commit-tag-v1.0").is_some(),
            "the commit the tag points at shows a tag chip"
        );
    }

    #[gpui::test]
    fn tags_header_offers_create_at_head(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Branches;
                cx.notify();
            });
        });
        draw(window);

        let bounds = window
            .debug_bounds("workbench-tag-new")
            .expect("the Tags header offers a create action");
        window.simulate_click(bounds.center(), Modifiers::none());
        draw(window);

        assert_eq!(
            window.update(|_window, cx| {
                app.read(cx)
                    .tag_prompt
                    .as_ref()
                    .map(|prompt| prompt.kind.clone())
            }),
            Some(TagPromptKind::Create { target: None }),
            "the header action tags HEAD"
        );
    }

    #[gpui::test]
    fn escape_closes_the_tag_prompt(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.selected_repo_id = Some("repo-1".to_string());
                app.active_section = NavSection::Changes;
                app.inspector_tab = InspectorTab::Branches;
                app.start_tag_prompt("repo-1", TagPromptKind::Create { target: None }, cx);
            });
        });
        draw(window);

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).tag_prompt.is_none()),
            "Escape in the name field cancels the create prompt"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.start_tag_prompt(
                    "repo-1",
                    TagPromptKind::Delete {
                        name: "v1.0".to_string(),
                    },
                    cx,
                );
            });
        });
        draw(window);

        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).tag_prompt.is_none()),
            "Escape on the delete card cancels it too"
        );
    }

    /// A window whose persistence points at a temporary state file, so a test
    /// can exercise save paths without touching the real workspace.
    fn open_window_with_state<'a>(
        cx: &'a mut TestAppContext,
        name: &str,
        repos: Vec<Repository>,
    ) -> (gpui::Entity<VantageApp>, &'a mut VisualTestContext, PathBuf) {
        let dir = temp_state_dir(name);
        let state_path = dir.join("state.json");
        // Seed the backend with the same rows the window shows, so an action
        // that persists by repo id (rename) resolves in both places.
        let mut persisted = vantage_core::persist::PersistedState::default();
        for (index, repo) in repos.iter().enumerate() {
            let folder = std::path::Path::new(&repo.local_path)
                .file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| repo.name.clone());
            persisted.repos.push(vantage_core::state::RepoEntry {
                id: repo.id.clone(),
                path: expand_home(&repo.local_path).to_string_lossy().to_string(),
                name: folder,
                alias: repo.alias.clone(),
                branch: Some(repo.current_branch.clone()),
                pinned: false,
                order: index as u32 + 1,
                marker: None,
                notes: Vec::new(),
                last_opened_at: None,
            });
        }
        std::fs::write(&state_path, serde_json::to_string(&persisted).unwrap()).unwrap();
        let backend = Backend::with_state_path(state_path.clone()).expect("temp backend");
        let app = cx.new(|cx| VantageApp::build(cx, Some(std::sync::Arc::new(backend)), None));
        let (_root, window) = cx.add_window_view(|_window, _cx| RootView::new(app.clone()));
        window.update(|_window, cx| crate::menu::install(cx, app.clone()));
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.repos = repos;
                app.selected_repo_id = None;
                app.settings.right_panel_open = false;
                cx.notify();
            });
        });
        (app, window, state_path)
    }

    fn read_state(path: &std::path::Path) -> vantage_core::persist::PersistedState {
        let json = std::fs::read_to_string(path).expect("state file was written");
        serde_json::from_str(&json).expect("state file is valid")
    }

    fn git_available() -> bool {
        std::process::Command::new("git")
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    fn git_init(dir: &std::path::Path) {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["init", "-q"])
            .output()
            .expect("run git init");
        assert!(out.status.success(), "git init failed");
    }

    #[test]
    fn file_menu_offers_open_ignore_and_discard_in_order() {
        let menu = file_menu();
        assert_eq!(
            styled_labels(&menu),
            vec![
                ("Open in editor", false),
                ("Add to .gitignore", false),
                ("Discard changes", true),
            ]
        );
        assert_eq!(
            action_rows(&menu),
            vec![
                ContextAction::OpenFileInEditor {
                    repo_id: "repo-1".to_string(),
                    path: "src/lib.rs".to_string(),
                },
                ContextAction::IgnoreFile {
                    repo_id: "repo-1".to_string(),
                    path: "src/lib.rs".to_string(),
                },
                ContextAction::DiscardFile {
                    repo_id: "repo-1".to_string(),
                    path: "src/lib.rs".to_string(),
                },
            ]
        );
    }

    #[test]
    fn the_alternate_editor_row_only_appears_when_one_is_configured() {
        let menu = ContextMenu::File {
            repo_id: "repo-1".to_string(),
            path: "src/lib.rs".to_string(),
            has_alternate: true,
            x: 0.0,
            y: 0.0,
        };
        let labels = styled_labels(&menu);
        assert_eq!(labels[0].0, "Open in editor");
        assert_eq!(labels[1].0, "Open in alternate editor");
        assert_eq!(
            action_rows(&menu)[1],
            ContextAction::OpenFileInAlternateEditor {
                repo_id: "repo-1".to_string(),
                path: "src/lib.rs".to_string(),
            }
        );
    }

    // ---- repository management UX ---------------------------------------

    #[gpui::test]
    fn renaming_a_repository_changes_only_its_display_name(cx: &mut TestAppContext) {
        let mut repo = list_repo("repo-1", "alpha", 0);
        repo.local_path = "/tmp/alpha".to_string();
        let (app, window, state_path) = open_window_with_state(cx, "alias", vec![repo]);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.start_alias_prompt("repo-1", cx));
        });
        draw(window);
        let field = window.update(|_window, cx| app.read(cx).field_focus(FieldId::RepoAlias));
        assert!(focused(window, &field), "the rename field opens focused");

        window.simulate_input("Payments API");
        window.simulate_keystrokes("enter");

        let (name, prompt) = window.update(|_window, cx| {
            let app = app.read(cx);
            (app.repos[0].name.clone(), app.alias_prompt.clone())
        });
        assert_eq!(name, "Payments API");
        assert!(prompt.is_none(), "saving closes the dialog");
        let persisted = read_state(&state_path);
        assert_eq!(persisted.repos[0].alias.as_deref(), Some("Payments API"));
        assert_eq!(
            persisted.repos[0].path, "/tmp/alpha",
            "renaming keeps the folder path"
        );

        // Re-opening prefills the alias; emptying the field clears it and the
        // folder name comes back.
        window.update(|_window, cx| {
            app.update(cx, |app, cx| app.start_alias_prompt("repo-1", cx));
        });
        draw(window);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).alias_field.value.clone()),
            "Payments API"
        );
        window.update(|_window, cx| {
            app.update(cx, |app, _cx| app.alias_field.clear());
        });
        window.simulate_keystrokes("enter");

        assert_eq!(
            window.update(|_window, cx| app.read(cx).repos[0].name.clone()),
            "alpha",
            "clearing restores the folder name"
        );
        assert_eq!(read_state(&state_path).repos[0].alias, None);
    }

    #[gpui::test]
    fn double_clicking_a_changed_file_opens_the_editor(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                // A command that cannot resolve: opening fails with a toast,
                // which is observable without launching anything.
                app.settings.editor_command = "definitely-not-an-editor".to_string();
                app.open_workspace("repo-1".to_string(), cx);
            });
        });
        draw(window);

        let row = window
            .debug_bounds("workbench-file-src/lib.rs")
            .expect("the changed file row is drawn");

        window.simulate_click(row.center(), Modifiers::none());
        assert!(
            window.update(|_window, cx| app.read(cx).toast.is_none()),
            "one click only previews the file"
        );

        window.simulate_event(gpui::MouseDownEvent {
            position: row.center(),
            modifiers: Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 2,
            first_mouse: false,
        });
        window.simulate_event(gpui::MouseUpEvent {
            position: row.center(),
            modifiers: Modifiers::none(),
            button: gpui::MouseButton::Left,
            click_count: 2,
        });

        let toast = window
            .update(|_window, cx| app.read(cx).toast.clone())
            .expect("double-click tried to open the editor");
        assert!(
            toast.message.contains("Could not open the editor"),
            "unexpected toast: {}",
            toast.message
        );
    }

    #[gpui::test]
    fn a_batch_add_keeps_valid_repositories_and_reports_skipped_paths(cx: &mut TestAppContext) {
        if !git_available() {
            eprintln!("skipping: git is not installed");
            return;
        }
        let (app, window, _state_path) = open_window_with_state(cx, "batch", Vec::new());
        let workspace = temp_state_dir("batch_drop");
        let one = workspace.join("one");
        let two = workspace.join("two");
        let plain = workspace.join("plain");
        for repo in [&one, &two] {
            std::fs::create_dir_all(repo).unwrap();
            git_init(repo);
        }
        std::fs::create_dir_all(&plain).unwrap();

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.add_repos_from_paths(
                    vec![workspace.clone(), plain.clone(), workspace.join("missing")],
                    None,
                    false,
                    cx,
                );
            });
        });
        window.run_until_parked();

        window.update(|_window, cx| {
            let app = app.read(cx);
            assert_eq!(app.repos.len(), 2, "both work trees were added");
            let toast = app.toast.as_ref().expect("the batch reports its result");
            assert!(
                toast.message.contains("Added 2 repositories"),
                "unexpected toast: {}",
                toast.message
            );
            assert!(
                toast.message.contains("Skipped 2"),
                "the non-repo and missing paths are reported: {}",
                toast.message
            );
        });

        std::fs::remove_dir_all(&workspace).ok();
    }

    #[test]
    fn recent_key_uses_open_time_then_activity() {
        let mut repo = repo_with(Vec::new());
        repo.last_activity_minutes = 30;
        assert_eq!(recent_key(&repo), (30, 30), "never opened: commit activity");

        repo.last_opened_minutes = Some(2);
        assert_eq!(recent_key(&repo), (2, 30), "an open is more recent");

        repo.last_activity_label = "no commits".to_string();
        repo.last_opened_minutes = None;
        repo.last_activity_minutes = 0;
        assert_eq!(
            recent_key(&repo),
            (i64::MAX, i64::MAX),
            "an empty repository sorts last instead of pretending to be new"
        );
    }

    #[gpui::test]
    fn opening_a_repository_records_it_for_the_recent_sort(cx: &mut TestAppContext) {
        let (app, window, state_path) =
            open_window_with_state(cx, "recent", vec![list_repo("repo-1", "alpha", 40)]);
        assert_eq!(
            window.update(|_window, cx| app.read(cx).repos[0].last_opened_minutes),
            None
        );

        window.update(|_window, cx| {
            app.update(cx, |app, _cx| app.mark_repo_opened("repo-1".to_string()));
        });
        assert_eq!(
            window.update(|_window, cx| app.read(cx).repos[0].last_opened_minutes),
            Some(0),
            "the row moves to the front immediately"
        );

        window.update(|_window, cx| {
            app.update(cx, |app, _cx| app.flush_state());
        });
        let persisted = read_state(&state_path);
        assert!(
            persisted.repos[0].last_opened_at.is_some(),
            "the open time is persisted for the next launch"
        );
    }

    #[gpui::test]
    fn a_launch_path_opens_a_repository_already_in_the_workspace(cx: &mut TestAppContext) {
        let mut repo = list_repo("repo-1", "alpha", 5);
        repo.local_path = "/tmp/alpha".to_string();
        let (app, window, _state_path) = open_window_with_state(cx, "launch", vec![repo]);

        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.open_launch_paths(vec![PathBuf::from("/tmp/alpha")], cx);
            });
        });
        window.run_until_parked();

        window.update(|_window, cx| {
            let app = app.read(cx);
            assert_eq!(app.selected_repo_id.as_deref(), Some("repo-1"));
            assert_eq!(
                app.active_section,
                NavSection::Changes,
                "the path opens the repository's workbench"
            );
            assert_eq!(
                app.repos[0].last_opened_minutes,
                Some(0),
                "opening from the CLI feeds the Recent sort"
            );
        });
    }

    #[gpui::test]
    fn co_author_entries_are_validated_and_deduped(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.composer_mut()
                    .co_author_input
                    .set("Jane Doe <jane@example.com>".to_string());
                app.add_co_author(cx);
                assert_eq!(
                    app.composer().co_authors,
                    vec!["Jane Doe <jane@example.com>".to_string()]
                );
                assert!(app.composer().co_author_error.is_none());
                assert!(app.composer().co_author_input.value.is_empty());

                // Same email, different spelling: refused with an inline hint.
                app.composer_mut()
                    .co_author_input
                    .set("Jane <JANE@example.com>".to_string());
                app.add_co_author(cx);
                assert_eq!(app.composer().co_authors.len(), 1);
                assert!(app.composer().co_author_error.is_some());

                app.composer_mut()
                    .co_author_input
                    .set("not an entry".to_string());
                app.add_co_author(cx);
                assert_eq!(app.composer().co_authors.len(), 1);
                assert!(app
                    .composer()
                    .co_author_error
                    .as_deref()
                    .unwrap_or_default()
                    .contains("Invalid co-author"));

                app.remove_co_author(0, cx);
                assert!(app.composer().co_authors.is_empty());
            });
        });
    }

    #[gpui::test]
    fn empty_commit_asks_for_confirmation_before_queueing(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                app.repos = vec![repo_named("repo-1", "alpha")];
                app.selected_repo_id = Some("repo-1".to_string());
                app.inspector_tab = InspectorTab::Changes;
                app.settings.right_panel_open = true;
                app.composer_mut().message.set("marker".to_string());
                app.composer_mut().allow_empty = true;

                app.commit_selected(cx);

                let prompt = app
                    .confirm
                    .as_ref()
                    .expect("an empty commit is confirmed first");
                assert!(matches!(&prompt.action, ConfirmAction::EmptyCommit { .. }));
                assert!(
                    app.busy_repos.is_empty(),
                    "nothing may run before the confirmation"
                );
            });
        });
    }

    #[gpui::test]
    fn author_prompt_starts_from_the_effective_identity_and_keeps_errors_inline(
        cx: &mut TestAppContext,
    ) {
        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, cx| {
                let mut repo = repo_named("repo-1", "alpha");
                repo.author = Some(crate::model::CommitIdentity {
                    name: "Ada Lovelace".to_string(),
                    email: "ada@example.com".to_string(),
                });
                app.repos = vec![repo];
                app.selected_repo_id = Some("repo-1".to_string());

                app.open_author_prompt(cx);
                let prompt = app.author_prompt.as_ref().expect("the dialog opens");
                assert_eq!(prompt.name.value, "Ada Lovelace");
                assert_eq!(prompt.email.value, "ada@example.com");

                app.author_prompt
                    .as_mut()
                    .unwrap()
                    .email
                    .set("not-an-email".to_string());
                app.submit_author_prompt(cx);
                assert!(
                    app.author_prompt
                        .as_ref()
                        .and_then(|prompt| prompt.error.as_deref())
                        .is_some_and(|error| error.contains("valid email")),
                    "invalid input stays in the dialog with a message"
                );
                assert!(app.author_prompt.is_some());
            });
        });
    }

    #[gpui::test]
    fn auto_push_is_off_by_default_and_toggles_per_repository(cx: &mut TestAppContext) {
        let app = cx.new(VantageApp::new);
        cx.update(|cx| {
            app.update(cx, |app, _cx| {
                assert!(!app.settings.auto_push_repos.contains("repo-1"));
                assert!(app.set_auto_push("repo-1", true));
                assert!(app.settings.auto_push_repos.contains("repo-1"));
                assert!(
                    !app.set_auto_push("repo-1", true),
                    "setting it again is a no-op"
                );
                assert!(app.set_auto_push("repo-1", false));
                assert!(!app.settings.auto_push_repos.contains("repo-1"));
            });
        });
    }
    #[test]
    fn auto_fetch_due_follows_the_interval_and_off_switch() {
        let start = Instant::now();
        let interval = Duration::from_secs(5 * 60);
        assert!(auto_fetch_due(5, None, start), "never fetched is due");
        assert!(
            !auto_fetch_due(5, Some(start), start + interval - Duration::from_secs(1)),
            "not due within the interval"
        );
        assert!(
            auto_fetch_due(5, Some(start), start + interval),
            "due at the interval"
        );
        assert!(!auto_fetch_due(0, None, start), "off is never due");
        assert!(
            !auto_fetch_due(0, Some(start), start + interval * 100),
            "off stays disabled"
        );
    }

    #[test]
    fn focus_fetch_is_throttled_to_sixty_seconds_and_needs_auto_fetch() {
        let start = Instant::now();
        assert!(focus_fetch_due(5, None, start), "never fetched is due");
        assert!(
            focus_fetch_due(60, None, start),
            "focus catches up even on a long interval"
        );
        assert!(
            !focus_fetch_due(5, Some(start), start + Duration::from_secs(59)),
            "not due within sixty seconds"
        );
        assert!(
            focus_fetch_due(5, Some(start), start + Duration::from_secs(60)),
            "due after sixty seconds"
        );
        assert!(!focus_fetch_due(0, None, start), "off is never due");
        assert!(
            !focus_fetch_due(0, Some(start), start + Duration::from_secs(3600)),
            "off stays disabled"
        );
    }

    #[test]
    fn recovery_result_requires_the_matching_load_request() {
        let request = LoadRequest {
            generation: 7,
            repo_id: "repo-1".to_string(),
            kind: LoadKind::Recovery,
        };
        let mut modal = RecoveryModal::loading(request.clone(), "repo-1");
        let stale = LoadRequest {
            generation: 6,
            ..request.clone()
        };
        let loaded = (
            vec![vantage_core::state::BackupInfo {
                r#ref: "refs/vantage/backup/1-discard".to_string(),
                created_at: "2026-12-21T10:30:00+00:00".to_string(),
                kind: "discard".to_string(),
                description: "Discarded 1 files".to_string(),
            }],
            vec![vantage_core::state::TrashEntry {
                id: "1".to_string(),
                original_path: "notes.txt".to_string(),
                created_at: "2026-12-21T10:30:00+00:00".to_string(),
                size_bytes: 12,
                destination_exists: false,
            }],
        );

        assert!(!apply_recovery_result(
            Some(&mut modal),
            &stale,
            Ok(loaded.clone())
        ));
        assert!(modal.loading, "a stale reply leaves the dialog loading");
        assert!(modal.backups.is_empty());

        assert!(apply_recovery_result(
            Some(&mut modal),
            &request,
            Ok(loaded)
        ));
        assert!(!modal.loading);
        assert_eq!(modal.backups.len(), 1);
        assert_eq!(modal.trash.len(), 1);
        assert!(modal.error.is_none());

        assert!(apply_recovery_result(
            Some(&mut modal),
            &request,
            Err("permission denied".to_string())
        ));
        assert_eq!(modal.error.as_deref(), Some("permission denied"));
        assert!(modal.backups.is_empty());
        assert!(modal.trash.is_empty());
        assert!(!apply_recovery_result(
            None,
            &request,
            Ok((Vec::new(), Vec::new()))
        ));
    }

    #[test]
    fn recovery_labels_format_time_and_sizes_compactly() {
        assert_eq!(
            recovery_time_label("2026-12-21T10:30:00+00:00"),
            "2026-12-21 10:30"
        );
        assert_eq!(recovery_time_label("not-a-date"), "not-a-date");
        assert_eq!(format_trash_size(0), "0 B");
        assert_eq!(format_trash_size(1023), "1023 B");
        assert_eq!(format_trash_size(1536), "1.5 KB");
        assert_eq!(format_trash_size(5 * 1024 * 1024), "5.0 MB");
    }

    #[gpui::test]
    fn recovery_browser_lists_backups_and_trash_with_confirm_actions(cx: &mut TestAppContext) {
        let (app, window) = open_test_window(cx, vec![list_repo("repo-1", "alpha", 0)]);
        let request = LoadRequest {
            generation: 1,
            repo_id: "repo-1".to_string(),
            kind: LoadKind::Recovery,
        };
        window.update(|_window, cx| {
            app.update(cx, |app, cx| {
                app.recovery_modal = Some(RecoveryModal {
                    repo_id: "repo-1".to_string(),
                    backups: vec![vantage_core::state::BackupInfo {
                        r#ref: "refs/vantage/backup/123-discard".to_string(),
                        created_at: "2026-12-21T10:30:00+00:00".to_string(),
                        kind: "discard".to_string(),
                        description: "Discarded 1 files".to_string(),
                    }],
                    trash: vec![vantage_core::state::TrashEntry {
                        id: "123".to_string(),
                        original_path: "notes/new.txt".to_string(),
                        created_at: "2026-12-21T10:30:00+00:00".to_string(),
                        size_bytes: 1536,
                        destination_exists: true,
                    }],
                    loading: false,
                    error: None,
                    request,
                });
                cx.notify();
            });
        });
        draw(window);

        assert!(
            window.debug_bounds("recovery-modal").is_some(),
            "the recovery browser renders"
        );
        for id in [
            "recovery-restore-0",
            "recovery-delete-0",
            "trash-restore-0",
            "trash-delete-0",
            "recovery-open-trash",
            "recovery-prune",
            "recovery-close",
        ] {
            assert!(window.debug_bounds(id).is_some(), "{id} is drawn");
        }

        let restore = window
            .debug_bounds("recovery-restore-0")
            .expect("backup restore button");
        window.simulate_click(restore.center(), Modifiers::none());
        draw(window);
        let confirm = window.update(|_window, cx| app.read(cx).confirm.clone());
        let confirm = confirm.expect("restoring a backup asks for confirmation");
        assert_eq!(confirm.label, "Restore");
        assert_eq!(
            confirm.action,
            ConfirmAction::RestoreBackup {
                repo_id: "repo-1".to_string(),
                backup_ref: "refs/vantage/backup/123-discard".to_string(),
            }
        );

        // Escape closes the confirmation first and leaves the browser open.
        window.simulate_keystrokes("escape");
        draw(window);
        let still_open = window.update(|_window, cx| {
            let app = app.read(cx);
            (app.confirm.is_none(), app.recovery_modal.is_some())
        });
        assert_eq!(still_open, (true, true));

        let trash_restore = window
            .debug_bounds("trash-restore-0")
            .expect("trash restore button");
        window.simulate_click(trash_restore.center(), Modifiers::none());
        draw(window);
        let confirm = window
            .update(|_window, cx| app.read(cx).confirm.clone())
            .expect("restoring over an existing path asks to confirm");
        assert_eq!(confirm.label, "Overwrite");
        assert_eq!(
            confirm.action,
            ConfirmAction::RestoreTrash {
                repo_id: "repo-1".to_string(),
                trash_id: "123".to_string(),
                original_path: "notes/new.txt".to_string(),
                overwrite: true,
            }
        );

        window.simulate_keystrokes("escape");
        draw(window);
        window.simulate_keystrokes("escape");
        draw(window);
        assert!(
            window.update(|_window, cx| app.read(cx).recovery_modal.is_none()),
            "Escape closes the recovery browser when no confirmation is open"
        );
    }
}
