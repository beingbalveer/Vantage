use crate::error::AppError;
use crate::git::ops::get_real_git_dir;
use crate::git::runner::GitRunner;
use crate::git::stash::{stash_pop_locked, stash_push_locked};
use crate::git::status::detect_operation;
use crate::state::{BranchInfo, CheckoutResult, OperationKind};
use std::path::Path;

use serde::{Deserialize, Serialize};

/// A git tag. `target` is the peeled commit/object SHA the tag ultimately
/// points at (for annotated tags this is `%(*objectname)`, not the tag
/// object itself), so callers can match it directly against a commit row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagInfo {
    pub name: String,
    pub target: String,
    pub annotated: bool,
    /// Annotated tag message subject line; `None` for lightweight tags.
    pub message: Option<String>,
    /// Tag creation date (annotated) or target commit date (lightweight).
    pub date: Option<String>,
}

/// Machine-parseable `for-each-ref` format. Fields are separated by the ASCII
/// unit separator (0x1f). `%(*objectname)` is empty for lightweight tags.
const TAG_FORMAT: &str = "%(refname:short)\x1f%(objecttype)\x1f%(objectname)\x1f%(*objectname)\x1f%(creatordate:iso-strict)\x1f%(contents:subject)";

pub async fn list_branches(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Vec<BranchInfo>, AppError> {
    let out = runner
        .run_read(
            repo_path,
            &[
                "for-each-ref",
                "--format=%(refname:short)\x1f%(upstream:short)\x1f%(HEAD)\x1f%(committerdate:iso-strict)",
                "refs/heads",
            ],
        )
        .await?;

    if !out.success() {
        return Err(AppError::other(out.stderr));
    }

    let mut branches = Vec::new();
    for line in out.stdout_string().lines() {
        let parts: Vec<&str> = line.split('\x1f').collect();
        if parts.is_empty() {
            continue;
        }

        let name = parts[0].trim().to_string();
        let upstream = if parts.len() > 1 && !parts[1].trim().is_empty() {
            Some(parts[1].trim().to_string())
        } else {
            None
        };
        let is_head = parts.len() > 2 && parts[2].trim() == "*";
        let updated_at = parts
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());

        branches.push(BranchInfo {
            name,
            upstream,
            is_head,
            updated_at,
        });
    }

    Ok(branches)
}

pub async fn checkout_branch(
    runner: &GitRunner,
    repo_path: &Path,
    branch: &str,
) -> Result<(), AppError> {
    checkout_target(runner, repo_path, branch, DirtyAction::Bring, None, false)
        .await
        .map(|_| ())
}

/// What to do with uncommitted changes when switching refs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DirtyAction {
    /// Park the changes in a stash entry labelled with the current branch,
    /// then switch. Restore them later from the stash list.
    #[default]
    Leave,
    /// Run `git checkout` directly. Git carries non-conflicting changes across
    /// natively, and refuses (leaving everything on the current branch) when
    /// the target has conflicting files.
    Bring,
    /// Stash the changes (honouring `include_untracked`) and then switch.
    Stash,
}

impl DirtyAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Leave => "leave",
            Self::Bring => "bring",
            Self::Stash => "stash",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "bring" => Self::Bring,
            "stash" => Self::Stash,
            _ => Self::Leave,
        }
    }

    /// Whether the action parks changes in a stash before checking out.
    pub fn stashes(self) -> bool {
        !matches!(self, Self::Bring)
    }
}

/// Check out `target` (branch/tag/commit), optionally dealing with a dirty tree.
///
/// - [`DirtyAction::Bring`]: plain `git checkout`; Git carries non-conflicting
///   changes across and we surface its real error when it would overwrite them.
/// - [`DirtyAction::Leave`]: stash with a note naming the current branch, then
///   check out and leave the stash behind for later.
/// - [`DirtyAction::Stash`]: stash (honouring `include_untracked`), then check out.
///
/// A failed checkout restores the parked stash before returning Git's own error,
/// so the working tree is never stranded without the branch move.
pub async fn checkout_target(
    runner: &GitRunner,
    repo_path: &Path,
    target: &str,
    dirty_action: DirtyAction,
    stash_message: Option<&str>,
    include_untracked: bool,
) -> Result<CheckoutResult, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let dirty = working_tree_dirty(runner, repo_path).await?;
    if !dirty {
        checkout_locked(runner, repo_path, target).await?;
        return Ok(CheckoutResult {
            stash: None,
            carried_changes: false,
        });
    }

    if dirty_action == DirtyAction::Bring {
        checkout_locked(runner, repo_path, target).await?;
        return Ok(CheckoutResult {
            stash: None,
            carried_changes: true,
        });
    }

    let push = stash_for_switch(
        runner,
        repo_path,
        dirty_action,
        stash_message,
        include_untracked,
    )
    .await?;
    match checkout_locked(runner, repo_path, target).await {
        Ok(()) => Ok(CheckoutResult {
            stash: push.entry,
            carried_changes: false,
        }),
        Err(err) => {
            // Never strand the parked work: restore it on the current branch.
            if push.stashed {
                let _ = stash_pop_locked(runner, repo_path, 0).await;
            }
            Err(err)
        }
    }
}

/// Stash the working tree under a branch-labelled note. Shared by the existing
/// checkout and branch-creation paths.
async fn stash_for_switch(
    runner: &GitRunner,
    repo_path: &Path,
    dirty_action: DirtyAction,
    stash_message: Option<&str>,
    include_untracked: bool,
) -> Result<crate::state::StashPushResult, AppError> {
    let source = current_branch_name(runner, repo_path)
        .await?
        .unwrap_or_else(|| "detached HEAD".to_string());
    let prefix = match dirty_action {
        DirtyAction::Leave => "Left changes on",
        DirtyAction::Stash => "Stashed changes on",
        DirtyAction::Bring => "Changes on",
    };
    let default_message = format!("{prefix} {source}");
    let message = stash_message
        .map(str::trim)
        .filter(|message| !message.is_empty())
        .unwrap_or(default_message.as_str());
    // Leaving changes behind must take untracked files too, otherwise they
    // would follow the switch or block it.
    let include_untracked = include_untracked || dirty_action == DirtyAction::Leave;
    stash_push_locked(runner, repo_path, Some(message), include_untracked).await
}

/// Git's refusals that mean "the working tree is in the way", not a broken
/// repository. Used to type checkout, merge and pull failures as [`AppError::dirty`]
/// so the UI can offer the stash-and-continue prompt.
fn is_dirty_failure(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    [
        "local changes",
        "would be overwritten",
        "untracked working tree files",
        "untracked files",
        "please commit your changes or stash them",
        "commit your changes or stash them",
        "you have unstaged changes",
        "you have uncommitted changes",
        "your index contains uncommitted changes",
        "working tree has uncommitted changes",
        "cannot pull with rebase",
        "cannot merge with rebase",
    ]
    .iter()
    .any(|needle| text.contains(needle))
        && !text.contains("no local changes")
}

async fn checkout_locked(
    runner: &GitRunner,
    repo_path: &Path,
    target: &str,
) -> Result<(), AppError> {
    let out = runner
        .run_write(repo_path, &["checkout", target], 20)
        .await?;
    if !out.success() {
        let stderr = out.stderr.clone();
        let message = crate::error::strip_ansi(&stderr).trim().to_string();
        if is_dirty_failure(&message) {
            return Err(AppError::dirty(message).with_stderr(stderr));
        }
        return Err(AppError::other(message).with_stderr(stderr));
    }
    Ok(())
}

/// What a merge left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutcome {
    /// True when git stopped on conflicts; the working tree is left for the
    /// user, exactly as the command line would.
    pub conflicted: bool,
}

/// Merge `target` (a branch or remote ref) into the checked-out branch.
pub async fn merge_into_current(
    runner: &GitRunner,
    repo_path: &Path,
    target: &str,
) -> Result<MergeOutcome, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let out = runner
        .run_write(repo_path, &["merge", "--no-edit", target], 120)
        .await?;
    if out.success() {
        return Ok(MergeOutcome { conflicted: false });
    }
    let stderr = out.stderr.clone();
    let message = crate::error::strip_ansi(&stderr).trim().to_string();
    if is_dirty_failure(&message) {
        return Err(AppError::dirty(message).with_stderr(stderr));
    }
    if stderr.contains("CONFLICT") || stderr.contains("Automatic merge failed") {
        return Ok(MergeOutcome { conflicted: true });
    }
    Err(AppError::other(message).with_stderr(stderr))
}

// ---------------- Guided rebase / squash merge / force push ----------------

/// What a started rebase left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseOutcome {
    /// The rebase paused (usually on conflicts) and waits for continue/abort.
    pub conflicted: bool,
    /// The rewritten branch no longer contains its upstream tip, so a normal
    /// push would be rejected and the UI must offer a force push.
    pub force_push_required: bool,
}

/// What a squash merge left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SquashMergeOutcome {
    /// `git merge --squash` stopped on conflicts; the index keeps the
    /// unmerged entries until the user resolves them, continues or aborts.
    pub conflicted: bool,
}

/// Everything the confirmation dialog needs before a squash merge: which
/// commits are folded and the message the squashed commit will carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SquashMergePlan {
    pub branch: String,
    pub current: String,
    pub commit_count: u32,
    pub message: String,
}

/// The prepared squash-merge commit message: one subject line naming both
/// branches, then the squashed commits' subjects so the result stays readable
/// in history.
pub fn squash_merge_message(branch: &str, current: &str, subjects: &[String]) -> String {
    let mut message = format!("Squash merge {branch} into {current}");
    let subjects: Vec<&str> = subjects
        .iter()
        .map(|subject| subject.trim())
        .filter(|subject| !subject.is_empty())
        .collect();
    if !subjects.is_empty() {
        message.push_str("\n\n");
        for (index, subject) in subjects.iter().enumerate() {
            if index > 0 {
                message.push('\n');
            }
            message.push_str("- ");
            message.push_str(subject);
        }
    }
    message
}

