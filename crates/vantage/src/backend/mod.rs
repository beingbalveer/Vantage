//! Adapter from Vantage's async core engine to Vantage's view model.
//!
//! `vantage-core` drives git through `tokio::process`, while Vantage renders
//! on GPUI's executor. The adapter owns a private [`Runtime`] and exposes
//! synchronous methods that `block_on` internally, so callers do all git work on
//! a background thread and hand the finished model back to the UI thread.
//!
//! Workspace state is read and written through `vantage_core::repos`, which
//! means this dashboard and the Vantage app share one `state.json`: a repo added
//! in either surface shows up in both.

pub mod details;
pub mod repo_map;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use tokio::runtime::Runtime;
use vantage_core::git::clone::{CloneProgress, CLONE_PROGRESS_EVENT};
use vantage_core::git::config::{self, GitConfig};
use vantage_core::git::identity::{self as git_identity, GitIdentity, IdentityScope};
use vantage_core::git::lfs::{self, LfsInfo};
use vantage_core::git::ops;
pub use vantage_core::git::ops::{
    CherryPickOutcome, CherryPickTarget, ConflictEntry, ConflictSide,
};
use vantage_core::git::patch::SelectedLine;
use vantage_core::git::refs::{
    checkout_target, commit_exists, create_branch_with_changes, create_tag, delete_branch,
    delete_tag, force_push_with_lease, has_upstream, list_branches, list_tags, merge_into_current,
    prepare_squash_merge, push_all_tags, push_requires_force, push_tag, rebase_onto, rename_branch,
    set_remote_url as set_origin_url, squash_merge, squash_merge_abort, squash_merge_continue,
    sync_fetch, sync_pull, sync_push, DirtyAction, PullStrategy, RebaseOutcome, SquashMergePlan,
    TagInfo,
};
pub use vantage_core::git::refs::{BranchDeleteOutcome, TagDeleteOutcome};
use vantage_core::git::stash::{stash_drop, stash_pop, stash_push};
use vantage_core::git::status::query_repo_status_snapshot;
use vantage_core::git::submodule;
use vantage_core::git::worktrees::{self as worktree_ops, WorktreeBranchSource};
use vantage_core::persist::{PersistedState, StateBackup, StatePersistence};
use vantage_core::state::{BackupInfo, TrashEntry};
use vantage_core::{repos, CancelToken, GitRunner, RepoEntry};

use crate::model::{FileChangeStatus, PreviewLine, Repository};
use crate::settings::UiSettings;

/// Key in `PersistedState.extra` holding Vantage's own grouping settings.
const EXTRA_KEY: &str = "vantage";
/// Key this app's grouping settings were written under before the rename.
///
/// State saved by the old build still carries groups and assignments there, so
/// the backend reads it as a fallback and migrates it on startup.
const LEGACY_EXTRA_KEY: &str = "branchdeck";
/// Workspace of a repository the user has not assigned to a group.
const UNGROUPED: &str = "Ungrouped";

/// Seconds since the Unix epoch, clamped to the range `i64` can hold.
pub(crate) fn now_seconds() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs().min(i64::MAX as u64) as i64,
        Err(_) => 0,
    }
}

/// A timestamp as the current Date format preference wants it: the relative
/// scale by default, or a local date and time.
pub(crate) fn display_time_label(now: i64, then: i64) -> String {
    match crate::settings::DateFormat::active() {
        crate::settings::DateFormat::Relative => relative_time_label(now, then),
        crate::settings::DateFormat::Absolute => absolute_time_label(then),
    }
}

