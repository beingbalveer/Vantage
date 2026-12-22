//! Git worktree management: list, create, remove and prune.
//!
//! A linked worktree is a second checkout of the same repository with its own
//! `HEAD`, index and working files, sharing one object database and ref store.
//! Everything here drives the real `git worktree …` commands through the
//! [`GitRunner`], so the engine never re-implements git's own safety rules
//! (a branch already checked out elsewhere, a dirty worktree, a locked entry).

use crate::error::AppError;
use crate::git::runner::GitRunner;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeInfo {
    /// Absolute path of the checkout.
    pub path: String,
    /// Full object name of the commit checked out there.
    pub head: Option<String>,
    /// Branch checked out there, without the `refs/heads/` prefix. `None` when
    /// detached, bare, or on an unborn branch.
    pub branch: Option<String>,
    /// The repository's primary working tree (the first porcelain record).
    pub is_main: bool,
    /// A bare repository has no working tree at all.
    pub is_bare: bool,
    pub is_detached: bool,
    pub is_locked: bool,
    pub lock_reason: Option<String>,
    /// Git considers the administrative data stale (folder or `.git` pointer
    /// gone) and would drop it with `git worktree prune`.
    pub prunable: bool,
    pub prunable_reason: Option<String>,
    /// The checkout folder is not on disk right now. Derived from the
    /// filesystem, because git only calls an entry prunable once its gitdir
    /// pointer is gone too.
    pub missing: bool,
}

impl WorktreeInfo {
    /// What the row should name: the branch, or a bracketed state.
    pub fn display_branch(&self) -> String {
        match (&self.branch, self.is_detached, self.is_bare) {
            (Some(branch), _, _) => branch.clone(),
            (None, true, _) => "(detached HEAD)".to_string(),
            (None, _, true) => "(bare repository)".to_string(),
            (None, _, _) => "(no branch)".to_string(),
        }
    }
}

/// Where the branch a new worktree checks out comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum WorktreeBranchSource {
    /// Create a branch (from `start_point`, or HEAD when `None`) and check it
    /// out in the new worktree.
    NewBranch {
        name: String,
        start_point: Option<String>,
    },
    /// Check out an existing local branch.
    ExistingBranch { name: String },
    /// Create a local tracking branch for a remote-tracking ref and check it
    /// out in the new worktree.
    RemoteBranch {
        remote_ref: String,
        /// Local branch to create; defaults to the remote ref's short name.
        local_name: Option<String>,
    },
}

impl WorktreeBranchSource {
    /// The branch the new worktree will have checked out.
    pub fn branch_name(&self) -> String {
        match self {
            Self::NewBranch { name, .. } | Self::ExistingBranch { name } => name.trim().to_string(),
            Self::RemoteBranch {
                remote_ref,
                local_name,
            } => local_name
                .clone()
                .map(|name| name.trim().to_string())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| remote_short_name(remote_ref)),
        }
    }
}

/// `origin/feature/x` → `feature/x`: the branch name a tracking checkout gets.
pub fn remote_short_name(remote_ref: &str) -> String {
    remote_ref
        .trim()
        .split_once('/')
        .map(|(_, rest)| rest.to_string())
        .unwrap_or_else(|| remote_ref.trim().to_string())
}

// ---------------- Listing ----------------