/// Refuse a history rewrite while another operation already owns the tree.
async fn ensure_no_operation_in_progress(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<(), AppError> {
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    if let Some(kind) = detect_operation(&git_dir) {
        return Err(AppError::conflict(format!(
            "A {} is in progress. Continue or abort it before starting another operation.",
            kind.label()
        )));
    }
    Ok(())
}

/// Refuse a history rewrite on a dirty tree: git would either reject it or
/// carry unrelated edits through the rewrite, and the UI cannot offer a
/// per-file choice from here.
async fn ensure_clean_worktree(
    runner: &GitRunner,
    repo_path: &Path,
    action: &str,
) -> Result<(), AppError> {
    if working_tree_dirty(runner, repo_path).await? {
        return Err(AppError::dirty(format!(
            "Working tree has uncommitted changes. Commit or stash them before {action}."
        )));
    }
    Ok(())
}

/// The checked-out branch, or a clear error for a detached HEAD.
async fn require_current_branch(runner: &GitRunner, repo_path: &Path) -> Result<String, AppError> {
    current_branch_name(runner, repo_path)
        .await?
        .ok_or_else(|| {
            AppError::new(
                "DetachedHead",
                "HEAD is detached. Check out a branch before rewriting history.",
            )
        })
}

/// A branch name must resolve to a commit before it is handed to git.
async fn ensure_branch_exists(
    runner: &GitRunner,
    repo_path: &Path,
    branch: &str,
) -> Result<(), AppError> {
    let spec = format!("{branch}^{{commit}}");
    let out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "--quiet", &spec])
        .await?;
    if !out.success() {
        return Err(AppError::not_found(format!(
            "Branch '{branch}' no longer exists. Refresh the branch list and try again."
        )));
    }
    Ok(())
}

/// Paths still carrying unmerged index entries.
async fn unmerged_paths_in(runner: &GitRunner, repo_path: &Path) -> Result<Vec<String>, AppError> {
    let out = runner
        .run_read(repo_path, &["ls-files", "-u", "-z"])
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(crate::git::status::parse_unmerged_ls_files(&out.stdout))
}

fn conflict_paths_message(reason: &str, paths: &[String]) -> String {
    let mut message = reason.to_string();
    if !paths.is_empty() {
        message.push_str("\n\nFiles with conflicts:");
        for path in paths {
            message.push_str("\n  ");
            message.push_str(path);
        }
    }
    message
}

/// Whether the current branch tracks an upstream that has commits it does not
/// contain, which is exactly when `git push` is rejected and a force push is
/// required after a rewrite.
pub async fn push_requires_force(runner: &GitRunner, repo_path: &Path) -> Result<bool, AppError> {
    let upstream = runner
        .run_read(
            repo_path,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
        )
        .await?;
    if !upstream.success() {
        return Ok(false);
    }
    let behind = runner
        .run_read(repo_path, &["rev-list", "--count", "HEAD..@{u}"])
        .await?;
    if !behind.success() {
        return Ok(false);
    }
    Ok(behind.stdout_string().trim().parse::<u32>().unwrap_or(0) > 0)
}

/// Replay the current branch's commits on top of `target`.
///
/// This rewrites history, so it is refused while another operation runs, on a
/// dirty tree, and onto itself. A paused rebase (normally a conflict) is
/// reported through [`RebaseOutcome::conflicted`] instead of an error: the
/// tree is left exactly as the command line would leave it, and the existing
/// continue/abort helpers finish or abandon it.
pub async fn rebase_onto(
    runner: &GitRunner,
    repo_path: &Path,
    target: &str,
) -> Result<RebaseOutcome, AppError> {
    let target = target.trim();
    if target.is_empty() {
        return Err(AppError::new("Validation", "Pick a branch to rebase onto."));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_operation_in_progress(runner, repo_path).await?;
    let current = require_current_branch(runner, repo_path).await?;
    if current == target {
        return Err(AppError::new(
            "Validation",
            format!("Cannot rebase '{current}' onto itself. Pick another branch."),
        ));
    }
    ensure_branch_exists(runner, repo_path, target).await?;
    ensure_clean_worktree(
        runner,
        repo_path,
        &format!("rebasing '{current}' onto '{target}'"),
    )
    .await?;

    let out = runner
        .run_env(
            Some(repo_path),
            &["rebase", target],
            120,
            true,
            &[("GIT_EDITOR", "true")],
        )
        .await?;

    if out.success() {
        let force_push_required = push_requires_force(runner, repo_path)
            .await
            .unwrap_or(false);
        return Ok(RebaseOutcome {
            conflicted: false,
            force_push_required,
        });
    }

    // A rebase that stopped leaves its operation directory behind; anything
    // else is a plain failure (bad target, hooks, permissions) and is surfaced.
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    if detect_operation(&git_dir) == Some(OperationKind::Rebase) {
        return Ok(RebaseOutcome {
            conflicted: true,
            force_push_required: false,
        });
    }
    Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr))
}

/// Read what a squash merge would fold and the message it would commit, so the
/// confirmation can show the real prepared message before anything runs.
pub async fn prepare_squash_merge(
    runner: &GitRunner,
    repo_path: &Path,
    branch: &str,
) -> Result<SquashMergePlan, AppError> {
    let branch = branch.trim();
    if branch.is_empty() {
        return Err(AppError::new(
            "Validation",
            "Pick a branch to squash merge.",
        ));
    }
    let current = require_current_branch(runner, repo_path).await?;
    if current == branch {
        return Err(AppError::new(
            "Validation",
            format!("Cannot squash merge '{current}' into itself."),
        ));
    }
    ensure_branch_exists(runner, repo_path, branch).await?;

    let range = format!("{current}..{branch}");
    let out = runner
        .run_read(repo_path, &["log", "--format=%s", &range])
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    let subjects: Vec<String> = out
        .stdout_string()
        .lines()
        .map(str::trim)
        .filter(|subject| !subject.is_empty())
        .map(str::to_string)
        .collect();
    if subjects.is_empty() {
        return Err(AppError::new(
            "Validation",
            format!("Nothing to squash: '{branch}' has no commits that '{current}' does not already have."),
        ));
    }

    Ok(SquashMergePlan {
        message: squash_merge_message(branch, &current, &subjects),
        branch: branch.to_string(),
        current,
        commit_count: subjects.len() as u32,
    })
}

/// Squash every change of `branch` into one staged change on the current
/// branch, then commit it with `message`.
///
/// Conflicts leave the index unmerged (like the command line) and return
/// [`SquashMergeOutcome::conflicted`]; the caller resolves and then continues
/// with [`squash_merge_continue`] or aborts with [`squash_merge_abort`].
pub async fn squash_merge(
    runner: &GitRunner,
    repo_path: &Path,
    branch: &str,
    message: &str,
) -> Result<SquashMergeOutcome, AppError> {
    let branch = branch.trim();
    if message.trim().is_empty() {
        return Err(AppError::new(
            "Validation",
            "The squashed commit needs a message.",
        ));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_operation_in_progress(runner, repo_path).await?;
    let current = require_current_branch(runner, repo_path).await?;
    if current == branch {
        return Err(AppError::new(
            "Validation",
            format!("Cannot squash merge '{current}' into itself."),
        ));
    }
    ensure_branch_exists(runner, repo_path, branch).await?;
    ensure_clean_worktree(
        runner,
        repo_path,
        &format!("squash merging '{branch}' into '{current}'"),
    )
    .await?;

    let out = runner
        .run_env(
            Some(repo_path),
            &["merge", "--squash", branch],
            120,
            true,
            &[("GIT_EDITOR", "true")],
        )
        .await?;
    if !out.success() {
        // A squash merge records no MERGE_HEAD, so unmerged entries are the
        // only reliable sign that git stopped for conflicts.
        let conflicts = unmerged_paths_in(runner, repo_path).await?;
        if !conflicts.is_empty() {
            return Ok(SquashMergeOutcome { conflicted: true });
        }
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }

    // `Already up to date` exits successfully but stages nothing.
    let staged = runner
        .run_read(repo_path, &["diff", "--cached", "--quiet"])
        .await?;
    if staged.success() {
        return Err(AppError::new(
            "Validation",
            format!("Nothing to squash: '{branch}' changed nothing in '{current}'."),
        ));
    }

    let commit = runner
        .run_env(
            Some(repo_path),
            &["commit", "-m", message],
            60,
            true,
            &[("GIT_EDITOR", "true")],
        )
        .await?;
    if !commit.success() {
        return Err(AppError::other(format!(
            "Squash commit failed: {}. The squashed changes are still staged; commit them or discard them.",
            commit.stderr.trim()
        ))
        .with_stderr(commit.stderr));
    }

    Ok(SquashMergeOutcome { conflicted: false })
}

/// Commit a resolved squash merge. Refuses while unmerged paths remain (the
/// message lists them) and while a different operation owns the tree.
pub async fn squash_merge_continue(
    runner: &GitRunner,
    repo_path: &Path,
    message: &str,
) -> Result<(), AppError> {
    if message.trim().is_empty() {
        return Err(AppError::new(
            "Validation",
            "The squashed commit needs a message.",
        ));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
        if let Some(kind) = detect_operation(&git_dir) {
            return Err(AppError::conflict(format!(
                "A {} is in progress. Use the operation's own Continue instead.",
                kind.label()
            )));
        }
    }

    let conflicts = unmerged_paths_in(runner, repo_path).await?;
    if !conflicts.is_empty() {
        return Err(AppError::conflict(conflict_paths_message(
            "Resolve every conflicted file, then continue the squash merge.",
            &conflicts,
        )));
    }

    let staged = runner
        .run_read(repo_path, &["diff", "--cached", "--quiet"])
        .await?;
    if staged.success() {
        return Err(AppError::other("Nothing is staged to commit."));
    }

    let commit = runner
        .run_env(
            Some(repo_path),
            &["commit", "-m", message],
            60,
            true,
            &[("GIT_EDITOR", "true")],
        )
        .await?;
    if !commit.success() {
        return Err(AppError::other(commit.stderr.trim().to_string()).with_stderr(commit.stderr));
    }
    Ok(())
}

/// Abandon a conflicted squash merge, restoring the index and conflicted files
/// to HEAD. Unrelated local edits are kept (`reset --merge`, not `--hard`).
pub async fn squash_merge_abort(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
        if let Some(kind) = detect_operation(&git_dir) {
            return Err(AppError::conflict(format!(
                "A {} is in progress. Abort it from the operation's own controls.",
                kind.label()
            )));
        }
    }

    let out = runner
        .run_write(repo_path, &["reset", "--merge", "HEAD"], 30)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
        let _ = std::fs::remove_file(git_dir.join("SQUASH_MSG"));
    }
    Ok(())
}