/// `2026-11-16 10:00` in the machine's local time zone.
pub(crate) fn absolute_time_label(then: i64) -> String {
    chrono::DateTime::from_timestamp(then, 0)
        .map(|moment| {
            moment
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| relative_time_label(then, then))
}

/// `just now` / `14m ago` / `3h ago` / `2d ago` / `1w ago` / `3mo ago` /
/// `1y ago`. Shared by the repository rows and the commit lists so both use
/// the same scale.
pub(crate) fn relative_time_label(now: i64, then: i64) -> String {
    let minutes = now.saturating_sub(then).max(0) / 60;
    if minutes < 1 {
        "just now".to_string()
    } else if minutes < 60 {
        format!("{minutes}m ago")
    } else if minutes < 60 * 24 {
        format!("{}h ago", minutes / 60)
    } else if minutes < 60 * 24 * 7 {
        format!("{}d ago", minutes / (60 * 24))
    } else if minutes < 60 * 24 * 30 {
        format!("{}w ago", minutes / (60 * 24 * 7))
    } else if minutes < 60 * 24 * 365 {
        format!("{}mo ago", minutes / (60 * 24 * 30))
    } else {
        format!("{}y ago", minutes / (60 * 24 * 365))
    }
}

pub struct Backend {
    /// Private engine runtime: every `block_on` in this module runs on it.
    runtime: Runtime,
    runner: GitRunner,
    /// System proxy detected at startup (Git config, then environment).
    detected_proxy: Option<String>,
    /// Test-only persistence override. Production goes through the
    /// process-wide handle in [`vantage_core::repos`].
    persistence: Option<StatePersistence>,
    /// The startup load warning, kept until the UI can show it. Later loads
    /// only fill it when it is still empty, so a startup notice is not lost.
    state_warning: Mutex<Option<String>>,
    /// Shell key the current hook environment overlay was loaded for.
    /// `None` means no overlay is loaded; `Some(key)` caches a loaded or
    /// failed attempt so every settings save does not re-run the shell.
    hook_env_key: Mutex<Option<String>>,
}

/// What a batch add produced: the rows that joined the workspace and the paths
/// git refused, each with its own message.
pub struct AddReposResult {
    pub repositories: Vec<Repository>,
    pub failures: Vec<(String, String)>,
}

impl Backend {
    pub fn new() -> Result<Self> {
        Self::with_persistence(None)
    }

    fn with_persistence(persistence: Option<StatePersistence>) -> Result<Self> {
        let runtime = Runtime::new().context("start the git worker runtime")?;
        let runner = GitRunner::new();
        let mut backend = Self {
            runtime,
            runner,
            detected_proxy: None,
            persistence,
            state_warning: Mutex::new(None),
            hook_env_key: Mutex::new(None),
        };

        let (_, warning) = backend.load_state();
        if let Some(warning) = warning {
            if let Ok(mut slot) = backend.state_warning.lock() {
                *slot = Some(warning);
            }
        }
        let settings = backend.ui_settings();
        backend.sync_hook_env(&settings);
        backend.migrate_legacy_groups();
        let settings = UiSettings::from_state(&backend.state());
        if settings.git_proxy.trim().is_empty() {
            backend.detected_proxy = backend
                .runtime
                .block_on(config::detect_system_proxy(&backend.runner, None));
        }
        backend.apply_git_settings(&settings);
        Ok(backend)
    }

    #[cfg(test)]
    pub(crate) fn with_state_path(path: PathBuf) -> Result<Self> {
        Self::with_persistence(Some(StatePersistence::with_path(path)))
    }

    /// Take the warning produced by a state load. The UI uses this once at
    /// startup; `None` means the state file was read cleanly.
    pub fn take_state_warning(&self) -> Option<String> {
        self.state_warning
            .lock()
            .ok()
            .and_then(|mut warning| warning.take())
    }

    /// Full snapshot: every persisted repo mapped to the UI model. Repositories
    /// whose git state cannot be read are returned in `errors` instead (with
    /// git's own message), so one broken work tree cannot blank the dashboard.
    pub fn snapshot(&self) -> (Vec<Repository>, Vec<String>) {
        self.snapshot_matching(|_| true)
    }

    /// Snapshot only the repositories whose work tree is one of `roots`.
    ///
    /// Focused views use this to re-read just the repositories they show
    /// instead of paying for a full workspace scan.
    pub fn snapshot_subset(&self, roots: &[PathBuf]) -> (Vec<Repository>, Vec<String>) {
        self.snapshot_matching(|path| roots.iter().any(|root| root.as_path() == path))
    }

    /// Map the persisted repos whose absolute path satisfies `include`, in
    /// sidebar order: pinned repositories first, then the persisted `order`.
    ///
    /// Every repository is independent, so a small worker pool maps several at
    /// once; each worker runs one git process at a time, staying well inside
    /// `GitRunner`'s semaphore. Results are reassembled in the persisted order
    /// and a failure still only drops its own row.
    fn snapshot_matching(&self, include: impl Fn(&Path) -> bool) -> (Vec<Repository>, Vec<String>) {
        const MAX_MAP_WORKERS: usize = 4;

        let state = self.state();
        let (_, assignments) = groups_from(&state);
        let mut entries: Vec<&RepoEntry> = state
            .repos
            .iter()
            .filter(|entry| include(Path::new(&entry.path)))
            .collect();
        entries.sort_by_key(|repo| (if repo.pinned { 0 } else { 1 }, repo.order));

        map_ordered_bounded(&entries, MAX_MAP_WORKERS, |entry| {
            self.map_entry(entry, group_of(&assignments, &entry.id))
        })
    }

    /// Add a folder as a repo; returns the mapped row.
    ///
    /// The entry is mapped before the workspace is saved: if its git state
    /// cannot be read the add fails without persisting, so a retry is not
    /// rejected as a duplicate of a repo the UI never showed.
    pub fn add_repo(&self, path: &str) -> Result<Repository> {
        let mut state = self.state();
        let entry = self
            .runtime
            .block_on(repos::add(&self.runner, &mut state, Path::new(path)))?;

        let (_, assignments) = groups_from(&state);
        let repository = self
            .map_entry(&entry, group_of(&assignments, &entry.id))
            .map_err(anyhow::Error::msg)?;
        // Persist only the new entry instead of the snapshot read above: a
        // queued settings write may have changed other fields in the meantime.
        let path = entry.path.clone();
        self.update_now(move |state| {
            if state.repos.iter().any(|repo| repo.path == path) {
                return Err(vantage_core::AppError::new(
                    "DuplicateRepo",
                    format!("'{}' is already in the workspace.", path),
                ));
            }
            state.repos.push(entry);
            Ok(())
        })?;
        Ok(repository)
    }

    /// Add several paths in one pass, keeping the paths that work.
    ///
    /// A bad path is reported with its own message instead of rejecting the
    /// batch, and every successful entry is saved together. An entry whose git
    /// state cannot be read is removed again before saving, matching
    /// [`Backend::add_repo`]: nothing is persisted that the dashboard could not
    /// show.
    pub fn add_repos(&self, paths: &[String]) -> Result<AddReposResult> {
        let mut state = self.state();
        let requested: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let (entries, failures) =
            self.runtime
                .block_on(repos::add_all(&self.runner, &mut state, &requested));

        let mut failed: Vec<(String, String)> = failures
            .into_iter()
            .map(|(path, error)| (path.to_string_lossy().to_string(), error.message))
            .collect();

        let (_, assignments) = groups_from(&state);
        let mut repositories = Vec::with_capacity(entries.len());
        for entry in entries {
            match self.map_entry(&entry, group_of(&assignments, &entry.id)) {
                Ok(repository) => repositories.push(repository),
                Err(error) => {
                    repos::remove(&mut state, &entry.id);
                    failed.push((entry.path, error));
                }
            }
        }

        if !repositories.is_empty() {
            self.update_now(move |current| {
                *current = state;
                Ok(())
            })?;
        }
        Ok(AddReposResult {
            repositories,
            failures: failed,
        })
    }

    /// Repositories directly under `folder` that are not already in the
    /// workspace. The raw scan count lets the dialog tell an empty folder from
    /// one whose repositories were all added before.
    pub fn scan_repositories(&self, folder: &Path) -> repos::FolderScan {
        repos::scan_new_repositories(folder, &self.state())
    }

    /// Id of the workspace entry for `path`, matched on the canonical path so
    /// a symlink or a subdirectory resolves to the repository it belongs to.
    pub fn known_repo_id(&self, path: &Path) -> Option<String> {
        let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let known: Vec<(PathBuf, String)> = self
            .state()
            .repos
            .iter()
            .map(|repo| {
                let stored = Path::new(&repo.path);
                let real = std::fs::canonicalize(stored).unwrap_or_else(|_| stored.to_path_buf());
                (real, repo.id.clone())
            })
            .collect();
        // The path itself wins, then the closest folder containing it, so a
        // path inside a repository opens that repository.
        canon.ancestors().find_map(|candidate| {
            known
                .iter()
                .find(|(real, _)| real == candidate)
                .map(|(_, id)| id.clone())
        })
    }

    /// Set or clear a repository's display alias. The folder on disk is never
    /// renamed.
    pub fn set_repo_alias(&self, repo_id: &str, alias: Option<String>) -> Result<()> {
        let repo_id = repo_id.to_string();
        self.update_now(move |state| repos::set_alias(state, &repo_id, alias.as_deref()))
    }

    /// Persist the manual card order for the overview grid.
    pub fn reorder_repos(&self, ordered_ids: &[String]) -> Result<()> {
        let ordered_ids = ordered_ids.to_vec();
        self.update_now(move |state| {
            repos::reorder(state, &ordered_ids);
            Ok(())
        })
    }

    /// Record that `repo_id` was opened, feeding the Recent sort. Debounced:
    /// opening a repository is a frequent, low-priority preference change.
    pub fn touch_repo_opened(&self, repo_id: &str) -> Result<()> {
        let repo_id = repo_id.to_string();
        self.update_debounced(move |state| {
            repos::touch_opened(state, &repo_id);
            Ok(())
        })
    }

    /// `git fetch --prune` for one repo. The caller re-scans the workspace once
    /// this returns.
    pub fn fetch(&self, repo_id: &str) -> Result<()> {
        let path = self.known_path(repo_id)?;
        self.runtime.block_on(sync_fetch(&self.runner, &path))?;
        self.maybe_update_submodules(&path)?;
        Ok(())
    }

    /// `git pull` for one repo, reconciling diverged history with `strategy`.
    /// The caller re-scans the workspace once this returns.
    pub fn pull(&self, repo_id: &str, strategy: PullStrategy) -> Result<()> {
        let path = self.known_path(repo_id)?;
        self.runtime
            .block_on(sync_pull(&self.runner, &path, None, strategy))?;
        self.maybe_update_submodules(&path)?;
        Ok(())
    }

    /// `git push` for one repo.
    ///
    /// A branch that tracks nothing is published with `--set-upstream`, so the
    /// first push of a local branch needs no separate step. Which case applies
    /// is decided here rather than in the UI, so a stale row cannot push with
    /// the wrong intent.
    pub fn push(&self, repo_id: &str) -> Result<()> {
        let path = self.known_path(repo_id)?;
        let publish = !self.runtime.block_on(has_upstream(&self.runner, &path))?;
        self.runtime
            .block_on(sync_push(&self.runner, &path, publish, None))?;
        Ok(())
    }

    /// Fetch several repositories with a small bounded worker pool. Returns
    /// `(repo_id, error)` for the failures so the UI can report them without
    /// blocking a successful background run.
    pub fn fetch_all(&self, repo_ids: &[String]) -> Vec<(String, String)> {
        const MAX_PARALLEL: usize = 4;
        let mut failures = Vec::new();
        for chunk in repo_ids.chunks(MAX_PARALLEL) {
            std::thread::scope(|scope| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|repo_id| {
                        scope.spawn(|| {
                            let result = self.fetch(repo_id);
                            (repo_id.clone(), result)
                        })
                    })
                    .collect();
                for handle in handles {
                    match handle.join() {
                        Ok((_repo_id, Ok(()))) => {}
                        Ok((repo_id, Err(error))) => {
                            failures.push((repo_id, error.to_string()));
                        }
                        Err(_) => failures
                            .push(("unknown".to_string(), "fetch worker panicked".to_string())),
                    }
                }
            });
        }
        failures
    }

    /// v2 preferences, importing only the legacy theme when no v2 object has
    /// been written yet.
    pub fn ui_settings(&self) -> UiSettings {
        UiSettings::from_state(&self.state())
    }

    /// Queue v2 preferences without disturbing groups, assignments or any
    /// other key in the shared `vantage` object.
    ///
    /// This is the hot path for selection and layout clicks, so it is coalesced
    /// by the background writer instead of rewriting the whole state file on
    /// every event. Call [`Backend::flush_state`] before quitting.
    pub fn set_ui_settings(&self, settings: &UiSettings) -> Result<()> {
        self.sync_hook_env(settings);
        let settings = settings.clone();
        self.apply_git_settings(&settings);
        self.update_debounced(move |state| {
            sets_ui_settings_in(state, &settings)
                .map_err(|error| vantage_core::AppError::other(error.to_string()))
        })
        .context("save Vantage settings")
    }

    /// Push proxy/credential settings into the shared Git runner.
    fn apply_git_settings(&self, settings: &UiSettings) {
        self.runner
            .configure_git(build_git_config(settings, self.detected_proxy.clone()));
    }

    /// Run `git submodule update --init --recursive` after sync when enabled.
    fn maybe_update_submodules(&self, repo_path: &Path) -> Result<()> {
        if !self.ui_settings().update_submodules_on_sync {
            return Ok(());
        }
        if !submodule::has_submodules(repo_path) {
            return Ok(());
        }
        self.runtime
            .block_on(submodule::update_submodules(&self.runner, repo_path))?;
        Ok(())
    }

    /// LFS availability, usage and initialization for one repository.
    pub fn lfs_status(&self, repo_id: &str) -> Result<LfsInfo> {
        let path = self.known_path(repo_id)?;
        Ok(self.runtime.block_on(lfs::lfs_status(&self.runner, &path)))
    }

    /// `git lfs install --local` followed by `git lfs pull`.
    pub fn initialize_lfs(&self, repo_id: &str) -> Result<()> {
        let path = self.known_path(repo_id)?;
        self.runtime
            .block_on(lfs::initialize(&self.runner, &path))?;
        Ok(())
    }

    /// `git submodule update --init --recursive` on demand.
    pub fn update_submodules(&self, repo_id: &str) -> Result<()> {
        let path = self.known_path(repo_id)?;
        self.runtime
            .block_on(submodule::update_submodules(&self.runner, &path))?;
        Ok(())
    }

    /// Load or clear the login-shell environment overlay according to the
    /// current preferences. Loading happens at most once per shell choice;
    /// failure falls back to Git's inherited environment.
    fn sync_hook_env(&self, settings: &UiSettings) {
        if !settings.load_shell_env {
            let mut key = self
                .hook_env_key
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if key.take().is_some() {
                self.runner.set_hook_env(Vec::new());
            }
            return;
        }
        let shell = vantage_core::shell_env::resolve_shell(Some(&settings.shell_path));
        {
            let key = self
                .hook_env_key
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if key.as_deref() == Some(shell.as_str()) {
                return;
            }
        }
        match vantage_core::shell_env::load_login_shell_env(
            &shell,
            std::time::Duration::from_secs(3),
        ) {
            Ok(vars) => self.runner.set_hook_env(vars),
            Err(error) => {
                eprintln!("vantage: could not load the shell environment from '{shell}': {error}");
                self.runner.set_hook_env(Vec::new());
            }
        }
        let mut key = self
            .hook_env_key
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *key = Some(shell);
    }

    /// The login-shell overlay currently applied to Git children.
    pub fn hook_env(&self) -> Vec<(String, String)> {
        self.runner.hook_env()
    }

    /// Wait for queued preference writes to reach disk.
    pub fn flush_state(&self) -> Result<()> {
        match &self.persistence {
            Some(persistence) => persistence.flush().context("flush the workspace state"),
            None => repos::flush_state().context("flush the workspace state"),
        }
    }

    /// The oldest asynchronous persistence problem, if any. The UI polls this
    /// so a failed debounced write still becomes a visible toast.
    pub fn take_state_notice(&self) -> Option<String> {
        match &self.persistence {
            Some(persistence) => persistence.take_notice(),
            None => repos::take_state_notice(),
        }
    }

    /// Absolute path of the workspace state file, from the cached handle.
    pub fn state_path(&self) -> std::path::PathBuf {
        match &self.persistence {
            Some(persistence) => persistence.path().to_path_buf(),
            None => repos::state_path().unwrap_or_default(),
        }
    }

    /// Directory that holds the state file and its backups.
    pub fn state_data_dir(&self) -> PathBuf {
        self.state_path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default()
    }

    /// Recoverable state files beside the live `state.json`, newest first.
    pub fn state_backups(&self) -> Vec<StateBackup> {
        match &self.persistence {
            Some(persistence) => persistence.backups().unwrap_or_default(),
            None => repos::state_backups(),
        }
    }

    /// Check out `branch`, applying `dirty_action` to any uncommitted changes.
    /// Reports whether a stash was left behind or changes were carried along.
    pub fn checkout_with(
        &self,
        repo_id: &str,
        branch: &str,
        dirty_action: DirtyAction,
        include_untracked: bool,
    ) -> Result<vantage_core::state::CheckoutResult> {
        let path = self.known_path(repo_id)?;
        Ok(self.runtime.block_on(checkout_target(
            &self.runner,
            &path,
            branch,
            dirty_action,
            None,
            include_untracked,
        ))?)
    }

    /// Check out a commit directly, leaving HEAD detached at it.
    pub fn checkout_commit(&self, repo_id: &str, sha: &str) -> Result<()> {
        let path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::checkout_commit(&self.runner, &path, sha))?;
        Ok(())
    }

    /// Whether `sha` still resolves to a commit in one repository. Commit
    /// prompts re-check it before writing, since history can move while a
    /// dialog is open.
    pub fn commit_exists(&self, repo_id: &str, sha: &str) -> Result<bool> {
        let path = self.known_path(repo_id)?;
        self.runtime
            .block_on(commit_exists(&self.runner, &path, sha))
            .map_err(Into::into)
    }

    /// Check out `branch`, optionally stashing a dirty working tree first.
    ///
    /// `dirty_action` follows the engine: `Some("stash")` parks changes (with
    /// `include_untracked` respected) and then switches; `Some("bring")`
    /// re-applies them on the new branch. `None` is a plain checkout, so a
    /// dirty-tree refusal comes back as a typed `Dirty` error.
    pub fn checkout_with_dirty_action(
        &self,
        repo_id: &str,
        branch: &str,
        dirty_action: Option<&str>,
        stash_message: Option<&str>,
        include_untracked: bool,
    ) -> Result<()> {
        let path = self.known_path(repo_id)?;
        let action = dirty_action
            .map(DirtyAction::parse)
            .unwrap_or(DirtyAction::Bring);
        self.runtime
            .block_on(checkout_target(
                &self.runner,
                &path,
                branch,
                action,
                stash_message,
                include_untracked,
            ))
            .map(|_| ())?;
        Ok(())
    }

    /// Local branches with UI metadata for the card's branch picker.
    pub fn branch_list(
        &self,
        repo_id: &str,
        current_branch: &str,
    ) -> Result<Vec<crate::model::BranchInfo>> {
        let path = self.known_path(repo_id)?;
        details::branch_list(&self.runtime, &self.runner, &path, current_branch)
            .map_err(anyhow::Error::msg)
    }

    /// Local branches, freshly read from git for one repository.
    ///
    /// Branch prompts use this to confirm the branch they were opened on is
    /// still there before writing, and to surface git's own error when it is
    /// not.
    pub fn local_branches(&self, repo_id: &str) -> Result<Vec<vantage_core::state::BranchInfo>> {
        let path = self.known_path(repo_id)?;
        self.runtime
            .block_on(list_branches(&self.runner, &path))
            .map_err(Into::into)
    }

    /// Create `name` at `start_point`, check it out, and apply `dirty_action`
    /// to any uncommitted changes in the working tree.
    pub fn create_branch_with(
        &self,
        repo_id: &str,
        name: &str,
        start_point: &str,
        dirty_action: DirtyAction,
        include_untracked: bool,
    ) -> Result<vantage_core::state::CheckoutResult> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self.runtime.block_on(create_branch_with_changes(
            &self.runner,
            &repo_path,
            name,
            Some(start_point),
            true,
            dirty_action,
            None,
            include_untracked,
        ))?)
    }

    /// Rename the current branch.
    pub fn rename_branch(&self, repo_id: &str, from: &str, to: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(rename_branch(&self.runner, &repo_path, Some(from), to))?;
        Ok(())
    }

    /// Delete a branch. Unmerged work needs `force`, which the UI only asks for
    /// after git refused the ordinary `-d`; the outcome says whether that
    /// refusal happened so the caller can ask for the second confirmation.
    pub fn delete_branch(
        &self,
        repo_id: &str,
        name: &str,
        force: bool,
    ) -> Result<BranchDeleteOutcome> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(delete_branch(&self.runner, &repo_path, name, force))?)
    }

    /// Every local tag, freshly read from git for one repository.
    ///
    /// Tag prompts use this to confirm the tag they were opened on still
    /// exists before writing, and to reject a duplicate name.
    pub fn tags(&self, repo_id: &str) -> Result<Vec<TagInfo>> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(list_tags(&self.runner, &repo_path))
            .map_err(Into::into)
    }

    /// Create a tag at `target` (HEAD when empty), annotated only when a
    /// message is given. Invalid or duplicate names surface git's own error.
    pub fn create_tag(
        &self,
        repo_id: &str,
        name: &str,
        target: Option<&str>,
        annotated: bool,
        message: Option<&str>,
    ) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime.block_on(create_tag(
            &self.runner,
            &repo_path,
            name,
            target,
            annotated,
            message,
        ))?;
        Ok(())
    }

    // ---- worktrees -------------------------------------------------------

    /// Create a worktree at `path` and return its canonical path.
    pub fn create_worktree(
        &self,
        repo_id: &str,
        path: &str,
        source: &WorktreeBranchSource,
    ) -> Result<String> {
        let repo_path = self.known_path(repo_id)?;
        let created = self.runtime.block_on(worktree_ops::add_worktree(
            &self.runner,
            &repo_path,
            Path::new(path),
            source,
        ))?;
        Ok(created.to_string_lossy().to_string())
    }

    /// Remove a worktree. A dirty checkout is refused (`Dirty`) unless
    /// `force` is set; the UI asks for that second confirmation.
    pub fn remove_worktree(&self, repo_id: &str, path: &str, force: bool) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime.block_on(worktree_ops::remove_worktree(
            &self.runner,
            &repo_path,
            Path::new(path),
            force,
        ))?;
        Ok(())
    }

    /// Push one tag to `origin` by its fully-qualified refspec.
    pub fn push_tag(&self, repo_id: &str, name: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(push_tag(&self.runner, &repo_path, name))?;
        Ok(())
    }

    /// Push every local tag to `origin`.
    pub fn push_all_tags(&self, repo_id: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(push_all_tags(&self.runner, &repo_path))?;
        Ok(())
    }

    /// Delete a local tag. When it is still on `origin`, the first attempt
    /// returns [`TagDeleteOutcome::ExistsOnRemote`] and nothing is deleted.
    pub fn delete_tag(&self, repo_id: &str, name: &str, force: bool) -> Result<TagDeleteOutcome> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(delete_tag(&self.runner, &repo_path, name, force))?)
    }

    /// Drop metadata for worktrees whose folders are gone; returns what git
    /// reported removing.
    pub fn prune_worktrees(&self, repo_id: &str) -> Result<Vec<String>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(worktree_ops::prune_worktrees(&self.runner, &repo_path))?)
    }

    /// Create a fresh repository under `parent` and register it.
    pub fn create_repo(&self, parent: &str, name: &str, with_gitignore: bool) -> Result<()> {
        let name = name.trim();
        if !vantage_core::git::clone::is_safe_folder_name(name) {
            return Err(anyhow!("Use a plain folder name, like my-project."));
        }
        let folder = Path::new(parent).join(name);
        if folder.exists() {
            return Err(anyhow!("{} already exists.", folder.display()));
        }
        std::fs::create_dir_all(&folder).with_context(|| format!("create {}", folder.display()))?;

        let branch = self.ui_settings().default_branch.trim().to_string();
        let branch = if branch.is_empty() {
            "main".to_string()
        } else {
            branch
        };
        self.runtime
            .block_on(self.runner.run_write(&folder, &["init", "-b", &branch], 30))
            .and_then(|out| {
                if out.success() {
                    Ok(())
                } else {
                    Err(vantage_core::AppError::other(out.stderr))
                }
            })?;

        if with_gitignore {
            let body = "# macOS\n.DS_Store\n\n# Editor\n.vscode/\n.idea/\n";
            std::fs::write(folder.join(".gitignore"), body).ok();
        }

        self.add_repo(&folder.to_string_lossy())?;
        Ok(())
    }

    /// Drop a repository from the workspace list; the folder stays on disk.
    pub fn forget(&self, repo_id: &str) -> Result<()> {
        let repo_id = repo_id.to_string();
        self.update_now(move |state| {
            repos::remove(state, &repo_id);
            Ok(())
        })
    }

    /// Clone `url` into `parent` (under `name` when given) and register it.
    ///
    /// Progress lines from `git clone --progress` are forwarded to
    /// `on_progress` as they arrive. `cancel` stops the child process; a
    /// cancelled or failed clone is not registered in the workspace.
    pub fn clone_repo(
        &self,
        url: &str,
        parent: &str,
        name: Option<&str>,
        cancel: &CancelToken,
        on_progress: impl Fn(String) + Send + Sync + 'static,
    ) -> Result<Repository> {
        let sink = vantage_core::Sink::new(move |event, payload| {
            if event != CLONE_PROGRESS_EVENT {
                return;
            }
            if let Ok(progress) = serde_json::from_value::<CloneProgress>(payload) {
                on_progress(progress.line);
            }
        });
        let path = self
            .runtime
            .block_on(vantage_core::git::clone::clone_repo_with_cancel(
                &self.runner,
                &sink,
                "vantage-clone",
                url,
                parent,
                name,
                None,
                Some(cancel),
            ))?;
        let repository = self.add_repo(&path)?;
        Ok(repository)
    }

    /// Add one repository-relative path to `.gitignore`.
    ///
    /// Only untracked files take effect; the caller warns for tracked ones.
    pub fn ignore_path(&self, repo_id: &str, path: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        let ignore_file = repo_path.join(".gitignore");
        let mut body = std::fs::read_to_string(&ignore_file).unwrap_or_default();
        // Anchor at the repository root so the rule cannot match deeper paths.
        let rule = format!("/{path}");
        if body.lines().any(|line| line.trim() == rule) {
            return Ok(());
        }
        if !body.is_empty() && !body.ends_with('\n') {
            body.push('\n');
        }
        body.push_str(&rule);
        body.push('\n');
        std::fs::write(&ignore_file, body)
            .with_context(|| format!("write {}", ignore_file.display()))?;
        Ok(())
    }

    /// Move the branch tip to `sha`, keeping the working tree untouched.
    pub fn reset_to(&self, repo_id: &str, sha: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::reset_to(&self.runner, &repo_path, sha, false))?;
        Ok(())
    }

    /// Every stash the repository keeps, newest first.
    pub fn stashes(&self, repo_id: &str) -> Result<Vec<vantage_core::state::StashEntry>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(details::stash_entries(
            &self.runtime,
            &self.runner,
            &repo_path,
        )?)
    }

    pub fn stash_drop(&self, repo_id: &str, index: u32) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(stash_drop(&self.runner, &repo_path, index))?;
        Ok(())
    }

    /// Files changed between two branches, each with its patch lines.
    pub fn compare(
        &self,
        repo_id: &str,
        base: &str,
        head: &str,
    ) -> Result<Vec<crate::model::CommitFile>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(details::compare_branches(
            &self.runtime,
            &self.runner,
            &repo_path,
            base,
            head,
        )?)
    }

    /// Combined diff for an inclusive oldest..newest commit range.
    pub fn commit_range(
        &self,
        repo_id: &str,
        oldest: &str,
        newest: &str,
    ) -> Result<Vec<crate::model::CommitFile>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(details::commit_range_files(
            &self.runtime,
            &self.runner,
            &repo_path,
            oldest,
            newest,
        )?)
    }

    /// Cherry-pick commits onto the current branch, another branch, or a new
    /// branch. A conflict is returned as an outcome with `conflicted = true`
    /// and the operation left in progress for Continue/Abort.
    pub fn cherry_pick(
        &self,
        repo_id: &str,
        shas: &[String],
        target: CherryPickTarget,
    ) -> Result<CherryPickOutcome> {
        let repo_path = self.known_path(repo_id)?;
        let shas = shas.to_vec();
        Ok(self
            .runtime
            .block_on(ops::cherry_pick(&self.runner, &repo_path, &shas, target))?)
    }

    /// Merge `target` into the checked-out branch. Returns whether git stopped
    /// on conflicts, in which case the tree is left for the user to resolve.
    pub fn merge(&self, repo_id: &str, target: &str) -> Result<bool> {
        let repo_path = self.known_path(repo_id)?;
        let outcome =
            self.runtime
                .block_on(merge_into_current(&self.runner, &repo_path, target))?;
        Ok(outcome.conflicted)
    }

    /// Replay the current branch's commits on top of `target`.
    ///
    /// Returns whether the rebase paused on conflicts and whether the rewritten
    /// branch now needs a force push. A paused rebase is finished with
    /// [`Backend::continue_operation`] or abandoned with
    /// [`Backend::abort_operation`].
    pub fn rebase(&self, repo_id: &str, target: &str) -> Result<RebaseOutcome> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(rebase_onto(&self.runner, &repo_path, target))?)
    }

    /// What a squash merge of `branch` into the current branch would fold:
    /// the commit count and the prepared commit message.
    pub fn squash_merge_plan(&self, repo_id: &str, branch: &str) -> Result<SquashMergePlan> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(prepare_squash_merge(&self.runner, &repo_path, branch))?)
    }

    /// Squash `branch` into the current branch and commit the result with
    /// `message`. Returns whether git stopped on conflicts.
    pub fn squash_merge(&self, repo_id: &str, branch: &str, message: &str) -> Result<bool> {
        let repo_path = self.known_path(repo_id)?;
        let outcome =
            self.runtime
                .block_on(squash_merge(&self.runner, &repo_path, branch, message))?;
        Ok(outcome.conflicted)
    }

    /// Commit a resolved squash merge with its prepared message.
    pub fn squash_merge_continue(&self, repo_id: &str, message: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(squash_merge_continue(&self.runner, &repo_path, message))?;
        Ok(())
    }

    /// Abandon a conflicted squash merge, restoring the branch to HEAD.
    pub fn squash_merge_abort(&self, repo_id: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(squash_merge_abort(&self.runner, &repo_path))?;
        Ok(())
    }

    /// Force push the current branch with `--force-with-lease`.
    pub fn force_push(&self, repo_id: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(force_push_with_lease(&self.runner, &repo_path))?;
        Ok(())
    }

    /// Whether the current branch's upstream has commits it lacks, which is
    /// when a normal push is rejected after a history rewrite.
    pub fn push_needs_force(&self, repo_id: &str) -> Result<bool> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(push_requires_force(&self.runner, &repo_path))?)
    }

    /// Fetch, then merge `origin/<default>` into the current branch.
    pub fn update_from_default(&self, repo_id: &str) -> Result<bool> {
        let repo_path = self.known_path(repo_id)?;
        let default = self
            .runtime
            .block_on(repos::default_branch(&self.runner, &repo_path));
        self.runtime
            .block_on(sync_fetch(&self.runner, &repo_path))?;
        let outcome = self.runtime.block_on(merge_into_current(
            &self.runner,
            &repo_path,
            &format!("origin/{default}"),
        ))?;
        Ok(outcome.conflicted)
    }

    /// Every unmerged path in the repository, with the index stages git
    /// recorded for it (base/ours/theirs). Drives the conflict dialog.
    pub fn conflicts(&self, repo_id: &str) -> Result<Vec<ConflictEntry>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(ops::conflict_entries(&self.runner, &repo_path))?)
    }

    /// Resolve one conflicted path by taking `side`'s version and staging it.
    /// A deletion conflict removes the file instead.
    pub fn resolve_conflict(&self, repo_id: &str, path: &str, side: ConflictSide) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::resolve_conflict(&self.runner, &repo_path, path, side))?;
        Ok(())
    }

    /// Finish the in-progress merge/rebase/cherry-pick/revert/am.
    pub fn continue_operation(&self, repo_id: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::continue_operation(&self.runner, &repo_path))?;
        Ok(())
    }

    /// Abandon the in-progress merge/rebase/cherry-pick/revert/am.
    pub fn abort_operation(&self, repo_id: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::abort_operation(&self.runner, &repo_path))?;
        Ok(())
    }

    /// The browser page for the repository's `origin`, when it is a hosted one.
    pub fn origin_page(&self, repo_id: &str) -> Result<Option<String>> {
        let repo_path = self.known_path(repo_id)?;
        let url = self
            .runtime
            .block_on(vantage_core::git::refs::get_remote_url(
                &self.runner,
                &repo_path,
            ))?;
        let Some(url) = url else {
            return Ok(None);
        };
        let page = match vantage_core::git::github::parse_remote(&url) {
            Some(target) => format!("https://{}/{}/{}", target.host, target.owner, target.repo),
            // Anything that is not a hosted remote is shown as it is.
            None => url,
        };
        Ok(Some(page))
    }

    /// Global and (when a repository is given) repository-local Git identity.
    pub fn read_identity(&self, repo_id: Option<&str>) -> Result<GitIdentity> {
        let path = repo_id.map(|id| self.known_path(id)).transpose()?;
        self.runtime
            .block_on(git_identity::read_identity(&self.runner, path.as_deref()))
            .map_err(Into::into)
    }

    /// Write `user.name` / `user.email` at the chosen scope. `None` clears the
    /// key, which for the repository scope restores the global value.
    pub fn write_identity(
        &self,
        repo_id: Option<&str>,
        scope: IdentityScope,
        name: Option<&str>,
        email: Option<&str>,
    ) -> Result<()> {
        let path = repo_id.map(|id| self.known_path(id)).transpose()?;
        self.runtime
            .block_on(git_identity::write_identity(
                &self.runner,
                path.as_deref(),
                scope,
                name,
                email,
            ))
            .map_err(Into::into)
    }

    /// The `origin` URL for a repository, if it has one.
    pub fn remote_url(&self, repo_id: &str) -> Result<Option<String>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(vantage_core::git::refs::get_remote_url(
                &self.runner,
                &repo_path,
            ))?)
    }

    /// Add or replace the `origin` URL for a repository.
    pub fn set_remote_url(&self, repo_id: &str, url: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(set_origin_url(&self.runner, &repo_path, url))?;
        Ok(())
    }

    /// Create a commit that undoes `sha`, leaving history intact.
    pub fn revert(&self, repo_id: &str, sha: &str) -> Result<String> {
        let repo_path = self.known_path(repo_id)?;
        let reverted = self
            .runtime
            .block_on(ops::revert(&self.runner, &repo_path, sha))?;
        Ok(reverted.short)
    }

    /// Inspector data for one repository: branches, history, stashes, identity
    /// and remote capability. Loaded when a row is selected, never by the
    /// overview scan.
    pub fn details(
        &self,
        repo_id: &str,
        current_branch: &str,
        has_head: bool,
    ) -> Result<details::RepoDetails> {
        let repo_path = self.known_path(repo_id)?;
        details::repo_details(
            &self.runtime,
            &self.runner,
            &repo_path,
            current_branch,
            has_head,
        )
        .map_err(anyhow::Error::msg)
    }

    /// Files and patch lines for one commit.
    pub fn commit_files(&self, repo_id: &str, sha: &str) -> Result<Vec<crate::model::CommitFile>> {
        let repo_path = self.known_path(repo_id)?;
        Ok(details::commit_files(
            &self.runtime,
            &self.runner,
            &repo_path,
            sha,
        )?)
    }

    /// Patch lines for one working-tree file, read only when the UI expands it.
    ///
    /// Scans stop at counts and never read a repository's full diff; this
    /// reads the selected path (and its rename source) under a byte cap.
    pub fn file_preview(
        &self,
        repo_id: &str,
        path: &str,
        staged: bool,
        status: FileChangeStatus,
        orig_path: Option<&str>,
        options: crate::model::DiffOptions,
    ) -> Result<(Vec<PreviewLine>, bool)> {
        let repo_path = self.known_path(repo_id)?;
        details::file_preview(
            &self.runtime,
            &self.runner,
            &repo_path,
            path,
            staged,
            status,
            orig_path,
            options,
        )
    }

    /// Rewrite the tip commit: its message, plus any paths given (they are
    /// staged first, so the same ticked-file rule as a normal commit applies).
    ///
    /// `body` follows the engine's amend semantics: `None` keeps HEAD's body,
    /// `Some("")` clears it, and `Some(text)` replaces it.
    pub fn amend(
        &self,
        repo_id: &str,
        paths: &[String],
        summary: &str,
        body: Option<&str>,
        no_verify: bool,
    ) -> Result<String> {
        let repo_path = self.known_path(repo_id)?;
        let summary = summary.to_string();
        let body = body.map(str::to_string);
        let paths = paths.to_vec();
        let amended = self.runtime.block_on(async {
            ops::stage_paths(&self.runner, &repo_path, &paths).await?;
            ops::amend_commit_with_options(
                &self.runner,
                &repo_path,
                &paths,
                &summary,
                body.as_deref(),
                None,
                no_verify,
            )
            .await
        })?;
        Ok(amended.short)
    }

    /// Throw away every changed path at once, with the same backup safety net.
    pub fn discard_paths(&self, repo_id: &str, paths: &[String]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::discard(&self.runner, &repo_path, paths))?;
        Ok(())
    }

    /// Put the working tree aside under a message.
    pub fn stash_all(&self, repo_id: &str, message: Option<&str>) -> Result<()> {
        self.stash_workspace(repo_id, message, true)
    }

    /// Stash uncommitted changes, optionally including untracked files.
    /// Nothing to stash is not an error.
    pub fn stash_workspace(
        &self,
        repo_id: &str,
        message: Option<&str>,
        include_untracked: bool,
    ) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        let message = message.map(str::to_string);
        self.runtime.block_on(stash_push(
            &self.runner,
            &repo_path,
            message.as_deref(),
            include_untracked,
        ))?;
        Ok(())
    }

    /// Bring stash `index` back and remove it from the list.
    pub fn stash_pop(&self, repo_id: &str, index: u32) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(stash_pop(&self.runner, &repo_path, index))?;
        Ok(())
    }

    /// Throw away the working-tree changes of one path, keeping a backup ref so
    /// a mistaken discard is recoverable from the repository itself.
    pub fn discard(&self, repo_id: &str, path: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        let paths = vec![path.to_string()];
        self.runtime
            .block_on(ops::discard(&self.runner, &repo_path, &paths))?;
        Ok(())
    }

    /// Backup refs and trash entries that can be recovered for one repository.
    pub fn recovery(&self, repo_id: &str) -> Result<(Vec<BackupInfo>, Vec<TrashEntry>)> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime.block_on(async {
            let backups = ops::list_backups(&self.runner, &repo_path).await?;
            let trash = ops::list_trash(&self.runner, &repo_path).await?;
            Ok((backups, trash))
        })
    }

    /// Restore one backup ref / trash snapshot. History backups require a
    /// clean tree; discards restore only the paths they captured.
    pub fn restore_backup(&self, repo_id: &str, backup_ref: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::restore_backup(&self.runner, &repo_path, backup_ref))?;
        Ok(())
    }

    /// Delete one backup ref, its metadata and any trash it owns.
    pub fn delete_backup(&self, repo_id: &str, backup_ref: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::delete_backup(&self.runner, &repo_path, backup_ref))?;
        Ok(())
    }

    /// Prune backups older than 30 days; returns how many were removed.
    pub fn prune_backups(&self, repo_id: &str) -> Result<usize> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(ops::prune_old_backups(&self.runner, &repo_path)))
    }

    /// Move one trashed untracked file back to its repository path.
    pub fn restore_trash(
        &self,
        repo_id: &str,
        trash_id: &str,
        original_path: &str,
        overwrite: bool,
    ) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime.block_on(ops::restore_trash(
            &self.runner,
            &repo_path,
            trash_id,
            original_path,
            overwrite,
        ))?;
        Ok(())
    }

    /// Permanently delete one trashed untracked file.
    pub fn delete_trash(&self, repo_id: &str, trash_id: &str, original_path: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime.block_on(ops::delete_trash(
            &self.runner,
            &repo_path,
            trash_id,
            original_path,
        ))?;
        Ok(())
    }

    /// Folder that holds this repository's trashed untracked files.
    pub fn trash_dir(&self, repo_id: &str) -> Result<PathBuf> {
        let repo_path = self.known_path(repo_id)?;
        let git_dir = self
            .runtime
            .block_on(ops::get_real_git_dir(&self.runner, &repo_path))?;
        let trash = git_dir.join("vantage-trash");
        std::fs::create_dir_all(&trash).context("create the trash folder")?;
        Ok(trash)
    }

    /// Undo the tip commit of a repository, keeping its changes staged.
    ///
    /// The engine refuses when the commit is already on a remote branch
    /// (undoing it there would rewrite published history) and writes a backup
    /// ref before resetting, so the commit is never silently lost.
    pub fn undo_commit(&self, repo_id: &str) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(ops::undo_last_commit(&self.runner, &repo_path))?;
        Ok(())
    }

    /// Squash every commit from HEAD back through `up_to` (inclusive) into one
    /// commit with the given message. Returns the new commit's short SHA.
    ///
    /// The engine refuses dirty trees, in-progress operations, merge commits,
    /// the initial commit, published commits and non-linear ranges.
    pub fn squash_commits(
        &self,
        repo_id: &str,
        up_to: &str,
        summary: &str,
        body: Option<&str>,
    ) -> Result<String> {
        let repo_path = self.known_path(repo_id)?;
        let up_to = up_to.to_string();
        let summary = summary.to_string();
        let body = body
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let squashed = self.runtime.block_on(ops::squash_commits(
            &self.runner,
            &repo_path,
            &up_to,
            &summary,
            body.as_deref(),
        ))?;
        Ok(squashed.short)
    }

    /// Move one local commit one place up (newer) or down (older) in the
    /// current branch's linear history. Returns the new tip's short SHA.
    ///
    /// Runs a non-interactive `git rebase -i` sequence edit; conflicts abort
    /// and restore the original history.
    pub fn move_commit(&self, repo_id: &str, sha: &str, up: bool) -> Result<String> {
        let repo_path = self.known_path(repo_id)?;
        let direction = if up {
            ops::MoveDirection::Up
        } else {
            ops::MoveDirection::Down
        };
        let moved =
            self.runtime
                .block_on(ops::move_commit(&self.runner, &repo_path, sha, direction))?;
        Ok(moved.short)
    }

    /// Stage or unstage every path in one repository, in a single git call.
    ///
    /// "Select all" goes through this instead of looping over
    /// [`Backend::set_staged`], so the whole list costs one process.
    pub fn set_all_staged(&self, repo_id: &str, staged: bool) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        let result = self.runtime.block_on(async {
            if staged {
                ops::stage_all(&self.runner, &repo_path).await
            } else {
                ops::unstage_all(&self.runner, &repo_path).await
            }
        });
        result.with_context(|| {
            format!(
                "{} every path in `{}`",
                if staged { "stage" } else { "unstage" },
                repo_path.display()
            )
        })
    }

    /// The full SHA of the repository's checked-out HEAD, or `None` when the
    /// branch is unborn. Used to refuse a queued commit when HEAD moved.
    pub fn head_sha(&self, repo_id: &str) -> Result<Option<String>> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime.block_on(async {
            let output = self
                .runner
                .run_read(&repo_path, &["rev-parse", "--verify", "HEAD"])
                .await?;
            if !output.success() {
                return Ok(None);
            }
            Ok(Some(output.stdout_string().trim().to_string()))
        })
    }

    /// Commit with the composer's extras: co-authors, trailer lines
    /// (`Signed-off-by` and friends) and the empty-commit opt-in.
    ///
    /// Returns the short SHA so the UI can name the commit it just created.
    /// The engine does the staging, identity validation and conflict checks;
    /// this adapter only moves the call off the UI thread.
    #[allow(clippy::too_many_arguments)]
    pub fn commit_extended(
        &self,
        repo_id: &str,
        paths: &[String],
        summary: &str,
        body: Option<&str>,
        co_authors: &[String],
        trailers: &[String],
        allow_empty: bool,
        no_verify: bool,
    ) -> Result<String> {
        let repo_path = self.known_path(repo_id)?;
        let summary = summary.to_string();
        let body = body.map(str::to_string);
        let paths = paths.to_vec();
        let co_authors = co_authors.to_vec();
        let extras = ops::CommitExtras {
            trailers: trailers.to_vec(),
            allow_empty,
        };
        let committed = self.runtime.block_on(async {
            // Assert the index from the caller's list before committing. Each
            // tick stage runs as its own git process, so one can still be in
            // flight when the commit starts; without this the engine would see
            // that path as unselected and silently leave it behind.
            if !paths.is_empty() {
                ops::stage_paths(&self.runner, &repo_path, &paths).await?;
            }
            ops::commit_with_options_and_extras(
                &self.runner,
                &repo_path,
                &paths,
                &summary,
                body.as_deref(),
                &co_authors,
                None,
                &extras,
                no_verify,
            )
            .await
        })?;
        Ok(committed.short)
    }

    /// Effective Git identity for one repository, with the config layer each
    /// value came from (repo, global, system or unset).
    pub fn identity(&self, repo_id: &str) -> Result<vantage_core::git::identity::GitIdentity> {
        let repo_path = self.known_path(repo_id)?;
        Ok(self
            .runtime
            .block_on(vantage_core::git::identity::read_identity(
                &self.runner,
                Some(&repo_path),
            ))?)
    }

    /// Set (or clear, with `None`) the repository-local `user.name` and
    /// `user.email`. The global identity is never touched.
    pub fn set_repo_identity(
        &self,
        repo_id: &str,
        name: Option<&str>,
        email: Option<&str>,
    ) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        self.runtime
            .block_on(vantage_core::git::identity::write_identity(
                &self.runner,
                Some(&repo_path),
                vantage_core::git::identity::IdentityScope::Repo,
                name,
                email,
            ))?;
        Ok(())
    }

    /// Stage or unstage one file, addressed by its repository-relative path.
    pub fn set_staged(&self, repo_id: &str, path: &str, staged: bool) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        let result = self.runtime.block_on(async {
            if staged {
                ops::stage_path(&self.runner, &repo_path, path).await
            } else {
                ops::unstage_path(&self.runner, &repo_path, path).await
            }
        });
        result.with_context(|| {
            format!(
                "{} `{path}` in `{}`",
                if staged { "stage" } else { "unstage" },
                repo_path.display()
            )
        })
    }

    /// Stage, unstage or discard selected lines of one file.
    ///
    /// The engine re-reads the authoritative diff for the tree being changed,
    /// verifies every selected line still matches, and applies the synthesized
    /// patch atomically: a failure changes nothing. A line-level discard keeps
    /// a backup ref, exactly like a whole-file discard.
    pub fn partial_lines(
        &self,
        repo_id: &str,
        path: &str,
        selection: &[SelectedLine],
        action: ops::PartialAction,
    ) -> Result<()> {
        let repo_path = self.known_path(repo_id)?;
        let result = self.runtime.block_on(ops::partial_lines(
            &self.runner,
            &repo_path,
            path,
            selection,
            action,
            false,
        ));
        result
            .map(|_| ())
            .with_context(|| format!("update the selected lines of `{path}`"))
    }

    /// Vantage groups live in `PersistedState.extra` under [`EXTRA_KEY`]:
    /// an ordered group list plus `repo id -> group name` assignments. A state
    /// file saved before the rename reads from [`LEGACY_EXTRA_KEY`] until the
    /// startup migration moves it.
    pub fn groups(&self) -> (Vec<String>, BTreeMap<String, String>) {
        groups_from(&self.state())
    }

    pub fn set_groups(
        &self,
        groups: &[String],
        assignments: &BTreeMap<String, String>,
    ) -> Result<()> {
        let groups = groups.to_vec();
        let assignments = assignments.clone();
        self.update_now(move |state| {
            sets_groups_in(state, &groups, &assignments);
            Ok(())
        })
    }

    /// Absolute path for a repo id.
    pub fn repo_path(&self, repo_id: &str) -> Option<PathBuf> {
        self.state()
            .repos
            .iter()
            .find(|repo| repo.id == repo_id)
            .map(|repo| PathBuf::from(&repo.path))
    }

    /// Ids of every repository currently in the workspace.
    pub fn repo_ids(&self) -> std::collections::HashSet<String> {
        self.state().repos.into_iter().map(|repo| repo.id).collect()
    }

    // ---------------- internals ----------------

    fn state(&self) -> PersistedState {
        let (state, warning) = self.load_state();
        if let Some(warning) = warning {
            if let Ok(mut slot) = self.state_warning.lock() {
                if slot.is_none() {
                    *slot = Some(warning);
                }
            }
        }
        state
    }

    /// Read the live state from the test override or the process-wide handle.
    fn load_state(&self) -> (PersistedState, Option<String>) {
        match &self.persistence {
            Some(persistence) => persistence.load(),
            None => repos::load_state(),
        }
    }

    /// Apply a critical mutation to the latest on-disk state and wait for it,
    /// so it cannot be lost under a queued settings write.
    fn update_now<F>(&self, update: F) -> Result<()>
    where
        F: FnOnce(&mut PersistedState) -> Result<(), vantage_core::AppError> + Send + 'static,
    {
        match &self.persistence {
            Some(persistence) => persistence
                .update_and_wait(update)
                .context("save the workspace state"),
            None => repos::update_state_now(update).context("save the workspace state"),
        }
    }

    /// Apply a low-priority mutation through the same persistence handle as
    /// [`Backend::update_now`], coalesced with nearby writes.
    fn update_debounced<F>(&self, update: F) -> Result<()>
    where
        F: FnOnce(&mut PersistedState) -> Result<(), vantage_core::AppError> + Send + 'static,
    {
        match &self.persistence {
            Some(persistence) => persistence
                .update_debounced(update)
                .context("save the workspace state"),
            None => repos::update_state_debounced(update).context("save the workspace state"),
        }
    }

    /// Move grouping settings written under the pre-rename key to
    /// [`EXTRA_KEY`], once, at startup.
    ///
    /// A failure here must not keep the dashboard from opening, so the write
    /// error is reported and dropped; the in-memory fallback in
    /// [`groups_from`] still shows the legacy groups on this run.
    fn migrate_legacy_groups(&self) {
        let mut state = self.state();
        if !migrate_legacy_groups_in(&mut state) {
            return;
        }
        if let Err(error) = self.update_now(|state| {
            migrate_legacy_groups_in(state);
            Ok(())
        }) {
            eprintln!("failed to migrate legacy group settings: {error:#}");
        }
    }

    /// Path of a repo that must exist, for the commands that take an id but
    /// have nothing to return.
    fn known_path(&self, repo_id: &str) -> Result<PathBuf> {
        self.repo_path(repo_id)
            .ok_or_else(|| anyhow!("no repository with id `{repo_id}` in the workspace"))
    }

    /// Map one persisted entry, re-reading its git state. `Err` carries git's
    /// own message so the UI can name the repository that failed.
    ///
    /// The status is queried for the real checked-out HEAD (`None` for both
    /// target branch and marker): Vantage shows the working tree, not the
    /// tracked branch Vantage's panes may be pinned to.
    ///
    /// This uses the full snapshot rather than [`query_repo_overview`]: the
    /// row now carries an in-progress merge/rebase/cherry-pick/revert, which
    /// the operation banner and the commit guard read.
    ///
    /// [`query_repo_overview`]: vantage_core::git::status::query_repo_overview
    fn map_entry(&self, entry: &RepoEntry, group: String) -> Result<Repository, String> {
        let path = PathBuf::from(&entry.path);
        // The full snapshot includes the in-progress operation marker, which
        // drives the merge/cherry-pick Continue/Abort banner.
        let snapshot = self.runtime.block_on(query_repo_status_snapshot(
            &self.runner,
            &entry.id,
            &path,
            None,
            None,
        ));
        if let Some(error) = snapshot.status.error.as_deref() {
            return Err(format!("{}: {error}", entry.display_name()));
        }
        Ok(repo_map::map_repo(
            &self.runtime,
            &self.runner,
            entry,
            &snapshot.status,
            &snapshot.records,
            snapshot.head_sha.as_deref(),
            group,
        ))
    }
}