/// Parse the machine-readable output of `git worktree list --porcelain`.
///
/// Records are blank-line separated and the first one is always the primary
/// working tree. Unknown keys are ignored so a newer git stays compatible.
pub fn parse_worktree_list(output: &str) -> Vec<WorktreeInfo> {
    let mut entries: Vec<WorktreeInfo> = Vec::new();
    let mut current = WorktreeInfo::default();
    let mut started = false;

    for line in output.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if started {
                entries.push(std::mem::take(&mut current));
                started = false;
            }
            continue;
        }
        started = true;

        let (key, value) = match line.split_once(' ') {
            Some((key, value)) => (key, Some(value)),
            None => (line, None),
        };
        match key {
            "worktree" => current.path = unquote_c_path(value.unwrap_or("").trim()),
            "HEAD" => current.head = value.map(|sha| sha.trim().to_string()),
            "branch" => {
                current.branch = value.map(|name| {
                    name.trim()
                        .strip_prefix("refs/heads/")
                        .unwrap_or(name.trim())
                        .to_string()
                })
            }
            "detached" => current.is_detached = true,
            "bare" => current.is_bare = true,
            "locked" => {
                current.is_locked = true;
                current.lock_reason = non_empty(value);
            }
            "prunable" => {
                current.prunable = true;
                current.prunable_reason = non_empty(value);
            }
            _ => {}
        }
    }

    if let Some(first) = entries.first_mut() {
        first.is_main = true;
    }
    for entry in &mut entries {
        entry.missing = !Path::new(&entry.path).is_dir();
    }
    entries
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Every worktree of the repository at `repo_path`, primary one first.
pub async fn list_worktrees(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Vec<WorktreeInfo>, AppError> {
    let out = runner
        .run_read(repo_path, &["worktree", "list", "--porcelain"])
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    Ok(parse_worktree_list(&out.stdout_string()))
}

// ---------------- Path suggestion ----------------

/// Turn a branch name into a safe single folder name.
///
/// Slashes (and anything else a filesystem rejects) become `-`, repeats are
/// collapsed, and a leading/trailing dot or space is dropped so the result is
/// never a hidden or empty folder.
pub fn sanitize_branch_for_folder(branch: &str) -> String {
    let mut name = String::new();
    for ch in branch.trim().chars() {
        let mapped = if ch.is_control() || "/\\<>:\"|?*".contains(ch) {
            '-'
        } else {
            ch
        };
        if mapped == '-' && name.ends_with('-') {
            continue;
        }
        name.push(mapped);
    }
    let trimmed = name.trim_matches(|ch: char| ch == '-' || ch == '.' || ch.is_whitespace());
    if trimmed.is_empty() {
        "worktree".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Default checkout location: a sibling of the repository named
/// `<repo>-<branch>`, e.g. `~/Projects/vantage-feature-login`.
///
/// The candidate is not checked for existence; the caller can ask the user or
/// pick a suffix when it is taken.
pub fn suggested_worktree_path(repo_path: &Path, branch: &str) -> PathBuf {
    let repo_name = repo_path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string());
    let parent = repo_path.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!(
        "{repo_name}-{}",
        sanitize_branch_for_folder(branch)
    ))
}

// ---------------- Create ----------------

/// Add a worktree at `path`, checking out the branch described by `source`.
///
/// Refuses before writing anything when the target already exists, its parent
/// folder is missing, or the branch/ref the source names does not exist. Git
/// still has the final say (a branch checked out in another worktree, a
/// checkout that would overwrite files, …) and its message is returned as-is.
pub async fn add_worktree(
    runner: &GitRunner,
    repo_path: &Path,
    path: &Path,
    source: &WorktreeBranchSource,
) -> Result<PathBuf, AppError> {
    let branch = source.branch_name();
    if branch.is_empty() {
        return Err(AppError::new("Validation", "Branch name cannot be empty."));
    }
    if matches!(source, WorktreeBranchSource::NewBranch { .. }) {
        crate::state::validate_branch_name(&branch)
            .map_err(|message| AppError::new("Validation", message))?;
    }

    if path.exists() {
        return Err(AppError::new(
            "Validation",
            format!(
                "'{}' already exists. Choose another folder for the worktree.",
                path.display()
            ),
        ));
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.is_dir() {
        return Err(AppError::new(
            "Validation",
            format!("The parent folder '{}' does not exist.", parent.display()),
        ));
    }

    // Resolve the source ref first so a typo never creates a half-worktree.
    match source {
        WorktreeBranchSource::NewBranch { .. } => {}
        WorktreeBranchSource::ExistingBranch { name } => {
            ensure_ref(
                runner,
                repo_path,
                &format!("refs/heads/{}", name.trim()),
                "Local branch",
                name.trim(),
            )
            .await?;
        }
        WorktreeBranchSource::RemoteBranch { remote_ref, .. } => {
            let remote_ref = remote_ref.trim();
            ensure_ref(
                runner,
                repo_path,
                &format!("refs/remotes/{remote_ref}"),
                "Remote branch",
                remote_ref,
            )
            .await?;
            let local = source.branch_name();
            if ref_exists(runner, repo_path, &format!("refs/heads/{local}")).await? {
                return Err(AppError::new(
                    "Validation",
                    format!(
                        "A local branch named '{local}' already exists. Check it out with the \
                         existing-branch option instead."
                    ),
                ));
            }
        }
    }

    let path_str = path.to_string_lossy().to_string();
    let mut args: Vec<String> = vec!["worktree".to_string(), "add".to_string()];
    match source {
        WorktreeBranchSource::NewBranch { name, start_point } => {
            args.push("-b".to_string());
            args.push(name.trim().to_string());
            args.push(path_str.clone());
            if let Some(start) = start_point
                .as_deref()
                .map(str::trim)
                .filter(|start| !start.is_empty())
            {
                args.push(start.to_string());
            }
        }
        WorktreeBranchSource::ExistingBranch { name } => {
            args.push(path_str.clone());
            args.push(name.trim().to_string());
        }
        WorktreeBranchSource::RemoteBranch { remote_ref, .. } => {
            args.push("--track".to_string());
            args.push("-b".to_string());
            args.push(source.branch_name());
            args.push(path_str.clone());
            args.push(remote_ref.trim().to_string());
        }
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();

    // `worktree add` writes refs (and may check out a lot of files), so it runs
    // under the repository lock like every other ref-mutating operation.
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let out = runner.run_write(repo_path, &arg_refs, 300).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }

    Ok(dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

async fn ref_exists(
    runner: &GitRunner,
    repo_path: &Path,
    reference: &str,
) -> Result<bool, AppError> {
    let out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "--quiet", reference])
        .await?;
    Ok(out.success())
}

async fn ensure_ref(
    runner: &GitRunner,
    repo_path: &Path,
    reference: &str,
    label: &str,
    display: &str,
) -> Result<(), AppError> {
    if ref_exists(runner, repo_path, reference).await? {
        Ok(())
    } else {
        Err(AppError::new(
            "NotFound",
            format!("{label} '{display}' was not found."),
        ))
    }
}

// ---------------- Remove ----------------

/// Whether two paths name the same checkout. Git prints absolute paths, but the
/// caller may hold a symlinked or non-normalized one; when either side cannot
/// be resolved (a missing folder) the lexical comparison is the best answer.
fn same_path(registered: &str, candidate: &Path) -> bool {
    let registered = Path::new(registered);
    match (
        dunce::canonicalize(registered),
        dunce::canonicalize(candidate),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => registered == candidate,
    }
}

/// Remove a worktree.
///
/// Without `force` a worktree with uncommitted or untracked files is refused
/// with an [`AppError`] of code `Dirty`, so the UI can ask for an explicit
/// force confirmation. The primary working tree is never removable, and a
/// missing/prunable entry is reported as such instead of being silently
/// dropped (pruning is its own action).
pub async fn remove_worktree(
    runner: &GitRunner,
    repo_path: &Path,
    path: &Path,
    force: bool,
) -> Result<(), AppError> {
    let entries = list_worktrees(runner, repo_path).await?;
    let Some(target) = entries.iter().find(|entry| same_path(&entry.path, path)) else {
        return Err(AppError::not_found(format!(
            "'{}' is not a registered worktree of this repository.",
            path.display()
        )));
    };
    if target.is_main {
        return Err(AppError::new(
            "Validation",
            "The main working tree cannot be removed. Remove the repository from the workspace instead.",
        ));
    }
    if target.is_locked {
        let reason = target
            .lock_reason
            .as_deref()
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default();
        return Err(AppError::other(format!(
            "'{}' is locked{reason}. Unlock it with `git worktree unlock` first.",
            target.path
        )));
    }
    if target.missing || target.prunable {
        return Err(AppError::not_found(format!(
            "'{}' has no folder on disk any more. Use Prune to clean up its metadata.",
            target.path
        )));
    }

    if !force {
        let status = runner
            .run_read(
                Path::new(&target.path),
                &["status", "--porcelain", "--untracked-files=all"],
            )
            .await?;
        if !status.success() {
            return Err(
                AppError::other(status.stderr.trim().to_string()).with_stderr(status.stderr)
            );
        }
        let dirty = status
            .stdout_string()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        if dirty > 0 {
            return Err(AppError::dirty(format!(
                "'{}' has {dirty} uncommitted change(s). Removing it would delete them; \
                 choose Force remove to discard them.",
                target.path
            )));
        }
    }

    let path_str = target.path.clone();
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&path_str);
    let out = runner.run_write(repo_path, &args, 120).await?;
    if !out.success() {
        let stderr = out.stderr.trim().to_string();
        // Keep the dirty case typed even if our own status probe missed it
        // (submodule dirt, a file locked meanwhile, …).
        if !force
            && (stderr.contains("contains modified or untracked files")
                || stderr.contains("is dirty"))
        {
            return Err(AppError::dirty(format!(
                "'{path_str}' has uncommitted changes. Choose Force remove to discard them."
            ))
            .with_stderr(stderr));
        }
        return Err(AppError::other(stderr.clone()).with_stderr(stderr));
    }
    Ok(())
}

// ---------------- Prune ----------------

/// Drop administrative entries whose checkout folder is gone.
///
/// Returns the human-readable lines git reported for the entries it removed
/// (empty when there was nothing to prune). The dry run decides whether the
/// real prune needs to run at all, so a click on a healthy repository writes
/// nothing.
pub async fn prune_worktrees(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Vec<String>, AppError> {
    let dry = runner
        .run_read(repo_path, &["worktree", "prune", "-n", "-v"])
        .await?;
    if !dry.success() {
        return Err(AppError::other(dry.stderr.trim().to_string()).with_stderr(dry.stderr));
    }
    let lines = prune_lines(&dry.stdout_string(), &dry.stderr);
    if lines.is_empty() {
        return Ok(Vec::new());
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;
    let out = runner
        .run_write(repo_path, &["worktree", "prune", "-v"], 30)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }
    Ok(lines)
}

/// Parse the lines of a `git worktree prune -n -v` run. Older git prints them
/// on stderr, newer ones on stdout, so both are accepted.
fn prune_lines(stdout: &str, stderr: &str) -> Vec<String> {
    stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

// ---------------- Path quoting ----------------

/// Undo git's C-style quoting of a path (`"…"` with `\n`, `\t`, `\\`, `\"`
/// escapes). `core.quotepath=off` is set by the runner, so non-ASCII bytes are
/// already printed raw and only these escapes can appear.
fn unquote_c_path(value: &str) -> String {
    if !(value.len() >= 2 && value.starts_with('"') && value.ends_with('"')) {
        return value.to_string();
    }
    let inner = &value[1..value.len() - 1];
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => break,
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::runner::GitRunner;
    use std::fs;
    use uuid::Uuid;

    struct TempTestRepo {
        path: PathBuf,
    }

    impl TempTestRepo {
        async fn new(runner: &GitRunner) -> Self {
            let path = std::env::temp_dir().join(format!("vantage_worktree_{}", Uuid::new_v4()));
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
            Self { path }
        }

        async fn commit_file(&self, runner: &GitRunner, name: &str, body: &str, msg: &str) {
            fs::write(self.path.join(name), body).unwrap();
            runner
                .run_write(&self.path, &["add", name], 10)
                .await
                .unwrap();
            runner
                .run_write(&self.path, &["commit", "-m", msg], 10)
                .await
                .unwrap();
        }
    }

    impl Drop for TempTestRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn porcelain_list_parses_every_state() {
        let output = [
            "worktree /repo/main",
            "HEAD 1111111111111111111111111111111111111111",
            "branch refs/heads/main",
            "",
            "worktree /repo/feature",
            "HEAD 2222222222222222222222222222222222222222",
            "branch refs/heads/feature/login",
            "",
            "worktree /repo/detached",
            "HEAD 3333333333333333333333333333333333333333",
            "detached",
            "",
            "worktree /repo/locked",
            "HEAD 4444444444444444444444444444444444444444",
            "branch refs/heads/locked",
            "locked reason here",
            "",
            "worktree /repo/gone",
            "HEAD 5555555555555555555555555555555555555555",
            "branch refs/heads/gone",
            "prunable gitdir file points to non-existent location",
            "",
        ]
        .join("\n");

        let entries = parse_worktree_list(&output);
        assert_eq!(entries.len(), 5);

        assert_eq!(entries[0].path, "/repo/main");
        assert!(entries[0].is_main);
        assert_eq!(entries[0].branch.as_deref(), Some("main"));
        assert!(entries.iter().skip(1).all(|entry| !entry.is_main));

        assert_eq!(entries[1].branch.as_deref(), Some("feature/login"));
        assert!(entries[2].is_detached);
        assert_eq!(entries[2].display_branch(), "(detached HEAD)");
        assert!(entries[3].is_locked);
        assert_eq!(entries[3].lock_reason.as_deref(), Some("reason here"));
        assert!(entries[4].prunable);
        assert_eq!(
            entries[4].prunable_reason.as_deref(),
            Some("gitdir file points to non-existent location")
        );
        // None of these fake paths exist on disk.
        assert!(entries.iter().all(|entry| entry.missing));
    }

    #[test]
    fn porcelain_list_handles_quoted_paths_and_empty_output() {
        assert!(parse_worktree_list("").is_empty());
        let entries = parse_worktree_list("worktree \"/tmp/a\\tb\"\nHEAD abc\ndetached\n");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "/tmp/a\tb");
        assert!(entries[0].is_detached);
        assert_eq!(entries[0].head.as_deref(), Some("abc"));
    }

    #[test]
    fn folder_names_are_filesystem_safe() {
        assert_eq!(sanitize_branch_for_folder("feature/login"), "feature-login");
        assert_eq!(sanitize_branch_for_folder("a//b"), "a-b");
        assert_eq!(sanitize_branch_for_folder("release-1.0"), "release-1.0");
        assert_eq!(sanitize_branch_for_folder("bad:name*?"), "bad-name");
        assert_eq!(sanitize_branch_for_folder("  ...  "), "worktree");
        assert_eq!(sanitize_branch_for_folder(""), "worktree");
    }

    #[test]
    fn suggestion_is_a_sibling_named_after_repo_and_branch() {
        let repo = Path::new("/Users/me/Projects/vantage");
        assert_eq!(
            suggested_worktree_path(repo, "feature/login"),
            PathBuf::from("/Users/me/Projects/vantage-feature-login")
        );
        assert_eq!(
            suggested_worktree_path(repo, "main"),
            PathBuf::from("/Users/me/Projects/vantage-main")
        );
    }

    #[test]
    fn remote_short_name_drops_only_the_remote() {
        assert_eq!(remote_short_name("origin/feature/login"), "feature/login");
        assert_eq!(remote_short_name("upstream/main"), "main");
        assert_eq!(remote_short_name("feature"), "feature");
        assert_eq!(
            WorktreeBranchSource::RemoteBranch {
                remote_ref: "origin/topic".to_string(),
                local_name: None,
            }
            .branch_name(),
            "topic"
        );
        assert_eq!(
            WorktreeBranchSource::RemoteBranch {
                remote_ref: "origin/topic".to_string(),
                local_name: Some("mine".to_string()),
            }
            .branch_name(),
            "mine"
        );
    }

    async fn commit(repo: &TempTestRepo, runner: &GitRunner, file: &str, body: &str, msg: &str) {
        repo.commit_file(runner, file, body, msg).await;
    }

    #[tokio::test]
    async fn adds_a_worktree_on_a_new_branch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;

        let target = repo.path.parent().unwrap().join(format!(
            "{}-feat",
            repo.path.file_name().unwrap().to_string_lossy()
        ));
        let _ = fs::remove_dir_all(&target);

        let created = add_worktree(
            &runner,
            &repo.path,
            &target,
            &WorktreeBranchSource::NewBranch {
                name: "feat".to_string(),
                start_point: None,
            },
        )
        .await
        .expect("create the worktree");

        assert!(created.join("a.txt").is_file());
        let entries = list_worktrees(&runner, &repo.path).await.unwrap();
        assert_eq!(entries.len(), 2);
        let linked = entries.iter().find(|entry| !entry.is_main).unwrap();
        assert_eq!(linked.branch.as_deref(), Some("feat"));
        assert!(!linked.missing);

        // The branch is checked out in the linked worktree, not the main one.
        let head = runner
            .run_read(&target, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap();
        assert_eq!(head.stdout_string().trim(), "feat");

        let _ = fs::remove_dir_all(&target);
    }

    #[tokio::test]
    async fn adds_a_worktree_on_an_existing_branch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;
        runner
            .run_write(&repo.path, &["branch", "feature"], 10)
            .await
            .unwrap();

        let target = std::env::temp_dir().join(format!("vantage_wt_existing_{}", Uuid::new_v4()));
        add_worktree(
            &runner,
            &repo.path,
            &target,
            &WorktreeBranchSource::ExistingBranch {
                name: "feature".to_string(),
            },
        )
        .await
        .expect("create from the existing branch");

        let head = runner
            .run_read(&target, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap();
        assert_eq!(head.stdout_string().trim(), "feature");

        // The same branch cannot be checked out twice.
        let second = std::env::temp_dir().join(format!("vantage_wt_dup_{}", Uuid::new_v4()));
        let error = add_worktree(
            &runner,
            &repo.path,
            &second,
            &WorktreeBranchSource::ExistingBranch {
                name: "feature".to_string(),
            },
        )
        .await
        .unwrap_err();
        assert!(
            error.message.contains("already checked out")
                || error.message.contains("already used by worktree"),
            "{}",
            error.message
        );

        let _ = fs::remove_dir_all(&target);
        let _ = fs::remove_dir_all(&second);
    }

    #[tokio::test]
    async fn adds_a_tracking_worktree_for_a_remote_branch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;

        let remote = std::env::temp_dir().join(format!("vantage_wt_remote_{}", Uuid::new_v4()));
        fs::create_dir_all(&remote).unwrap();
        runner
            .run_write(&remote, &["init", "--bare"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &["remote", "add", "origin", remote.to_str().unwrap()],
                10,
            )
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["push", "origin", "HEAD:refs/heads/topic"], 30)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["fetch", "origin"], 30)
            .await
            .unwrap();

        let target = std::env::temp_dir().join(format!("vantage_wt_remote_co_{}", Uuid::new_v4()));
        add_worktree(
            &runner,
            &repo.path,
            &target,
            &WorktreeBranchSource::RemoteBranch {
                remote_ref: "origin/topic".to_string(),
                local_name: None,
            },
        )
        .await
        .expect("create a tracking worktree");

        let upstream = runner
            .run_read(&target, &["rev-parse", "--abbrev-ref", "topic@{upstream}"])
            .await
            .unwrap();
        assert_eq!(upstream.stdout_string().trim(), "origin/topic");

        // An unknown remote ref is refused before any folder is created.
        let missing = std::env::temp_dir().join(format!("vantage_wt_nope_{}", Uuid::new_v4()));
        let error = add_worktree(
            &runner,
            &repo.path,
            &missing,
            &WorktreeBranchSource::RemoteBranch {
                remote_ref: "origin/nope".to_string(),
                local_name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "NotFound");
        assert!(!missing.exists());

        let _ = fs::remove_dir_all(&target);
        let _ = fs::remove_dir_all(&remote);
    }

    #[tokio::test]
    async fn refuses_an_existing_target_folder() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;

        let target = std::env::temp_dir().join(format!("vantage_wt_taken_{}", Uuid::new_v4()));
        fs::create_dir_all(&target).unwrap();

        let error = add_worktree(
            &runner,
            &repo.path,
            &target,
            &WorktreeBranchSource::NewBranch {
                name: "x".to_string(),
                start_point: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "Validation");
        assert!(
            error.message.contains("already exists"),
            "{}",
            error.message
        );

        let _ = fs::remove_dir_all(&target);
    }

    #[tokio::test]
    async fn removes_a_clean_worktree_and_refuses_a_dirty_one() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;

        let target = std::env::temp_dir().join(format!("vantage_wt_rm_{}", Uuid::new_v4()));
        add_worktree(
            &runner,
            &repo.path,
            &target,
            &WorktreeBranchSource::NewBranch {
                name: "remove-me".to_string(),
                start_point: None,
            },
        )
        .await
        .unwrap();

        fs::write(target.join("dirty.txt"), "untracked\n").unwrap();
        let error = remove_worktree(&runner, &repo.path, &target, false)
            .await
            .unwrap_err();
        assert_eq!(error.code, "Dirty", "{}", error.message);
        assert!(target.is_dir(), "a refused removal keeps the folder");
        assert_eq!(list_worktrees(&runner, &repo.path).await.unwrap().len(), 2);

        remove_worktree(&runner, &repo.path, &target, true)
            .await
            .expect("force remove discards the untracked file");
        assert!(!target.exists());
        assert_eq!(list_worktrees(&runner, &repo.path).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_main_worktree_cannot_be_removed() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;

        let error = remove_worktree(&runner, &repo.path, &repo.path, true)
            .await
            .unwrap_err();
        assert_eq!(error.code, "Validation");
        assert!(repo.path.is_dir());
    }

    #[tokio::test]
    async fn prune_drops_a_worktree_whose_folder_was_deleted() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit(&repo, &runner, "a.txt", "one\n", "first").await;

        let target = std::env::temp_dir().join(format!("vantage_wt_prune_{}", Uuid::new_v4()));
        add_worktree(
            &runner,
            &repo.path,
            &target,
            &WorktreeBranchSource::NewBranch {
                name: "gone".to_string(),
                start_point: None,
            },
        )
        .await
        .unwrap();

        // Simulate a user deleting the folder outside Vantage.
        fs::remove_dir_all(&target).unwrap();
        let entries = list_worktrees(&runner, &repo.path).await.unwrap();
        let gone = entries.iter().find(|entry| !entry.is_main).unwrap();
        assert!(gone.missing, "the folder is gone");
        assert!(gone.prunable, "git also sees the gitdir pointer is gone");

        let lines = prune_worktrees(&runner, &repo.path).await.unwrap();
        assert!(!lines.is_empty(), "prune reports what it removed");
        assert_eq!(list_worktrees(&runner, &repo.path).await.unwrap().len(), 1);

        // Nothing left to prune: a second run writes nothing.
        assert!(prune_worktrees(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
    }
}