/// Force push the current branch with `--force-with-lease`, which refuses to
/// overwrite a remote that moved since the last fetch.
pub async fn force_push_with_lease(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let branch = require_current_branch(runner, repo_path).await?;
    let upstream = runner
        .run_read(
            repo_path,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
        )
        .await?;
    if !upstream.success() {
        return Err(AppError::new(
            "Validation",
            format!("'{branch}' has no upstream, so there is nothing to force push to. Publish it first."),
        ));
    }

    let out = runner
        .run_write(
            repo_path,
            &["push", "--force-with-lease", "origin", &branch],
            120,
        )
        .await?;
    if !out.success() {
        let stderr = out.stderr.clone();
        if stderr.contains("stale info") || stderr.contains("[rejected]") {
            return Err(AppError::other(
                "The remote branch moved since the last fetch, so the force push was refused. Fetch, review the remote branch, then try again.",
            )
            .with_stderr(stderr));
        }
        return Err(AppError::other(stderr.trim().to_string()).with_stderr(stderr));
    }
    Ok(())
}

pub async fn sync_fetch(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let out = runner
        .run_write(repo_path, &["fetch", "--prune"], 120)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// How a pull reconciles a branch that has diverged from its upstream.
///
/// `--ff-only` is the default because it can never rewrite or merge local
/// commits behind the user's back, which matters when another agent may be
/// committing in the same work tree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PullStrategy {
    /// Refuse the pull when the branches diverged.
    #[default]
    FastForward,
    /// `--no-rebase`: merge the upstream branch into the local one.
    Merge,
    /// `--rebase`: replay local commits on top of the upstream branch.
    Rebase,
}

impl PullStrategy {
    /// The `git pull` argument that selects this strategy.
    pub fn flag(self) -> &'static str {
        match self {
            Self::FastForward => "--ff-only",
            Self::Merge => "--no-rebase",
            Self::Rebase => "--rebase",
        }
    }

    /// The complete `git pull` invocation for this strategy.
    ///
    /// A merge pull can create a merge commit, and git would open an editor
    /// for its message when `GIT_MERGE_AUTOEDIT` is set (or when a terminal is
    /// attached). `--no-edit` keeps the background job from blocking on that
    /// editor; fast-forward and rebase pulls are unchanged.
    pub fn pull_args(self) -> &'static [&'static str] {
        match self {
            Self::FastForward => &["pull", "--ff-only"],
            Self::Merge => &["pull", "--no-rebase", "--no-edit"],
            Self::Rebase => &["pull", "--rebase"],
        }
    }
}

pub async fn sync_pull(
    runner: &GitRunner,
    repo_path: &Path,
    target_branch: Option<&str>,
    strategy: PullStrategy,
) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let head_out = runner
        .run_read(repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await?;
    let current_branch = head_out.stdout_string().trim().to_string();

    if let Some(tb) = target_branch {
        if current_branch != tb {
            return Err(AppError::other(format!(
                "Cannot pull inactive branch '{}' (current checked-out branch is '{}'). Checkout branch first.",
                tb, current_branch
            )));
        }
    }

    let out = runner
        .run_write(repo_path, strategy.pull_args(), 120)
        .await?;
    if !out.success() {
        let stderr = out.stderr.clone();
        let cleaned = crate::error::strip_ansi(&stderr);
        let message = cleaned.trim();
        // A dirty tree blocks every pull strategy before any fetch/merge.
        if is_dirty_failure(message) {
            return Err(AppError::dirty(message.to_string()).with_stderr(stderr));
        }
        // git's wording for the two cases the user can act on. Anything else
        // (auth, network, missing upstream) is passed through untouched.
        if strategy == PullStrategy::FastForward
            && (message.contains("Not possible to fast-forward")
                || message.contains("diverging branches")
                || message.contains("would be overwritten"))
        {
            return Err(AppError::other(
                "This branch has local commits the remote does not, so it cannot be \
                 fast-forwarded. Pick a pull strategy in Settings → Git, or merge/rebase \
                 outside Vantage.",
            )
            .with_stderr(stderr));
        }
        if message.contains("CONFLICT") || message.contains("Automatic merge failed") {
            return Err(AppError::other(
                "The pull stopped on a conflict. Resolve the conflicted files, then abort or \
                 finish the operation before pulling again.",
            )
            .with_stderr(stderr));
        }
        if let Some(error) = crate::git::lfs::classify_lfs_error(&stderr) {
            return Err(error);
        }
        return Err(AppError::other(message.to_string()).with_stderr(stderr));
    }
    Ok(())
}

/// Whether the checked-out branch tracks a remote branch.
///
/// A branch with no upstream has to be published with `--set-upstream` the
/// first time it is pushed.
pub async fn has_upstream(runner: &GitRunner, repo_path: &Path) -> Result<bool, AppError> {
    let out = runner
        .run_read(
            repo_path,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
        )
        .await?;
    Ok(out.success() && !out.stdout_string().trim().is_empty())
}

pub async fn sync_push(
    runner: &GitRunner,
    repo_path: &Path,
    publish: bool,
    target_branch: Option<&str>,
) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let head_out = runner
        .run_read(repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await?;
    let current_branch = head_out.stdout_string().trim().to_string();

    // Detached HEAD has no branch to publish. Never run `push -u origin HEAD`:
    // it would either fail or create a remote branch literally named HEAD.
    if current_branch.is_empty() || current_branch == "HEAD" {
        return Err(AppError::new(
            "DetachedHead",
            "HEAD is detached, so there is no branch to push. Check out a branch first.",
        ));
    }

    if let Some(tb) = target_branch {
        if current_branch != tb {
            return Err(AppError::other(format!(
                "Cannot push inactive branch '{}' (current checked-out branch is '{}'). Checkout branch first.",
                tb, current_branch
            )));
        }
    }

    let mut args = vec!["push"];
    if publish {
        args.push("-u");
        args.push("origin");
        args.push(&current_branch);
    }

    let out = runner.run_write(repo_path, &args, 120).await?;
    if !out.success() {
        if let Some(error) = crate::git::lfs::classify_lfs_error(&out.stderr) {
            return Err(error);
        }
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

pub async fn get_remote_url(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Option<String>, AppError> {
    let out = runner
        .run_read(repo_path, &["config", "--get", "remote.origin.url"])
        .await?;
    if out.success() {
        let url = out.stdout_string().trim().to_string();
        if !url.is_empty() {
            return Ok(Some(url));
        }
    }
    Ok(None)
}

/// Point the primary remote (`origin`) at `url`, adding it when the
/// repository has no `origin` yet.
///
/// The URL is validated here rather than trusted to git: an empty value or
/// one that starts with `-` would either erase the remote or be read as an
/// option by the next git command.
pub async fn set_remote_url(
    runner: &GitRunner,
    repo_path: &Path,
    url: &str,
) -> Result<(), AppError> {
    let url = url.trim();
    if url.is_empty() {
        return Err(AppError::new("Validation", "Remote URL cannot be empty."));
    }
    if url.starts_with('-') {
        return Err(AppError::new(
            "Validation",
            "Remote URL cannot start with '-'.",
        ));
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AppError::new(
            "Validation",
            "Remote URL cannot contain spaces or control characters.",
        ));
    }

    let args: Vec<&str> = if get_remote_url(runner, repo_path).await?.is_some() {
        vec!["remote", "set-url", "origin", url]
    } else {
        vec!["remote", "add", "origin", url]
    };
    let out = runner.run_write(repo_path, &args, 20).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

pub async fn is_commit_on_remote(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
) -> Result<bool, AppError> {
    let out = runner
        .run_read(repo_path, &["branch", "-r", "--contains", sha])
        .await?;
    if out.success() {
        let text = out.stdout_string();
        return Ok(!text.trim().is_empty());
    }
    Ok(false)
}

/// Whether `rev` still resolves to a commit in this repository.
///
/// Commit actions capture a SHA when their menu opens; history can be
/// rewritten before the user confirms, so the SHA is re-checked before it is
/// used as a start point or checkout target.
pub async fn commit_exists(
    runner: &GitRunner,
    repo_path: &Path,
    rev: &str,
) -> Result<bool, AppError> {
    let rev = rev.trim();
    if rev.is_empty() {
        return Ok(false);
    }
    let spec = format!("{rev}^{{commit}}");
    let out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "--quiet", &spec])
        .await?;
    Ok(out.success() && !out.stdout_string().trim().is_empty())
}

// ---------------- Branch create / rename / delete ----------------

/// Validate a branch name using git's own refname rules
/// (`git check-ref-format --branch`). Returns the original git error text on
/// failure so the UI never has to guess why a name was rejected.
pub async fn validate_branch_name(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
) -> Result<(), AppError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::new("Validation", "Branch name cannot be empty."));
    }

    let out = runner
        .run_read(repo_path, &["check-ref-format", "--branch", trimmed])
        .await?;

    if !out.success() {
        let detail = out.stderr.trim();
        let message = if detail.is_empty() {
            format!("'{}' is not a valid branch name.", trimmed)
        } else {
            detail.to_string()
        };
        return Err(AppError::new("Validation", message).with_stderr(out.stderr));
    }
    Ok(())
}

/// Resolve the currently checked-out branch, or `None` on a detached HEAD.
async fn current_branch_name(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Option<String>, AppError> {
    let out = runner
        .run_read(repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await?;
    let name = out.stdout_string().trim().to_string();
    if name.is_empty() || name == "HEAD" {
        Ok(None)
    } else {
        Ok(Some(name))
    }
}

/// True when the working tree has staged, unstaged or untracked changes.
async fn working_tree_dirty(runner: &GitRunner, repo_path: &Path) -> Result<bool, AppError> {
    let out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    Ok(!out.stdout.is_empty())
}

/// Create a branch at `start_point` (defaults to HEAD). When `checkout` is set
/// the branch is checked out immediately, but only if the working tree is
/// clean — a dirty tree is refused with an actionable message rather than
/// silently leaving the repo in a half-switched state.
pub async fn create_branch(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
    start_point: Option<&str>,
    checkout: bool,
) -> Result<(), AppError> {
    let branch = name.trim();
    validate_branch_name(runner, repo_path, branch).await?;
    let start = start_point.map(|s| s.trim()).filter(|s| !s.is_empty());

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if checkout && working_tree_dirty(runner, repo_path).await? {
        return Err(AppError::dirty(format!(
            "Working tree has uncommitted changes. Commit or discard them before creating and checking out '{}'.",
            branch
        )));
    }

    let mut args = vec!["branch", branch];
    if let Some(s) = start {
        args.push(s);
    }

    let out = runner.run_write(repo_path, &args, 20).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }

    if checkout {
        let out = runner
            .run_write(repo_path, &["checkout", branch], 20)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
        }
    }

    Ok(())
}