/// Map `items` with at most `max_workers` threads, keeping the input order.
///
/// Values and errors are collected separately, so one failed item cannot drop
/// or reorder the successful ones. The pool reads a shared index instead of
/// splitting the input into fixed chunks: a slow item delays only the worker
/// that picked it, not the rest of its chunk.
fn map_ordered_bounded<T, U, E, F>(items: &[T], max_workers: usize, map: F) -> (Vec<U>, Vec<E>)
where
    T: Sync,
    U: Send,
    E: Send,
    F: Fn(&T) -> Result<U, E> + Sync,
{
    if items.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let workers = max_workers.max(1).min(items.len());
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<Result<U, E>>>> = items.iter().map(|_| Mutex::new(None)).collect();

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(index) else {
                    break;
                };
                let result = map(item);
                *slots[index]
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result);
            });
        }
    });

    let mut values = Vec::with_capacity(items.len());
    let mut errors = Vec::new();
    for slot in slots {
        match slot
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            Some(Ok(value)) => values.push(value),
            Some(Err(error)) => errors.push(error),
            None => unreachable!("every worker index is within the item slice"),
        }
    }
    (values, errors)
}

fn group_of(assignments: &BTreeMap<String, String>, repo_id: &str) -> String {
    assignments
        .get(repo_id)
        .cloned()
        .unwrap_or_else(|| UNGROUPED.to_string())
}

/// The `{ "groups": [...], "assignments": { id: group } }` object, or empty
/// collections when Vantage has never written its settings.
///
/// Settings under [`EXTRA_KEY`] win; a state file from before the rename only
/// has [`LEGACY_EXTRA_KEY`]. Startup migrates that, but reading the fallback
/// keeps the groups intact if the migration's save fails.
fn groups_from(state: &PersistedState) -> (Vec<String>, BTreeMap<String, String>) {
    let mut groups = Vec::new();
    let mut assignments = BTreeMap::new();

    let Some(section) = state
        .extra
        .get(EXTRA_KEY)
        .or_else(|| state.extra.get(LEGACY_EXTRA_KEY))
        .and_then(|v| v.as_object())
    else {
        return (groups, assignments);
    };
    if let Some(list) = section.get("groups").and_then(|v| v.as_array()) {
        groups = list
            .iter()
            .filter_map(|value| value.as_str().map(str::to_string))
            .collect();
    }
    if let Some(map) = section.get("assignments").and_then(|v| v.as_object()) {
        assignments = map
            .iter()
            .filter_map(|(id, value)| value.as_str().map(|group| (id.clone(), group.to_string())))
            .collect();
    }
    (groups, assignments)
}

/// Store the group settings, leaving every other `extra` key untouched.
///
/// The legacy key is dropped so an old build (or the startup migration) cannot
/// resurrect stale groups over what the user just wrote.
fn sets_groups_in(
    state: &mut PersistedState,
    groups: &[String],
    assignments: &BTreeMap<String, String>,
) {
    let mut section = state
        .extra
        .get(EXTRA_KEY)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    section.insert("groups".to_string(), serde_json::json!(groups));
    section.insert("assignments".to_string(), serde_json::json!(assignments));
    state
        .extra
        .insert(EXTRA_KEY.to_string(), serde_json::Value::Object(section));
    state.extra.remove(LEGACY_EXTRA_KEY);
}