/// Create `name` at `start_point` and optionally check it out, dealing with
/// uncommitted changes the same way [`checkout_target`] does.
///
/// On any failure the newly created branch is removed again and a parked stash
/// is restored, so a refused switch leaves the repository exactly as it was.
#[allow(clippy::too_many_arguments)]
pub async fn create_branch_with_changes(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
    start_point: Option<&str>,
    checkout: bool,
    dirty_action: DirtyAction,
    stash_message: Option<&str>,
    include_untracked: bool,
) -> Result<CheckoutResult, AppError> {
    let branch = name.trim();
    validate_branch_name(runner, repo_path, branch).await?;
    let start = start_point.map(|s| s.trim()).filter(|s| !s.is_empty());

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if !checkout {
        create_branch_ref_locked(runner, repo_path, branch, start).await?;
        return Ok(CheckoutResult {
            stash: None,
            carried_changes: false,
        });
    }

    let dirty = working_tree_dirty(runner, repo_path).await?;
    if dirty && dirty_action == DirtyAction::Bring {
        create_branch_ref_locked(runner, repo_path, branch, start).await?;
        match checkout_locked(runner, repo_path, branch).await {
            Ok(()) => {
                return Ok(CheckoutResult {
                    stash: None,
                    carried_changes: true,
                })
            }
            Err(err) => {
                // The branch pointer was created by this call; remove it so a
                // refused switch does not leave an empty branch behind.
                let _ = runner
                    .run_write(repo_path, &["branch", "-D", branch], 20)
                    .await;
                return Err(err);
            }
        }
    }

    let push = if dirty {
        Some(
            stash_for_switch(
                runner,
                repo_path,
                dirty_action,
                stash_message,
                include_untracked,
            )
            .await?,
        )
    } else {
        None
    };
    let stashed = push.as_ref().is_some_and(|push| push.stashed);

    if let Err(err) = create_branch_ref_locked(runner, repo_path, branch, start).await {
        if stashed {
            let _ = stash_pop_locked(runner, repo_path, 0).await;
        }
        return Err(err);
    }
    match checkout_locked(runner, repo_path, branch).await {
        Ok(()) => Ok(CheckoutResult {
            stash: push.and_then(|push| push.entry),
            carried_changes: false,
        }),
        Err(err) => {
            let _ = runner
                .run_write(repo_path, &["branch", "-D", branch], 20)
                .await;
            if stashed {
                let _ = stash_pop_locked(runner, repo_path, 0).await;
            }
            Err(err)
        }
    }
}

async fn create_branch_ref_locked(
    runner: &GitRunner,
    repo_path: &Path,
    branch: &str,
    start: Option<&str>,
) -> Result<(), AppError> {
    let mut args = vec!["branch", branch];
    if let Some(start) = start {
        args.push(start);
    }
    let out = runner.run_write(repo_path, &args, 20).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    Ok(())
}

/// Rename `from` (defaults to the current branch) to `to` via `git branch -m`.
pub async fn rename_branch(
    runner: &GitRunner,
    repo_path: &Path,
    from: Option<&str>,
    to: &str,
) -> Result<(), AppError> {
    let new_name = to.trim();
    validate_branch_name(runner, repo_path, new_name).await?;

    let old = from.map(|s| s.trim()).filter(|s| !s.is_empty());

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let mut args = vec!["branch", "-m"];
    if let Some(o) = old {
        args.push(o);
    }
    args.push(new_name);

    let out = runner.run_write(repo_path, &args, 20).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    Ok(())
}

/// What a branch delete did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchDeleteOutcome {
    Deleted,
    /// `git branch -d` refused because the branch has commits that are not
    /// merged into HEAD or its upstream. The branch is untouched; callers must
    /// ask for an explicit second confirmation before retrying with `force`.
    NotMerged,
}

/// Whether git refused `branch -d` because the branch is not fully merged.
fn branch_delete_refused_as_unmerged(stderr: &str) -> bool {
    stderr.to_ascii_lowercase().contains("not fully merged")
}

/// Delete a branch. `force` maps to `-D` (loses unmerged commits) and is the
/// caller's responsibility to gate behind an explicit confirmation. Deleting
/// the currently checked-out branch is always refused.
///
/// A normal call first runs `git branch -d`. When git refuses because the
/// branch has unmerged commits this returns [`BranchDeleteOutcome::NotMerged`]
/// instead of an error, so the UI can explain the consequence and require a
/// second confirmation before trying again with `force`.
pub async fn delete_branch(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
    force: bool,
) -> Result<BranchDeleteOutcome, AppError> {
    let branch = name.trim();
    if branch.is_empty() {
        return Err(AppError::new("Validation", "Branch name cannot be empty."));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if let Some(current) = current_branch_name(runner, repo_path).await? {
        if current == branch {
            return Err(AppError::new(
                "Validation",
                format!(
                    "Cannot delete '{}' because it is the currently checked-out branch. Switch to another branch first.",
                    branch
                ),
            ));
        }
    }

    let flag = if force { "-D" } else { "-d" };
    let out = runner
        .run_write(repo_path, &["branch", flag, branch], 20)
        .await?;
    if out.success() {
        return Ok(BranchDeleteOutcome::Deleted);
    }

    // Git's wording is stable but localised builds can vary it, so confirm
    // with the same merge precondition `-d` uses before offering `-D`.
    if !force
        && branch_delete_refused_as_unmerged(&out.stderr)
        && !is_branch_merged(runner, repo_path, branch).await?
    {
        return Ok(BranchDeleteOutcome::NotMerged);
    }

    Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr))
}

/// Whether `name` is already merged into HEAD or into its own upstream, which
/// is the precondition `git branch -d` uses. Lets the delete dialog explain
/// the consequence *before* the user commits to a destructive action.
pub async fn is_branch_merged(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
) -> Result<bool, AppError> {
    let branch = name.trim();
    if branch.is_empty() {
        return Err(AppError::new("Validation", "Branch name cannot be empty."));
    }

    let head_check = runner
        .run_read(repo_path, &["merge-base", "--is-ancestor", branch, "HEAD"])
        .await?;
    if head_check.success() {
        return Ok(true);
    }

    let upstream_spec = format!("{}@{{upstream}}", branch);
    let upstream_out = runner
        .run_read(
            repo_path,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                &upstream_spec,
            ],
        )
        .await;
    if let Ok(out) = upstream_out {
        if out.success() {
            let upstream = out.stdout_string().trim().to_string();
            if !upstream.is_empty() {
                let merged = runner
                    .run_read(
                        repo_path,
                        &["merge-base", "--is-ancestor", branch, &upstream],
                    )
                    .await?;
                if merged.success() {
                    return Ok(true);
                }
            }
        }
    }

    Ok(false)
}

// ---------------- Tags (ALPH-157) ----------------

fn parse_tag_line(line: &str) -> Option<TagInfo> {
    if line.trim().is_empty() {
        return None;
    }
    let parts: Vec<&str> = line.split('\x1f').collect();
    if parts.len() < 4 {
        return None;
    }

    let name = parts[0].trim().to_string();
    if name.is_empty() {
        return None;
    }

    let object_type = parts[1].trim();
    let object_name = parts[2].trim();
    let peeled = parts.get(3).map(|s| s.trim()).unwrap_or("");
    let annotated = object_type == "tag";

    // Annotated tags have a distinct tag object; list the commit/tree it peels to.
    let target = if annotated && !peeled.is_empty() {
        peeled.to_string()
    } else {
        object_name.to_string()
    };

    let date = parts
        .get(4)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    // `%(contents:subject)` falls back to the target commit subject for
    // lightweight tags, which is misleading — only surface it for annotated tags.
    let message = if annotated {
        parts
            .get(5)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    Some(TagInfo {
        name,
        target,
        annotated,
        message,
        date,
    })
}

/// List all local tags with their peeled target SHA and annotation metadata.
pub async fn list_tags(runner: &GitRunner, repo_path: &Path) -> Result<Vec<TagInfo>, AppError> {
    let format_arg = format!("--format={}", TAG_FORMAT);
    let out = runner
        .run_read(repo_path, &["for-each-ref", &format_arg, "refs/tags"])
        .await?;

    if !out.success() {
        return Err(AppError::other(out.stderr));
    }

    Ok(out
        .stdout_string()
        .lines()
        .filter_map(parse_tag_line)
        .collect())
}

/// Validate a user-supplied tag name.
///
/// Structural guards catch what `git check-ref-format` cannot (a leading `-`
/// would otherwise be swallowed as an option), then the name is validated as
/// the full ref `refs/tags/<name>` using git's own rules.
pub async fn validate_tag_name(runner: &GitRunner, name: &str) -> Result<(), AppError> {
    if name.trim().is_empty() {
        return Err(AppError::new("Validation", "Tag name cannot be empty."));
    }
    if name != name.trim() {
        return Err(AppError::new(
            "Validation",
            "Tag name cannot start or end with whitespace.",
        ));
    }
    if name.starts_with('-') {
        return Err(AppError::new(
            "Validation",
            "Tag name cannot start with '-'.",
        ));
    }
    if name.contains(char::is_whitespace) {
        return Err(AppError::new(
            "Validation",
            "Tag name cannot contain whitespace.",
        ));
    }
    if name.chars().any(|c| c.is_control()) {
        return Err(AppError::new(
            "Validation",
            "Tag name cannot contain control characters.",
        ));
    }

    let full_ref = format!("refs/tags/{}", name);
    let out = runner
        .run(None, &["check-ref-format", &full_ref], 5, false)
        .await?;
    if !out.success() {
        return Err(AppError::new(
            "Validation",
            format!("'{}' is not a valid git tag name.", name),
        ));
    }
    Ok(())
}

async fn tag_exists(runner: &GitRunner, repo_path: &Path, name: &str) -> Result<bool, AppError> {
    let full_ref = format!("refs/tags/{}", name);
    let out = runner
        .run_read(repo_path, &["show-ref", "--verify", "--quiet", &full_ref])
        .await?;
    Ok(out.success())
}

/// Create a lightweight or annotated tag at `target` (a SHA, ref, or branch).
///
/// Annotated tags always pass an explicit `-m` message so no editor is opened;
/// an empty message is rejected. A pre-existing tag name is a clear error.
pub async fn create_tag(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
    target: Option<&str>,
    annotated: bool,
    message: Option<&str>,
) -> Result<(), AppError> {
    validate_tag_name(runner, name).await?;

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if tag_exists(runner, repo_path, name).await? {
        return Err(AppError::new(
            "Validation",
            format!("A tag named '{}' already exists.", name),
        ));
    }

    let target = target
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("HEAD");

    let message_owned;
    let args: Vec<&str> = if annotated {
        let msg = message.map(|m| m.trim()).unwrap_or("");
        if msg.is_empty() {
            return Err(AppError::new(
                "Validation",
                "Annotated tags require a message.",
            ));
        }
        message_owned = msg.to_string();
        vec!["tag", "-a", "-m", &message_owned, name, target]
    } else {
        vec!["tag", name, target]
    };

    let out = runner.run_write(repo_path, &args, 20).await?;
    if !out.success() {
        // Race: the tag may have been created between our check and the call.
        if out.stderr.contains("already exists") {
            return Err(AppError::new(
                "Validation",
                format!("A tag named '{}' already exists.", name),
            ));
        }
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// Push a single existing tag to `origin`. Uses a fully-qualified refspec so a
/// branch of the same name can never be pushed by accident.
pub async fn push_tag(runner: &GitRunner, repo_path: &Path, name: &str) -> Result<(), AppError> {
    validate_tag_name(runner, name).await?;

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let refspec = format!("refs/tags/{}:refs/tags/{}", name, name);
    let out = runner
        .run_write(repo_path, &["push", "origin", &refspec], 120)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// Explicitly push every local tag to `origin` (`git push origin --tags`).
/// Kept separate from branch pushes on purpose (see `sync_push`).
pub async fn push_all_tags(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let out = runner
        .run_write(repo_path, &["push", "origin", "--tags"], 120)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// What a tag delete did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagDeleteOutcome {
    Deleted,
    /// The tag is also on `origin`, so deleting only the local ref would leave
    /// the remote one behind. Nothing was deleted; callers must ask for an
    /// explicit second confirmation before retrying with `force`.
    ExistsOnRemote,
}

/// Delete a local tag.
///
/// `force` deletes the local ref even when `origin` still has the tag; it is
/// the caller's responsibility to gate that behind an explicit confirmation
/// that says the remote tag stays. A normal call checks `origin` first (when
/// it exists) so the user is not left with a local tag gone and a remote one
/// silently still there. A failed `ls-remote` (e.g. offline) is returned as an
/// error rather than guessed around; a deliberate retry can use `force`.
pub async fn delete_tag(
    runner: &GitRunner,
    repo_path: &Path,
    name: &str,
    force: bool,
) -> Result<TagDeleteOutcome, AppError> {
    validate_tag_name(runner, name).await?;

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    if !tag_exists(runner, repo_path, name).await? {
        return Err(AppError::new(
            "Validation",
            format!("Tag '{}' no longer exists.", name),
        ));
    }

    if !force {
        let origin = runner
            .run_read(repo_path, &["remote", "get-url", "origin"])
            .await?;
        let has_origin = origin.success() && !origin.stdout_string().trim().is_empty();
        if has_origin {
            let refspec = format!("refs/tags/{}", name);
            let remote = runner
                .run_read(repo_path, &["ls-remote", "--tags", "origin", &refspec])
                .await?;
            if !remote.success() {
                return Err(
                    AppError::other(remote.stderr.trim().to_string()).with_stderr(remote.stderr)
                );
            }
            if !remote.stdout_string().trim().is_empty() {
                return Ok(TagDeleteOutcome::ExistsOnRemote);
            }
        }
    }

    let out = runner
        .run_write(repo_path, &["tag", "-d", name], 20)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    Ok(TagDeleteOutcome::Deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn pull_strategy_maps_to_git_flags() {
        assert_eq!(PullStrategy::default(), PullStrategy::FastForward);
        assert_eq!(PullStrategy::FastForward.flag(), "--ff-only");
        assert_eq!(PullStrategy::Merge.flag(), "--no-rebase");
        assert_eq!(PullStrategy::Rebase.flag(), "--rebase");
    }

    #[test]
    fn merge_pull_never_waits_for_an_editor() {
        assert_eq!(
            PullStrategy::Merge.pull_args(),
            ["pull", "--no-rebase", "--no-edit"],
            "a merge pull must not open an editor for its merge commit"
        );
        // The strategies that cannot create a merge commit keep their exact
        // previous invocation.
        assert_eq!(PullStrategy::FastForward.pull_args(), ["pull", "--ff-only"]);
        assert_eq!(PullStrategy::Rebase.pull_args(), ["pull", "--rebase"]);
    }

    #[test]
    fn unmerged_branch_refusal_is_recognised() {
        assert!(branch_delete_refused_as_unmerged(
            "error: the branch 'feature' is not fully merged"
        ));
        assert!(branch_delete_refused_as_unmerged(
            "error: The branch 'feature' is not fully merged."
        ));
        assert!(!branch_delete_refused_as_unmerged(
            "error: branch 'feature' not found"
        ));
    }

    #[test]
    fn pull_strategy_persists_as_camel_case() {
        // Settings store this verbatim; a rename here would silently reset
        // every saved preference to the default.
        assert_eq!(
            serde_json::to_string(&PullStrategy::FastForward).unwrap(),
            "\"fastForward\""
        );
        assert_eq!(
            serde_json::from_str::<PullStrategy>("\"rebase\"").unwrap(),
            PullStrategy::Rebase
        );
    }

    struct TempTestRepo {
        path: std::path::PathBuf,
        /// Bare repositories added as `origin`, removed with the work tree.
        bare_remotes: Vec<std::path::PathBuf>,
    }

    impl TempTestRepo {
        async fn new(runner: &GitRunner) -> Self {
            let path =
                std::env::temp_dir().join(format!("vantage_tag_test_{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();

            runner.run_write(&path, &["init"], 10).await.unwrap();
            runner
                .run_write(&path, &["config", "user.name", "Vantage Test"], 10)
                .await
                .unwrap();
            runner
                .run_write(&path, &["config", "user.email", "vantage@test.local"], 10)
                .await
                .unwrap();
            runner
                .run_write(&path, &["config", "commit.gpgsign", "false"], 10)
                .await
                .unwrap();

            Self {
                path,
                bare_remotes: Vec::new(),
            }
        }

        /// Add a bare local repository as `origin`, so push/delete tests run
        /// against real git refs without touching the network.
        async fn bare_origin(&mut self, runner: &GitRunner) -> std::path::PathBuf {
            let remote =
                std::env::temp_dir().join(format!("vantage_tag_remote_{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&remote).unwrap();
            runner
                .run_write(&remote, &["init", "--bare"], 10)
                .await
                .unwrap();
            runner
                .run_write(
                    &self.path,
                    &["remote", "add", "origin", remote.to_str().unwrap()],
                    10,
                )
                .await
                .unwrap();
            self.bare_remotes.push(remote.clone());
            remote
        }

        async fn commit(
            &self,
            runner: &GitRunner,
            file: &str,
            contents: &str,
            msg: &str,
        ) -> String {
            fs::write(self.path.join(file), contents).unwrap();
            runner
                .run_write(&self.path, &["add", file], 10)
                .await
                .unwrap();
            runner
                .run_write(&self.path, &["commit", "-m", msg], 10)
                .await
                .unwrap();
            runner
                .run_read(&self.path, &["rev-parse", "HEAD"])
                .await
                .unwrap()
                .stdout_string()
                .trim()
                .to_string()
        }
    }

    impl Drop for TempTestRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
            for remote in &self.bare_remotes {
                let _ = fs::remove_dir_all(remote);
            }
        }
    }

    #[test]
    fn parse_tag_line_lightweight_uses_object_sha() {
        let line = "v1.0\x1fcommit\x1fabc123\x1f\x1f2020-01-01T00:00:00+00:00\x1ffirst commit";
        let tag = parse_tag_line(line).expect("line should parse");
        assert_eq!(tag.name, "v1.0");
        assert!(!tag.annotated);
        assert_eq!(tag.target, "abc123");
        assert_eq!(tag.message, None, "lightweight tags carry no message");
        assert_eq!(tag.date.as_deref(), Some("2020-01-01T00:00:00+00:00"));
    }

    #[test]
    fn parse_tag_line_annotated_peels_target_and_keeps_message() {
        let line = "v2.0\x1ftag\x1ftagobjectsha\x1fcommitobjectsha\x1f2020-01-02T00:00:00+00:00\x1fRelease 2.0";
        let tag = parse_tag_line(line).expect("line should parse");
        assert_eq!(tag.name, "v2.0");
        assert!(tag.annotated);
        assert_eq!(
            tag.target, "commitobjectsha",
            "annotated tags must report the peeled commit, not the tag object"
        );
        assert_eq!(tag.message.as_deref(), Some("Release 2.0"));
    }

    #[test]
    fn parse_tag_line_rejects_malformed_input() {
        assert!(parse_tag_line("").is_none());
        assert!(parse_tag_line("v1.0\x1fcommit").is_none());
        assert!(parse_tag_line("\x1fcommit\x1fsha\x1f\x1f\x1f").is_none());
    }

    #[tokio::test]
    async fn validate_tag_name_accepts_valid_and_rejects_invalid() {
        let runner = GitRunner::new();

        assert!(validate_tag_name(&runner, "v1.0").await.is_ok());
        assert!(validate_tag_name(&runner, "release/v1.0").await.is_ok());

        assert!(validate_tag_name(&runner, "").await.is_err());
        assert!(validate_tag_name(&runner, "   ").await.is_err());
        assert!(validate_tag_name(&runner, "-dash").await.is_err());
        assert!(validate_tag_name(&runner, "has space").await.is_err());
        assert!(validate_tag_name(&runner, " v1.0").await.is_err());
        assert!(validate_tag_name(&runner, "bad..name").await.is_err());
        assert!(validate_tag_name(&runner, "ends.lock").await.is_err());
    }

    #[tokio::test]
    async fn remote_url_is_added_then_replaced_and_validated() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        assert_eq!(get_remote_url(&runner, &repo.path).await.unwrap(), None);

        set_remote_url(&runner, &repo.path, "https://example.com/owner/repo.git")
            .await
            .expect("a missing origin is added");
        assert_eq!(
            get_remote_url(&runner, &repo.path).await.unwrap(),
            Some("https://example.com/owner/repo.git".to_string())
        );

        set_remote_url(&runner, &repo.path, "git@example.com:owner/other.git")
            .await
            .expect("an existing origin is replaced");
        assert_eq!(
            get_remote_url(&runner, &repo.path).await.unwrap(),
            Some("git@example.com:owner/other.git".to_string())
        );

        for bad in ["", "   ", "-dash", "has space"] {
            assert!(
                set_remote_url(&runner, &repo.path, bad).await.is_err(),
                "{bad:?} must be refused"
            );
        }
        assert_eq!(
            get_remote_url(&runner, &repo.path).await.unwrap(),
            Some("git@example.com:owner/other.git".to_string()),
            "a refused URL must leave the existing remote alone"
        );
    }

    #[tokio::test]
    async fn create_and_list_lightweight_and_annotated_tags() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let head = repo
            .commit(&runner, "a.txt", "hello\n", "first commit")
            .await;

        create_tag(&runner, &repo.path, "v1.0", Some(&head), false, None)
            .await
            .expect("lightweight tag should be created");
        create_tag(
            &runner,
            &repo.path,
            "v2.0",
            Some(&head),
            true,
            Some("Release 2.0"),
        )
        .await
        .expect("annotated tag should be created");

        let tags = list_tags(&runner, &repo.path).await.unwrap();
        assert_eq!(tags.len(), 2);

        let light = tags.iter().find(|t| t.name == "v1.0").unwrap();
        assert!(!light.annotated);
        assert_eq!(light.target, head);
        assert_eq!(light.message, None);

        let annotated = tags.iter().find(|t| t.name == "v2.0").unwrap();
        assert!(annotated.annotated);
        assert_eq!(
            annotated.target, head,
            "annotated tag must resolve to the commit SHA"
        );
        assert_eq!(annotated.message.as_deref(), Some("Release 2.0"));
    }

    #[tokio::test]
    async fn create_tag_rejects_duplicate_and_missing_annotated_message() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let head = repo
            .commit(&runner, "a.txt", "hello\n", "first commit")
            .await;

        create_tag(&runner, &repo.path, "v1.0", Some(&head), false, None)
            .await
            .unwrap();

        let duplicate = create_tag(&runner, &repo.path, "v1.0", Some(&head), false, None).await;
        assert!(duplicate.is_err());
        assert_eq!(duplicate.unwrap_err().code, "Validation");

        let no_message =
            create_tag(&runner, &repo.path, "v3.0", Some(&head), true, Some("   ")).await;
        assert!(
            no_message.is_err(),
            "annotated tag without message must fail"
        );

        // The failed annotated attempt must not leave a partial tag behind.
        let tags = list_tags(&runner, &repo.path).await.unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "v1.0");
    }

    #[tokio::test]
    async fn create_tag_targets_commit_not_reachable_from_head() {
        // Tagging an older commit (not the branch tip) must be allowed and the
        // listed target must be that older commit, not HEAD.
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let first = repo.commit(&runner, "a.txt", "one\n", "first").await;
        repo.commit(&runner, "a.txt", "two\n", "second").await;

        create_tag(&runner, &repo.path, "v0.1", Some(&first), false, None)
            .await
            .unwrap();

        let tags = list_tags(&runner, &repo.path).await.unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].target, first);
    }

    #[tokio::test]
    async fn create_tag_defaults_to_head() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let head = repo
            .commit(&runner, "a.txt", "hello\n", "first commit")
            .await;

        create_tag(&runner, &repo.path, "v1.0", None, false, None)
            .await
            .expect("a tag without a target tags HEAD");

        let tags = list_tags(&runner, &repo.path).await.unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].target, head);
    }

    #[tokio::test]
    async fn delete_tag_removes_only_the_named_tag() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "hello\n", "first commit")
            .await;
        create_tag(&runner, &repo.path, "v1.0", None, false, None)
            .await
            .unwrap();
        create_tag(&runner, &repo.path, "v2.0", None, false, None)
            .await
            .unwrap();

        let outcome = delete_tag(&runner, &repo.path, "v1.0", false)
            .await
            .unwrap();
        assert_eq!(outcome, TagDeleteOutcome::Deleted);

        let tags = list_tags(&runner, &repo.path).await.unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].name, "v2.0", "only the named tag is removed");
    }

    #[tokio::test]
    async fn delete_tag_reports_a_missing_tag() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "hello\n", "first commit")
            .await;

        let error = delete_tag(&runner, &repo.path, "nope", false)
            .await
            .expect_err("a missing tag cannot be deleted");
        assert_eq!(error.code, "Validation");
        assert!(error.message.contains("no longer exists"), "{error:?}");
    }

    #[tokio::test]
    async fn delete_tag_refuses_a_tag_present_on_origin_unless_forced() {
        let runner = GitRunner::new();
        let mut repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "hello\n", "first commit")
            .await;
        repo.bare_origin(&runner).await;
        create_tag(&runner, &repo.path, "v1.0", None, false, None)
            .await
            .unwrap();
        push_tag(&runner, &repo.path, "v1.0").await.unwrap();

        // The tag exists on origin: the first attempt deletes nothing and says
        // why, so the UI can ask before leaving the remote ref behind.
        let outcome = delete_tag(&runner, &repo.path, "v1.0", false)
            .await
            .unwrap();
        assert_eq!(outcome, TagDeleteOutcome::ExistsOnRemote);
        assert!(
            list_tags(&runner, &repo.path)
                .await
                .unwrap()
                .iter()
                .any(|tag| tag.name == "v1.0"),
            "a refused delete must keep the local tag"
        );

        let outcome = delete_tag(&runner, &repo.path, "v1.0", true).await.unwrap();
        assert_eq!(outcome, TagDeleteOutcome::Deleted);
        assert!(list_tags(&runner, &repo.path).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn push_tag_pushes_only_that_tag() {
        let runner = GitRunner::new();
        let mut repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "hello\n", "first commit")
            .await;
        repo.bare_origin(&runner).await;
        create_tag(&runner, &repo.path, "v1.0", None, false, None)
            .await
            .unwrap();
        create_tag(&runner, &repo.path, "v2.0", None, false, None)
            .await
            .unwrap();

        push_tag(&runner, &repo.path, "v1.0").await.unwrap();

        let remote = runner
            .run_read(&repo.path, &["ls-remote", "--tags", "origin"])
            .await
            .unwrap()
            .stdout_string();
        assert!(remote.contains("refs/tags/v1.0"), "{remote}");
        assert!(
            !remote.contains("refs/tags/v2.0"),
            "a single push must not carry the other tags: {remote}"
        );
    }

    #[tokio::test]
    async fn push_all_tags_pushes_every_tag() {
        let runner = GitRunner::new();
        let mut repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "hello\n", "first commit")
            .await;
        repo.bare_origin(&runner).await;
        create_tag(&runner, &repo.path, "v1.0", None, false, None)
            .await
            .unwrap();
        create_tag(&runner, &repo.path, "v2.0", None, true, Some("Release 2.0"))
            .await
            .unwrap();

        push_all_tags(&runner, &repo.path).await.unwrap();

        let remote = runner
            .run_read(&repo.path, &["ls-remote", "--tags", "origin"])
            .await
            .unwrap()
            .stdout_string();
        assert!(remote.contains("refs/tags/v1.0"), "{remote}");
        assert!(remote.contains("refs/tags/v2.0"), "{remote}");
    }

    #[tokio::test]
    async fn checkout_branch_switches_head_and_reports_unknown_branches() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "b.txt", "two\n", "second").await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();

        checkout_branch(&runner, &repo.path, "feature")
            .await
            .unwrap();
        let head = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(head.trim(), "feature");
        assert!(repo.path.join("b.txt").exists());

        let err = checkout_branch(&runner, &repo.path, "no-such-branch")
            .await
            .unwrap_err();
        assert!(
            err.message.contains("no-such-branch"),
            "git's own error should surface: {}",
            err.message
        );
    }

    async fn current_branch(runner: &GitRunner, repo: &TempTestRepo) -> String {
        runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string()
    }

    #[tokio::test]
    async fn checkout_leave_parks_changes_on_the_current_branch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = current_branch(&runner, &repo).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "b.txt", "feature\n", "feature edit")
            .await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();
        fs::write(repo.path.join("untracked.txt"), "new\n").unwrap();

        let result = checkout_target(
            &runner,
            &repo.path,
            "feature",
            DirtyAction::Leave,
            None,
            false,
        )
        .await
        .unwrap();

        assert_eq!(current_branch(&runner, &repo).await, "feature");
        let stash = result.stash.expect("leave keeps a stash entry");
        assert!(
            stash.subject.contains(&default),
            "stash note names the branch it was left on: {}",
            stash.subject
        );
        assert!(!repo.path.join("untracked.txt").exists());
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "one\n"
        );
        let stashes = crate::git::stash::list_stashes(&runner, &repo.path)
            .await
            .unwrap();
        assert_eq!(stashes.len(), 1);

        crate::git::stash::stash_pop(&runner, &repo.path, 0)
            .await
            .unwrap();
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "dirty\n"
        );
        assert!(repo.path.join("untracked.txt").exists());
    }

    #[tokio::test]
    async fn checkout_bring_carries_non_conflicting_changes() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "b.txt", "two\n", "second").await;
        let default = current_branch(&runner, &repo).await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "carried\n").unwrap();

        let result = checkout_target(
            &runner,
            &repo.path,
            "feature",
            DirtyAction::Bring,
            None,
            false,
        )
        .await
        .unwrap();
        assert!(result.carried_changes);
        assert!(result.stash.is_none());
        assert_eq!(current_branch(&runner, &repo).await, "feature");
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "carried\n"
        );
    }

    #[tokio::test]
    async fn checkout_bring_refuses_collisions_and_leaves_the_tree_alone() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = current_branch(&runner, &repo).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "a.txt", "feature\n", "conflicting edit")
            .await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();

        let error = checkout_target(
            &runner,
            &repo.path,
            "feature",
            DirtyAction::Bring,
            None,
            false,
        )
        .await
        .expect_err("git must refuse to overwrite conflicting changes");
        assert_eq!(error.code, "Dirty", "{error:?}");
        assert_eq!(current_branch(&runner, &repo).await, default);
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "dirty\n"
        );
        assert!(crate::git::stash::list_stashes(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn checkout_stash_honours_include_untracked() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = current_branch(&runner, &repo).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();
        fs::write(repo.path.join("untracked.txt"), "new\n").unwrap();

        let result = checkout_target(
            &runner,
            &repo.path,
            "feature",
            DirtyAction::Stash,
            None,
            true,
        )
        .await
        .unwrap();
        assert!(result.stash.is_some());
        assert!(!result.carried_changes);
        assert_eq!(current_branch(&runner, &repo).await, "feature");
        assert!(!repo.path.join("untracked.txt").exists());
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "one\n"
        );
        let stashes = crate::git::stash::list_stashes(&runner, &repo.path)
            .await
            .unwrap();
        assert_eq!(stashes.len(), 1);
        crate::git::stash::stash_pop(&runner, &repo.path, 0)
            .await
            .unwrap();
        assert!(repo.path.join("untracked.txt").exists());
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "dirty\n"
        );
    }

    #[tokio::test]
    async fn checkout_failure_restores_the_parked_stash() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();

        let error = checkout_target(
            &runner,
            &repo.path,
            "no-such-branch",
            DirtyAction::Leave,
            None,
            false,
        )
        .await
        .expect_err("unknown branch must fail");
        assert!(error.message.contains("no-such-branch"));
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "dirty\n",
            "the parked change must come back when the switch fails"
        );
        assert!(crate::git::stash::list_stashes(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn create_branch_with_changes_carries_or_parks_dirty_work() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = current_branch(&runner, &repo).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();

        let result = create_branch_with_changes(
            &runner,
            &repo.path,
            "topic",
            Some(&default),
            true,
            DirtyAction::Bring,
            None,
            false,
        )
        .await
        .unwrap();
        assert!(result.carried_changes);
        assert_eq!(current_branch(&runner, &repo).await, "topic");
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "dirty\n"
        );

        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        let result = create_branch_with_changes(
            &runner,
            &repo.path,
            "parked",
            Some(&default),
            true,
            DirtyAction::Leave,
            None,
            false,
        )
        .await
        .unwrap();
        assert!(result.stash.is_some());
        assert_eq!(current_branch(&runner, &repo).await, "parked");
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "one\n"
        );
    }

    #[tokio::test]
    async fn create_branch_with_changes_removes_the_ref_when_checkout_collides() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = current_branch(&runner, &repo).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "a.txt", "feature\n", "conflicting edit")
            .await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();

        let error = create_branch_with_changes(
            &runner,
            &repo.path,
            "copy",
            Some("feature"),
            true,
            DirtyAction::Bring,
            None,
            false,
        )
        .await
        .expect_err("checkout would overwrite dirty a.txt");
        assert_eq!(error.code, "Dirty");
        assert_eq!(current_branch(&runner, &repo).await, default);
        assert!(
            !list_branches(&runner, &repo.path)
                .await
                .unwrap()
                .iter()
                .any(|branch| branch.name == "copy"),
            "a refused create-and-switch must not leave the branch behind"
        );
    }

    #[tokio::test]
    async fn commit_exists_resolves_commits_only() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let first = repo.commit(&runner, "a.txt", "one\n", "first").await;
        let head = repo.commit(&runner, "a.txt", "two\n", "second").await;

        assert!(commit_exists(&runner, &repo.path, &first).await.unwrap());
        assert!(commit_exists(&runner, &repo.path, "HEAD").await.unwrap());
        let short: String = head.chars().take(7).collect();
        assert!(
            commit_exists(&runner, &repo.path, &short).await.unwrap(),
            "an abbreviated SHA resolves like git does"
        );
        assert!(
            !commit_exists(
                &runner,
                &repo.path,
                "0123456789abcdef0123456789abcdef01234567"
            )
            .await
            .unwrap(),
            "a SHA that is not in this repository must not resolve"
        );
        assert!(!commit_exists(&runner, &repo.path, "no-such-ref")
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn create_branch_checks_out_the_requested_start_point() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let first = repo.commit(&runner, "a.txt", "one\n", "first").await;
        repo.commit(&runner, "a.txt", "two\n", "second").await;

        create_branch(&runner, &repo.path, "from-first", Some(&first), true)
            .await
            .expect("a branch from an older commit is created and checked out");

        let head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(head, first);
        let branch = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(branch, "from-first");
    }

    #[tokio::test]
    async fn branch_list_includes_the_tip_commit_date() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["branch", "feature"], 10)
            .await
            .unwrap();

        let branches = list_branches(&runner, &repo.path).await.unwrap();
        let head = branches.iter().find(|b| b.is_head).expect("HEAD branch");
        let feature = branches
            .iter()
            .find(|b| b.name == "feature")
            .expect("feature branch");

        let updated = feature.updated_at.as_deref().expect("branch date");
        assert_eq!(head.updated_at.as_deref(), Some(updated));
        assert!(
            chrono::DateTime::parse_from_rfc3339(updated).is_ok(),
            "branch date must be ISO-8601, got {updated}"
        );
    }

    #[tokio::test]
    async fn delete_branch_removes_a_merged_branch_without_force() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["branch", "feature"], 10)
            .await
            .unwrap();

        assert!(is_branch_merged(&runner, &repo.path, "feature")
            .await
            .unwrap());
        let outcome = delete_branch(&runner, &repo.path, "feature", false)
            .await
            .unwrap();
        assert_eq!(outcome, BranchDeleteOutcome::Deleted);
        assert!(
            !list_branches(&runner, &repo.path)
                .await
                .unwrap()
                .iter()
                .any(|branch| branch.name == "feature"),
            "the merged branch should be gone"
        );
    }

    #[tokio::test]
    async fn delete_branch_offers_force_only_for_unmerged_work() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        repo.commit(&runner, "a.txt", "one\n", "first").await;

        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "b.txt", "two\n", "unmerged work")
            .await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();

        assert!(
            !is_branch_merged(&runner, &repo.path, "feature")
                .await
                .unwrap(),
            "feature carries a commit outside the default branch"
        );

        // The first delete is the normal `-d`: git refuses, the branch is kept
        // and the caller is told why so it can ask again explicitly.
        let outcome = delete_branch(&runner, &repo.path, "feature", false)
            .await
            .unwrap();
        assert_eq!(outcome, BranchDeleteOutcome::NotMerged);
        assert!(
            list_branches(&runner, &repo.path)
                .await
                .unwrap()
                .iter()
                .any(|branch| branch.name == "feature"),
            "a refused delete must not remove the branch"
        );

        // Only the confirmed retry uses `-D`.
        let outcome = delete_branch(&runner, &repo.path, "feature", true)
            .await
            .unwrap();
        assert_eq!(outcome, BranchDeleteOutcome::Deleted);
        assert!(!list_branches(&runner, &repo.path)
            .await
            .unwrap()
            .iter()
            .any(|branch| branch.name == "feature"));
    }

    #[tokio::test]
    async fn sync_push_refuses_a_detached_head() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["checkout", "--detach", "HEAD"], 10)
            .await
            .unwrap();

        let error = sync_push(&runner, &repo.path, true, None)
            .await
            .expect_err("a detached HEAD has no branch to publish");
        assert_eq!(error.code, "DetachedHead");
        assert!(
            error.message.contains("Check out a branch first"),
            "the error must tell the user how to recover: {}",
            error.message
        );
    }

    // ---- guided rebase / squash merge ----

    /// A repository with `main` and `feature` branches. `feature` gets one
    /// commit per entry in `feature_files`, `main` one per entry in
    /// `main_files`, each writing its own file so the first setup has no
    /// conflicts unless a test makes both sides touch the same file.
    async fn two_branch_repo(
        runner: &GitRunner,
        main_files: &[(&str, &str)],
        feature_files: &[(&str, &str)],
    ) -> TempTestRepo {
        let repo = TempTestRepo::new(runner).await;
        repo.commit(runner, "base.txt", "base\n", "base").await;
        // Make sure the initial branch is named `main` regardless of the
        // machine's init.defaultBranch.
        runner
            .run_write(&repo.path, &["checkout", "-q", "-B", "main"], 10)
            .await
            .unwrap();
        for (file, contents) in main_files {
            repo.commit(runner, file, contents, &format!("main: {file}"))
                .await;
        }
        runner
            .run_write(&repo.path, &["checkout", "-q", "-b", "feature"], 10)
            .await
            .unwrap();
        for (file, contents) in feature_files {
            repo.commit(runner, file, contents, &format!("feature: {file}"))
                .await;
        }
        repo
    }

    /// `main` and `feature` both change `shared.txt` from a common base, so
    /// any merge or rebase between them conflicts. Leaves `feature` checked
    /// out.
    async fn conflicted_repo(runner: &GitRunner) -> TempTestRepo {
        let repo = TempTestRepo::new(runner).await;
        repo.commit(runner, "shared.txt", "base\n", "base").await;
        runner
            .run_write(&repo.path, &["checkout", "-q", "-B", "main"], 10)
            .await
            .unwrap();
        repo.commit(runner, "shared.txt", "main\n", "main: shared")
            .await;
        runner
            .run_write(
                &repo.path,
                &["checkout", "-q", "-b", "feature", "HEAD~1"],
                10,
            )
            .await
            .unwrap();
        repo.commit(runner, "shared.txt", "feature\n", "feature: shared")
            .await;
        repo
    }

    async fn head_subject(runner: &GitRunner, repo: &TempTestRepo) -> String {
        runner
            .run_read(&repo.path, &["log", "-1", "--format=%s"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string()
    }

    #[test]
    fn squash_message_names_both_branches_and_lists_subjects() {
        assert_eq!(
            squash_merge_message("feature", "main", &[]),
            "Squash merge feature into main"
        );
        assert_eq!(
            squash_merge_message(
                "feature",
                "main",
                &["feat: one".to_string(), "fix: two".to_string()]
            ),
            "Squash merge feature into main\n\n- feat: one\n- fix: two"
        );
    }

    #[tokio::test]
    async fn prepare_squash_merge_refuses_current_and_merged_branches() {
        let runner = GitRunner::new();
        let repo = two_branch_repo(&runner, &[], &[("f.txt", "f\n")]).await;

        let same = prepare_squash_merge(&runner, &repo.path, "feature").await;
        assert!(same.is_err(), "cannot squash a branch into itself");

        // With feature checked out, main has no commits feature lacks.
        let merged = prepare_squash_merge(&runner, &repo.path, "main").await;
        let error = merged.expect_err("main has nothing feature does not already have");
        assert!(
            error.message.contains("Nothing to squash"),
            "{}",
            error.message
        );

        let missing = prepare_squash_merge(&runner, &repo.path, "no-such-branch").await;
        assert_eq!(missing.unwrap_err().code, "NotFound");
    }

    #[tokio::test]
    async fn squash_merge_folds_the_branch_into_one_commit() {
        let runner = GitRunner::new();
        let repo =
            two_branch_repo(&runner, &[], &[("one.txt", "one\n"), ("two.txt", "two\n")]).await;
        runner
            .run_write(&repo.path, &["checkout", "-q", "main"], 10)
            .await
            .unwrap();

        let plan = prepare_squash_merge(&runner, &repo.path, "feature")
            .await
            .expect("feature has two commits to squash");
        assert_eq!(plan.commit_count, 2);
        assert_eq!(plan.current, "main");
        assert!(plan.message.contains("feature: one.txt"));
        assert!(plan.message.contains("feature: two.txt"));

        let outcome = squash_merge(&runner, &repo.path, "feature", &plan.message)
            .await
            .expect("squash merge succeeds");
        assert!(!outcome.conflicted);

        assert_eq!(
            head_subject(&runner, &repo).await,
            "Squash merge feature into main"
        );
        assert!(repo.path.join("one.txt").exists());
        assert!(repo.path.join("two.txt").exists());
        // Exactly one commit was added on main.
        let count = runner
            .run_read(&repo.path, &["rev-list", "--count", "main"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(count.trim(), "2", "base + one squashed commit");
        // The tree is clean afterwards.
        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(status.trim().is_empty(), "status: {status}");
    }

    #[tokio::test]
    async fn squash_merge_conflict_can_be_aborted_then_continued() {
        let runner = GitRunner::new();
        let repo = conflicted_repo(&runner).await;
        runner
            .run_write(&repo.path, &["checkout", "-q", "main"], 10)
            .await
            .unwrap();
        let before = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        let outcome = squash_merge(&runner, &repo.path, "feature", "Squash feature")
            .await
            .expect("a conflict is an outcome, not a failure");
        assert!(outcome.conflicted);

        // Abort restores the pre-merge tree and index.
        squash_merge_abort(&runner, &repo.path).await.unwrap();
        let after_abort = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(after_abort, before, "abort must not move HEAD");
        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(status.trim().is_empty(), "status after abort: {status}");

        // Retry, resolve, and continue with the prepared message.
        let outcome = squash_merge(&runner, &repo.path, "feature", "Squash feature")
            .await
            .unwrap();
        assert!(outcome.conflicted);

        let still_conflicted = squash_merge_continue(&runner, &repo.path, "Squash feature").await;
        let error = still_conflicted.expect_err("unresolved paths block the commit");
        assert_eq!(error.code, "Conflict");
        assert!(
            error.message.contains("shared.txt"),
            "the error names the file: {}",
            error.message
        );

        fs::write(repo.path.join("shared.txt"), "resolved\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "shared.txt"], 10)
            .await
            .unwrap();
        squash_merge_continue(&runner, &repo.path, "Squash feature")
            .await
            .unwrap();
        assert_eq!(head_subject(&runner, &repo).await, "Squash feature");
    }

    #[tokio::test]
    async fn rebase_replays_commits_and_reports_conflicts() {
        let runner = GitRunner::new();
        let repo = conflicted_repo(&runner).await;

        let outcome = rebase_onto(&runner, &repo.path, "main")
            .await
            .expect("a paused rebase is an outcome, not a failure");
        assert!(outcome.conflicted);
        assert!(!outcome.force_push_required);

        // The operation is detectable, so the banner can offer Continue/Abort.
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), Some(OperationKind::Rebase));

        // Second start while one is in progress is refused.
        let again = rebase_onto(&runner, &repo.path, "main").await;
        assert_eq!(again.unwrap_err().code, "Conflict");

        fs::write(repo.path.join("shared.txt"), "resolved\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "shared.txt"], 10)
            .await
            .unwrap();
        crate::git::ops::continue_operation(&runner, &repo.path)
            .await
            .expect("continue finishes the rebase");
        assert!(
            detect_operation(&get_real_git_dir(&runner, &repo.path).await.unwrap()).is_none(),
            "the rebase directory is gone after continue"
        );
        // The replayed commit now sits on top of main, so it is no longer in
        // `main..feature`; read the branch log itself.
        let log = runner
            .run_read(&repo.path, &["log", "--oneline", "-3", "feature"])
            .await
            .unwrap()
            .stdout_string();
        assert!(log.contains("feature: shared"), "log: {log}");
    }

    #[tokio::test]
    async fn rebase_onto_replays_cleanly_without_force_push() {
        let runner = GitRunner::new();
        let repo = two_branch_repo(&runner, &[("m.txt", "m\n")], &[("f.txt", "f\n")]).await;

        let outcome = rebase_onto(&runner, &repo.path, "main")
            .await
            .expect("no conflicts");
        assert!(!outcome.conflicted);
        assert!(
            !outcome.force_push_required,
            "a branch with no upstream has nothing to force push"
        );

        let contains_main = runner
            .run_read(
                &repo.path,
                &["merge-base", "--is-ancestor", "main", "feature"],
            )
            .await
            .unwrap();
        assert!(contains_main.success(), "feature now sits on top of main");
        assert!(repo.path.join("m.txt").exists());
        assert!(repo.path.join("f.txt").exists());
    }

    #[tokio::test]
    async fn rebase_onto_refuses_dirty_tree_and_self() {
        let runner = GitRunner::new();
        let repo = two_branch_repo(&runner, &[], &[("f.txt", "f\n")]).await;
        runner
            .run_write(&repo.path, &["checkout", "-q", "main"], 10)
            .await
            .unwrap();

        let same = rebase_onto(&runner, &repo.path, "main").await;
        assert_eq!(same.unwrap_err().code, "Validation");

        fs::write(repo.path.join("dirty.txt"), "dirty\n").unwrap();
        let dirty = rebase_onto(&runner, &repo.path, "feature").await;
        assert_eq!(dirty.unwrap_err().code, "Dirty");
    }

    #[tokio::test]
    async fn push_requires_force_detects_a_moved_upstream() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.commit(&runner, "a.txt", "one\n", "base").await;
        runner
            .run_write(&repo.path, &["checkout", "-q", "-B", "main"], 10)
            .await
            .unwrap();

        // A local stand-in for origin/main plus the branch config `@{u}` reads.
        runner
            .run_write(
                &repo.path,
                &["update-ref", "refs/remotes/origin/main", &base],
                10,
            )
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["config", "branch.main.remote", "origin"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &["config", "branch.main.merge", "refs/heads/main"],
                10,
            )
            .await
            .unwrap();
        // `@{u}` is only resolved when the remote exists; no network is used.
        runner
            .run_write(
                &repo.path,
                &[
                    "config",
                    "remote.origin.url",
                    "https://example.invalid/repo.git",
                ],
                10,
            )
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &[
                    "config",
                    "remote.origin.fetch",
                    "+refs/heads/*:refs/remotes/origin/*",
                ],
                10,
            )
            .await
            .unwrap();

        let ahead = repo.commit(&runner, "a.txt", "two\n", "local ahead").await;
        assert!(
            !push_requires_force(&runner, &repo.path).await.unwrap(),
            "a branch that contains its upstream can push normally"
        );

        // The upstream keeps the pushed tip while the local branch is
        // rewritten back, exactly what a rebase leaves behind.
        runner
            .run_write(
                &repo.path,
                &["update-ref", "refs/remotes/origin/main", &ahead],
                10,
            )
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["reset", "-q", "--hard", &base], 10)
            .await
            .unwrap();
        assert!(push_requires_force(&runner, &repo.path).await.unwrap());
    }

    #[tokio::test]
    async fn force_push_refuses_a_branch_without_upstream() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "one\n", "base").await;

        let error = force_push_with_lease(&runner, &repo.path)
            .await
            .expect_err("a branch with no upstream has nothing to force push");
        assert_eq!(error.code, "Validation");
        assert!(error.message.contains("no upstream"), "{}", error.message);
    }
    #[test]
    fn dirty_failure_recognises_git_refusals_but_not_clean_messages() {
        assert!(is_dirty_failure(
            "error: Your local changes to the following files would be overwritten by merge"
        ));
        assert!(is_dirty_failure(
            "error: cannot pull with rebase: You have unstaged changes."
        ));
        assert!(is_dirty_failure(
            "error: untracked working tree files would be overwritten by checkout"
        ));
        assert!(!is_dirty_failure("No local changes to save"));
        assert!(!is_dirty_failure("fatal: not a git repository"));
    }

    #[tokio::test]
    async fn checkout_dirty_tree_is_typed_and_can_stash_and_switch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let default = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        repo.commit(&runner, "a.txt", "base\n", "base").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "a.txt", "feature content\n", "feature")
            .await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "dirty local edit\n").unwrap();
        fs::write(repo.path.join("untracked.txt"), "new file\n").unwrap();

        let error = checkout_target(
            &runner,
            &repo.path,
            "feature",
            DirtyAction::Bring,
            None,
            false,
        )
        .await
        .expect_err("a conflicting dirty edit must block checkout");
        assert_eq!(error.code, "Dirty", "message: {}", error.message);
        assert!(error.output().unwrap_or_default().contains("a.txt"));

        // Stashing tracked changes only keeps the untracked file in place.
        checkout_target(
            &runner,
            &repo.path,
            "feature",
            DirtyAction::Stash,
            Some("before switch"),
            false,
        )
        .await
        .expect("stash-and-checkout should succeed");
        let branch = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(branch, "feature");
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "feature content\n"
        );
        assert!(
            repo.path.join("untracked.txt").exists(),
            "untracked file must stay when include_untracked is false"
        );
        let stashes = crate::git::stash::list_stashes(&runner, &repo.path)
            .await
            .unwrap();
        assert_eq!(stashes.len(), 1);

        // Switch back cleanly and include untracked files on the next stash.
        checkout_target(
            &runner,
            &repo.path,
            &default,
            DirtyAction::Bring,
            None,
            false,
        )
        .await
        .unwrap();
        runner
            .run_write(&repo.path, &["branch", "with-untracked"], 10)
            .await
            .unwrap();
        let include = checkout_target(
            &runner,
            &repo.path,
            "with-untracked",
            DirtyAction::Stash,
            Some("with untracked"),
            true,
        )
        .await
        .expect("stash including untracked should switch");
        assert!(include.stash.is_some());
        assert!(
            !repo.path.join("untracked.txt").exists(),
            "include_untracked must park untracked files"
        );
    }

    #[tokio::test]
    async fn merge_dirty_tree_is_a_typed_dirty_error() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        repo.commit(&runner, "a.txt", "base\n", "base").await;
        let default = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        runner
            .run_write(&repo.path, &["checkout", "-b", "feature"], 10)
            .await
            .unwrap();
        repo.commit(&runner, "a.txt", "feature change\n", "feature")
            .await;
        runner
            .run_write(&repo.path, &["checkout", &default], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("a.txt"), "uncommitted local edit\n").unwrap();

        let error = merge_into_current(&runner, &repo.path, "feature")
            .await
            .expect_err("dirty tree should block merge");
        assert_eq!(error.code, "Dirty", "message: {}", error.message);
    }
}