/// Build the Git overrides persisted in settings. An explicit proxy wins over
/// the detected system proxy; the credential helper is only set when enabled.
fn build_git_config(settings: &UiSettings, detected_proxy: Option<String>) -> GitConfig {
    let proxy = config::sanitize_proxy(&settings.git_proxy)
        .or_else(|| detected_proxy.as_deref().and_then(config::sanitize_proxy));
    let credential_helper = settings
        .use_git_credential_manager
        .then(|| "manager".to_string());
    GitConfig {
        proxy,
        credential_helper,
    }
}

/// Store the v2 preferences inside the shared `vantage` object, preserving
/// groups, assignments and any future keys.
fn sets_ui_settings_in(state: &mut PersistedState, settings: &UiSettings) -> Result<()> {
    let mut section = state
        .extra
        .get(EXTRA_KEY)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    section.insert(
        "settings".to_string(),
        serde_json::to_value(settings).context("serialize Vantage settings")?,
    );
    state
        .extra
        .insert(EXTRA_KEY.to_string(), serde_json::Value::Object(section));
    Ok(())
}

/// Copy the pre-rename group settings to [`EXTRA_KEY`] unless a non-empty
/// section is already there, then drop the legacy key. Returns whether `state`
/// changed and therefore needs saving.
fn migrate_legacy_groups_in(state: &mut PersistedState) -> bool {
    let Some(legacy) = state.extra.get(LEGACY_EXTRA_KEY).cloned() else {
        return false;
    };

    let mut section = state
        .extra
        .get(EXTRA_KEY)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    let new_section_value = serde_json::Value::Object(section.clone());
    if groups_section_is_empty(&new_section_value) {
        if let Some(legacy) = legacy.as_object() {
            for key in ["groups", "assignments"] {
                if let Some(value) = legacy.get(key) {
                    section.insert(key.to_string(), value.clone());
                }
            }
        }
    }
    state
        .extra
        .insert(EXTRA_KEY.to_string(), serde_json::Value::Object(section));
    state.extra.remove(LEGACY_EXTRA_KEY);
    true
}

/// True when a group section names no groups and assigns none. A section that
/// is not an object at all also counts as empty, so a malformed placeholder
/// does not block the migration.
fn groups_section_is_empty(section: &serde_json::Value) -> bool {
    let no_groups = section
        .get("groups")
        .and_then(|value| value.as_array())
        .is_none_or(|groups| groups.is_empty());
    let no_assignments = section
        .get("assignments")
        .and_then(|value| value.as_object())
        .is_none_or(|assignments| assignments.is_empty());
    no_groups && no_assignments
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_remote_round_trip_for_a_workspace_repo() {
        let dir = tempfile::tempdir().unwrap();
        let repo_path = dir.path().join("repo");
        std::fs::create_dir_all(&repo_path).unwrap();
        let backend = Backend::with_state_path(dir.path().join("state.json")).unwrap();
        backend
            .runtime
            .block_on(backend.runner.run_write(&repo_path, &["init"], 10))
            .unwrap();
        let repo = backend.add_repo(repo_path.to_str().unwrap()).unwrap();
        let id = repo.id;

        // Repository scope only: the test must never rewrite the machine's
        // global git identity.
        backend
            .write_identity(
                Some(&id),
                IdentityScope::Repo,
                Some("Temp Author"),
                Some("temp@example.com"),
            )
            .unwrap();
        let identity = backend.read_identity(Some(&id)).unwrap();
        assert_eq!(identity.local_name.as_deref(), Some("Temp Author"));
        assert_eq!(identity.local_email.as_deref(), Some("temp@example.com"));
        assert_eq!(identity.name_source, "repo");

        assert_eq!(backend.remote_url(&id).unwrap(), None);
        backend
            .set_remote_url(&id, "https://example.com/owner/repo.git")
            .unwrap();
        assert_eq!(
            backend.remote_url(&id).unwrap(),
            Some("https://example.com/owner/repo.git".to_string())
        );
        assert!(
            backend.set_remote_url(&id, "").is_err(),
            "an empty URL must be refused"
        );
        assert_eq!(
            backend.remote_url(&id).unwrap(),
            Some("https://example.com/owner/repo.git".to_string())
        );

        backend
            .write_identity(Some(&id), IdentityScope::Repo, None, None)
            .unwrap();
        assert_eq!(backend.read_identity(Some(&id)).unwrap().local_name, None);
    }

    #[test]
    fn absolute_time_label_is_a_readable_local_stamp() {
        // 2023-11-14T22:13:20Z; the local date may shift a few hours either
        // way, but never out of the year.
        let label = absolute_time_label(1_700_000_000);
        assert!(label.starts_with("2023-"), "{label}");
        assert_eq!(label.len(), "2023-11-14 22:13".len(), "{label}");
        assert!(label.contains(':'), "{label}");
    }

    #[test]
    fn groups_round_trip_through_the_state_extra() {
        let mut state = PersistedState::default();
        let groups = vec!["AI Tools".to_string(), "Web Apps".to_string()];
        let mut assignments = BTreeMap::new();
        assignments.insert("repo-1".to_string(), "Web Apps".to_string());

        sets_groups_in(&mut state, &groups, &assignments);

        assert_eq!(groups_from(&state), (groups.clone(), assignments.clone()));
        assert_eq!(group_of(&assignments, "repo-1"), "Web Apps");
        assert_eq!(group_of(&assignments, "repo-2"), UNGROUPED);
    }

    #[test]
    fn groups_do_not_disturb_other_extra_keys() {
        let mut state = PersistedState::default();
        state
            .extra
            .insert("futureSetting".to_string(), serde_json::json!({ "a": 1 }));
        sets_groups_in(
            &mut state,
            &["Packages & CLI".to_string()],
            &BTreeMap::new(),
        );

        assert!(state.extra.contains_key("futureSetting"));
        assert_eq!(groups_from(&state).0, ["Packages & CLI".to_string()]);
    }

    #[test]
    fn state_without_vantage_settings_has_no_groups() {
        let (groups, assignments) = groups_from(&PersistedState::default());
        assert!(groups.is_empty());
        assert!(assignments.is_empty());
    }

    /// The shape the pre-rename build wrote, including the assignments the
    /// user's real `state.json` has.
    fn legacy_settings(state: &mut PersistedState) {
        state.extra.insert(
            LEGACY_EXTRA_KEY.to_string(),
            serde_json::json!({
                "groups": ["Ungrouped", "SE"],
                "assignments": { "repo-se": "SE" },
            }),
        );
    }

    #[test]
    fn legacy_group_settings_are_read_when_vantage_is_absent() {
        let mut state = PersistedState::default();
        legacy_settings(&mut state);

        let (groups, assignments) = groups_from(&state);
        assert_eq!(groups, ["Ungrouped".to_string(), "SE".to_string()]);
        assert_eq!(assignments.get("repo-se"), Some(&"SE".to_string()));
        assert_eq!(group_of(&assignments, "repo-other"), UNGROUPED);
    }

    #[test]
    fn vantage_group_settings_win_over_the_legacy_key() {
        let mut state = PersistedState::default();
        legacy_settings(&mut state);
        sets_groups_in(
            &mut state,
            &["New".to_string()],
            &BTreeMap::from([("repo-new".to_string(), "New".to_string())]),
        );

        let (groups, assignments) = groups_from(&state);
        assert_eq!(groups, ["New".to_string()]);
        assert_eq!(assignments.len(), 1);
        assert_eq!(assignments.get("repo-new"), Some(&"New".to_string()));
    }

    #[test]
    fn writing_groups_removes_the_legacy_key() {
        let mut state = PersistedState::default();
        legacy_settings(&mut state);
        state
            .extra
            .insert("futureSetting".to_string(), serde_json::json!({ "a": 1 }));

        sets_groups_in(
            &mut state,
            &["Packages & CLI".to_string()],
            &BTreeMap::new(),
        );

        assert!(state.extra.contains_key(EXTRA_KEY));
        assert!(!state.extra.contains_key(LEGACY_EXTRA_KEY));
        assert!(state.extra.contains_key("futureSetting"));
    }

    #[test]
    fn migration_copies_legacy_groups_and_drops_the_key() {
        let mut state = PersistedState::default();
        legacy_settings(&mut state);
        state
            .extra
            .insert("futureSetting".to_string(), serde_json::json!({ "a": 1 }));

        assert!(migrate_legacy_groups_in(&mut state));

        assert!(!state.extra.contains_key(LEGACY_EXTRA_KEY));
        assert!(state.extra.contains_key("futureSetting"));
        let (groups, assignments) = groups_from(&state);
        assert_eq!(groups, ["Ungrouped".to_string(), "SE".to_string()]);
        assert_eq!(assignments.get("repo-se"), Some(&"SE".to_string()));
    }

    #[test]
    fn migration_keeps_non_empty_vantage_settings() {
        let mut state = PersistedState::default();
        legacy_settings(&mut state);
        sets_groups_in(
            &mut state,
            &["Mine".to_string()],
            &BTreeMap::from([("repo-mine".to_string(), "Mine".to_string())]),
        );
        // `sets_groups_in` already drops the legacy key; put a stale copy back
        // to prove the migration does not overwrite live data with it.
        legacy_settings(&mut state);

        assert!(migrate_legacy_groups_in(&mut state));
        assert!(!state.extra.contains_key(LEGACY_EXTRA_KEY));
        let (groups, assignments) = groups_from(&state);
        assert_eq!(groups, ["Mine".to_string()]);
        assert_eq!(assignments.get("repo-mine"), Some(&"Mine".to_string()));
        assert_eq!(assignments.get("repo-se"), None);
    }

    #[test]
    fn migration_is_a_no_op_without_the_legacy_key() {
        let mut state = PersistedState::default();
        assert!(!migrate_legacy_groups_in(&mut state));
        assert!(state.extra.is_empty());
    }

    #[test]
    fn writing_groups_preserves_v2_settings() {
        let mut state = PersistedState::default();
        let settings = UiSettings {
            theme: crate::settings::ThemeChoice::Dark,
            diff_ignore_whitespace: true,
            diff_context: crate::model::DiffContext::WholeFile,
            ..UiSettings::default()
        };
        sets_ui_settings_in(&mut state, &settings).unwrap();

        sets_groups_in(
            &mut state,
            &["SE".to_string()],
            &BTreeMap::from([("repo-se".to_string(), "SE".to_string())]),
        );

        assert_eq!(groups_from(&state).0, ["SE".to_string()]);
        let loaded = UiSettings::from_state(&state);
        assert_eq!(loaded.theme, crate::settings::ThemeChoice::Dark);
        assert!(
            loaded.diff_ignore_whitespace,
            "diff controls survive a write and reload"
        );
        assert_eq!(loaded.diff_context, crate::model::DiffContext::WholeFile);
    }

    #[test]
    fn writing_settings_preserves_groups() {
        let mut state = PersistedState::default();
        sets_groups_in(
            &mut state,
            &["Ungrouped".to_string(), "SE".to_string()],
            &BTreeMap::from([("repo-se".to_string(), "SE".to_string())]),
        );

        sets_ui_settings_in(
            &mut state,
            &UiSettings {
                auto_fetch_minutes: 15,
                ..UiSettings::default()
            },
        )
        .unwrap();

        let (groups, assignments) = groups_from(&state);
        assert_eq!(groups, ["Ungrouped".to_string(), "SE".to_string()]);
        assert_eq!(assignments.get("repo-se"), Some(&"SE".to_string()));
        assert_eq!(UiSettings::from_state(&state).auto_fetch_minutes, 15);
    }

    #[test]
    fn bounded_mapping_keeps_order_and_isolates_errors() {
        let items: Vec<usize> = (0..12).collect();
        let (values, errors) = map_ordered_bounded(&items, 4, |item| {
            // Later items finish first, so a chunked map would misorder them.
            std::thread::sleep(std::time::Duration::from_millis(
                ((6 - item % 7) * 2) as u64,
            ));
            if item % 5 == 0 {
                Err(format!("bad {item}"))
            } else {
                Ok(item * 2)
            }
        });

        assert_eq!(values, vec![2, 4, 6, 8, 12, 14, 16, 18, 22]);
        assert_eq!(errors, vec!["bad 0", "bad 5", "bad 10"]);
    }

    #[test]
    fn bounded_mapping_never_exceeds_its_worker_count() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::atomic::Ordering::SeqCst;

        let items: Vec<usize> = (0..16).collect();
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let (values, errors): (Vec<usize>, Vec<()>) = map_ordered_bounded(&items, 3, |item| {
            let running = active.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(running, SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(5));
            active.fetch_sub(1, SeqCst);
            Ok(*item)
        });

        assert_eq!(values, items);
        assert!(errors.is_empty());
        assert!(
            peak.load(SeqCst) <= 3,
            "mapping ran {} workers, not the requested 3",
            peak.load(SeqCst)
        );
    }

    #[test]
    fn bounded_mapping_shares_one_git_runtime() {
        let runtime = Runtime::new().unwrap();
        let items: Vec<u64> = (0..8).collect();
        let (values, errors): (Vec<u64>, Vec<String>) = map_ordered_bounded(&items, 4, |item| {
            runtime.block_on(async move {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                Ok(item * 2)
            })
        });

        assert_eq!(values, (0..8).map(|item| item * 2).collect::<Vec<_>>());
        assert!(errors.is_empty());
    }

    #[test]
    fn bounded_mapping_spawns_git_processes_on_the_shared_runtime() {
        let runtime = Runtime::new().unwrap();
        let runner = GitRunner::new();
        let temp = std::env::temp_dir();
        let items: Vec<u64> = (0..8).collect();
        let (values, errors): (Vec<u64>, Vec<String>) = map_ordered_bounded(&items, 4, |item| {
            runtime.block_on(async {
                let out = runner
                    .run_read(&temp, &["--version"])
                    .await
                    .map_err(|error| error.message)?;
                Ok(if out.success() { *item } else { u64::MAX })
            })
        });

        assert_eq!(values, items);
        assert!(errors.is_empty());
    }

    #[test]
    fn bounded_mapping_handles_an_empty_input() {
        let items: Vec<usize> = Vec::new();
        let (values, errors): (Vec<usize>, Vec<String>) =
            map_ordered_bounded(&items, 4, |item| Ok(*item));
        assert!(values.is_empty());
        assert!(errors.is_empty());
    }

    #[test]
    fn migration_adds_legacy_groups_without_dropping_v2_settings() {
        let mut state = PersistedState::default();
        sets_ui_settings_in(
            &mut state,
            &UiSettings {
                theme: crate::settings::ThemeChoice::Light,
                ..UiSettings::default()
            },
        )
        .unwrap();
        legacy_settings(&mut state);

        assert!(migrate_legacy_groups_in(&mut state));
        assert!(!state.extra.contains_key(LEGACY_EXTRA_KEY));
        let (groups, assignments) = groups_from(&state);
        assert_eq!(groups, ["Ungrouped".to_string(), "SE".to_string()]);
        assert_eq!(assignments.get("repo-se"), Some(&"SE".to_string()));
        assert_eq!(
            UiSettings::from_state(&state).theme,
            crate::settings::ThemeChoice::Light
        );
    }

    struct TempGitRepo {
        path: PathBuf,
    }

    impl TempGitRepo {
        fn new(name: &str) -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "vantage_backend_git_{name}_{}_{stamp}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).unwrap();
            let repo = Self { path };
            repo.git(&["init", "-b", "main"]);
            repo.git(&["config", "user.name", "Vantage Test"]);
            repo.git(&["config", "user.email", "vantage@test.local"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            // Keep the fixture hermetic when the machine sets a global
            // `core.hooksPath` for its own repositories.
            repo.git(&["config", "core.hooksPath", ".git/hooks"]);
            repo
        }

        fn git(&self, args: &[&str]) -> String {
            let (ok, stdout, stderr) = self.git_try(args);
            assert!(ok, "git {args:?} failed: {stderr}");
            stdout
        }

        fn git_try(&self, args: &[&str]) -> (bool, String, String) {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&self.path)
                .output()
                .expect("git runs");
            (
                out.status.success(),
                String::from_utf8_lossy(&out.stdout).trim().to_string(),
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            )
        }

        fn commit(&self, file: &str, contents: &str, message: &str) -> String {
            std::fs::write(self.path.join(file), contents).unwrap();
            self.git(&["add", file]);
            self.git(&["commit", "-m", message]);
            self.git(&["rev-parse", "HEAD"])
        }
    }

    impl Drop for TempGitRepo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn temp_backend(name: &str) -> (Backend, PathBuf) {
        let dir = temp_state_dir(name);
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        (backend, dir)
    }

    #[test]
    fn checkout_commit_detaches_and_checkout_returns() {
        let repo = TempGitRepo::new("checkout");
        let first = repo.commit("a.txt", "one\n", "first");
        repo.commit("a.txt", "two\n", "second");

        let (backend, state) = temp_backend("checkout");
        let row = backend.add_repo(repo.path.to_str().unwrap()).unwrap();

        backend.checkout_commit(&row.id, &first).unwrap();
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), first);
        let (ok, _, _) = repo.git_try(&["symbolic-ref", "-q", "HEAD"]);
        assert!(!ok, "checkout_commit leaves HEAD detached");
        assert_eq!(
            std::fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "one\n"
        );
        assert!(backend.commit_exists(&row.id, &first).unwrap());
        assert!(
            !backend
                .commit_exists(&row.id, "0123456789abcdef0123456789abcdef01234567")
                .unwrap(),
            "a SHA outside the repository must not exist"
        );

        backend
            .checkout_with(&row.id, "main", DirtyAction::Bring, false)
            .unwrap();
        assert_eq!(repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]), "main");
        assert_eq!(
            std::fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "two\n"
        );

        std::fs::remove_dir_all(&state).ok();
    }

    #[test]
    fn undo_commit_refuses_pushed_tips_and_undoes_local_ones() {
        let repo = TempGitRepo::new("undo");
        repo.commit("a.txt", "one\n", "first");
        let second = repo.commit("a.txt", "two\n", "second");

        let bare = repo.path.with_file_name(format!(
            "{}-bare",
            repo.path.file_name().unwrap().to_string_lossy()
        ));
        std::fs::create_dir_all(&bare).unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "--bare"])
            .current_dir(&bare)
            .output()
            .unwrap();
        assert!(init.status.success());
        repo.git(&["remote", "add", "origin", bare.to_str().unwrap()]);
        repo.git(&["push", "-u", "origin", "main"]);

        let (backend, state) = temp_backend("undo");
        let row = backend.add_repo(repo.path.to_str().unwrap()).unwrap();

        let error = backend
            .undo_commit(&row.id)
            .expect_err("a published tip must not be undone");
        assert!(
            error.to_string().contains("already on the remote"),
            "{error:#}"
        );
        assert_eq!(
            repo.git(&["rev-parse", "HEAD"]),
            second,
            "the refused undo leaves the tip alone"
        );

        repo.commit("a.txt", "three\n", "third");
        backend
            .undo_commit(&row.id)
            .expect("a local tip can be undone");
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), second);
        let status = repo.git(&["status", "--porcelain"]);
        assert!(
            status.contains("M  a.txt"),
            "the undone change is staged again: {status}"
        );

        std::fs::remove_dir_all(&bare).ok();
        std::fs::remove_dir_all(&state).ok();
    }

    fn temp_state_dir(name: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "vantage_backend_state_{name}_{}_{stamp}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn startup_keeps_the_corrupt_state_warning_for_the_ui() {
        let dir = temp_state_dir("corrupt");
        let path = dir.join("state.json");
        std::fs::write(&path, "{ not json").unwrap();

        let backend = Backend::with_state_path(path).unwrap();
        let warning = backend
            .take_state_warning()
            .expect("backend must preserve the load warning");
        assert!(
            warning.contains("could not read its saved state"),
            "{warning}"
        );
        assert!(
            backend.take_state_warning().is_none(),
            "the startup warning is delivered once"
        );
        assert_eq!(backend.state_backups().len(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn git_overrides_follow_proxy_and_credential_settings() {
        let settings = UiSettings {
            git_proxy: " http://proxy.local:8080 ".to_string(),
            use_git_credential_manager: true,
            ..UiSettings::default()
        };
        let config = build_git_config(&settings, Some("http://system:1".to_string()));
        assert_eq!(config.proxy.as_deref(), Some("http://proxy.local:8080"));
        assert_eq!(config.credential_helper.as_deref(), Some("manager"));

        let defaults = UiSettings::default();
        let config = build_git_config(&defaults, Some("http://system:1".to_string()));
        assert_eq!(
            config.proxy.as_deref(),
            Some("http://system:1"),
            "an empty setting falls back to the detected system proxy"
        );
        assert_eq!(config.credential_helper, None);
        assert!(
            !defaults.update_submodules_on_sync,
            "submodule updates on sync stay opt-in"
        );
    }

    #[test]
    fn saving_git_settings_reconfigures_the_runner() {
        let dir = temp_state_dir("git_config_runner");
        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let settings = UiSettings {
            git_proxy: "http://proxy.local:9999".to_string(),
            use_git_credential_manager: true,
            ..UiSettings::default()
        };
        backend.set_ui_settings(&settings).unwrap();

        let config = backend.runner.git_config();
        assert_eq!(config.proxy.as_deref(), Some("http://proxy.local:9999"));
        assert_eq!(config.credential_helper.as_deref(), Some("manager"));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn set_groups_reports_a_failed_state_write() {
        let dir = temp_state_dir("failed_save");
        let blocker = dir.join("not-a-directory");
        std::fs::write(&blocker, "blocked").unwrap();
        let backend = Backend::with_state_path(blocker.join("state.json")).unwrap();

        let error = backend
            .set_groups(&["Work".to_string()], &BTreeMap::new())
            .expect_err("an unwritable state path must fail");
        assert!(
            error.to_string().contains("save the workspace state"),
            "{error:#}"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_repository_mid_merge_carries_its_operation() {
        if std::process::Command::new("git")
            .arg("--version")
            .output()
            .map(|out| !out.status.success())
            .unwrap_or(true)
        {
            eprintln!("skipping: git is not installed");
            return;
        }

        let dir = temp_state_dir("operation");
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .output()
                .expect("run git");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.name", "Vantage Test"]);
        git(&["config", "user.email", "vantage@test.local"]);
        git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.join("shared.txt"), "base\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "base"]);
        git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(repo.join("shared.txt"), "feature\n").unwrap();
        git(&["commit", "-q", "-am", "feature"]);
        git(&["checkout", "-q", "main"]);
        std::fs::write(repo.join("shared.txt"), "main\n").unwrap();
        git(&["commit", "-q", "-am", "main"]);

        // Leave the repository paused on a merge conflict (MERGE_HEAD exists).
        let merge = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["merge", "feature"])
            .output()
            .expect("run git");
        assert!(!merge.status.success(), "the merge must conflict");

        let backend = Backend::with_state_path(dir.join("state.json")).unwrap();
        let mapped = backend.add_repo(repo.to_str().unwrap()).unwrap();
        assert_eq!(
            mapped.operation,
            Some(vantage_core::state::OperationKind::Merge),
            "the row must carry the in-progress merge for the banner"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn known_repo_id_resolves_a_subdirectory_to_its_repository() {
        let dir = temp_state_dir("known_repo");
        let repo = dir.join("alpha");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let path = dir.join("state.json");
        let state = PersistedState {
            repos: vec![RepoEntry {
                id: "repo-1".to_string(),
                path: repo.to_string_lossy().to_string(),
                name: "alpha".to_string(),
                alias: None,
                branch: None,
                pinned: false,
                order: 1,
                marker: None,
                notes: Vec::new(),
                last_opened_at: None,
            }],
            ..PersistedState::default()
        };
        std::fs::write(&path, serde_json::to_string(&state).unwrap()).unwrap();
        let backend = Backend::with_state_path(path).unwrap();

        assert_eq!(backend.known_repo_id(&repo).as_deref(), Some("repo-1"));
        assert_eq!(
            backend.known_repo_id(&repo.join("src")).as_deref(),
            Some("repo-1"),
            "a folder inside a repository opens that repository"
        );
        assert_eq!(backend.known_repo_id(&dir), None);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn shell_env_overlay_loads_once_and_clears_when_disabled() {
        let dir = tempfile::tempdir().unwrap();
        let backend = Backend::with_state_path(dir.path().join("state.json")).unwrap();
        assert!(backend.hook_env().is_empty(), "off by default");

        let mut settings = UiSettings {
            load_shell_env: true,
            shell_path: "/bin/sh".to_string(),
            ..UiSettings::default()
        };
        backend.sync_hook_env(&settings);
        let loaded = backend.hook_env();
        assert!(
            loaded.iter().any(|(key, _)| key == "PATH"),
            "expected PATH from /bin/sh in the loaded overlay"
        );

        settings.load_shell_env = false;
        backend.sync_hook_env(&settings);
        assert!(
            backend.hook_env().is_empty(),
            "disabling must clear the overlay"
        );
    }
}
