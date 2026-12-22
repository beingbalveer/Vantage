mod recovery;
mod rewrite;

use crate::error::AppError;
use crate::git::identity::{ensure_commit_identity, CommitAuthor};
use crate::git::patch::{synthesize, PatchTarget, SelectedLine, Synthesized};
use crate::git::runner::GitRunner;
use crate::git::status::{detect_operation, parse_unmerged_ls_files};
use crate::state::{BackupInfo, CommitSummary, OperationKind};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub use recovery::{
    delete_backup, delete_trash, list_backups, list_trash, prune_old_backups, restore_backup,
    restore_trash,
};
pub use rewrite::{move_commit, squash_commits, MoveDirection};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupRecord {
    pub id: String,
    pub kind: String, // "reset" | "discard"
    pub head_sha: Option<String>,
    pub stash_sha: Option<String>,
    pub paths: Vec<String>,
    pub untracked_dir: Option<String>,
    pub created_at: String,
    pub description: String,
}

pub async fn get_real_git_dir(runner: &GitRunner, repo_path: &Path) -> Result<PathBuf, AppError> {
    let out = runner
        .run_read(repo_path, &["rev-parse", "--git-dir"])
        .await?;
    if out.success() {
        let p_str = out.stdout_string().trim().to_string();
        let p = PathBuf::from(&p_str);
        if p.is_absolute() {
            Ok(p)
        } else {
            Ok(repo_path.join(p))
        }
    } else {
        Ok(repo_path.join(".git"))
    }
}

async fn save_backup_record(
    runner: &GitRunner,
    repo_path: &Path,
    record: &BackupRecord,
) -> Result<(), AppError> {
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let dir = git_dir.join("vantage-backups");
    let _ = fs::create_dir_all(&dir);
    let file = dir.join(format!("{}.json", record.id));
    let json = serde_json::to_string_pretty(record)?;
    fs::write(&file, json)?;
    Ok(())
}

async fn load_backup_record(
    runner: &GitRunner,
    repo_path: &Path,
    id_or_ref: &str,
) -> Option<BackupRecord> {
    let git_dir = get_real_git_dir(runner, repo_path).await.ok()?;
    let id = id_or_ref
        .strip_prefix("refs/vantage/backup/")
        .or_else(|| id_or_ref.strip_prefix("refs/relay/backup/"))
        .unwrap_or(id_or_ref);
    if id.is_empty()
        || id.contains(['/', '\\', '\0'])
        || id == "."
        || id == ".."
        || Path::new(id).components().count() != 1
    {
        return None;
    }
    let file = git_dir.join("vantage-backups").join(format!("{}.json", id));
    if file.exists() {
        if let Ok(content) = fs::read_to_string(&file) {
            return serde_json::from_str(&content).ok();
        }
    }
    let legacy_file = git_dir.join("relay-backups").join(format!("{}.json", id));
    if legacy_file.exists() {
        if let Ok(content) = fs::read_to_string(&legacy_file) {
            return serde_json::from_str(&content).ok();
        }
    }
    None
}

/// Extract the path from a porcelain v2 `1`/`2` record without splitting on
/// spaces inside the filename. `fields` is the number of space-separated
/// fields before the path (8 for `1`, 9 for `2`).
fn porcelain_v2_path(line: &str, fields: usize) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut idx = 0;
    for _ in 0..fields {
        let rel = bytes[idx..].iter().position(|b| *b == b' ')?;
        idx += rel + 1;
    }
    if idx >= bytes.len() {
        return None;
    }
    Some(&line[idx..])
}

/// Detects an in-progress history-mutating git operation by inspecting the
/// repository's real git directory. Pure (path in, operation name out) so it is
/// cheap to reason about and test. Returns `None` when the tree is at rest.
///
/// Delegates to [`detect_operation`] so the status banner and the commit/amend
/// guards can never disagree about which operation is running.
pub fn operation_in_progress(git_dir: &Path) -> Option<String> {
    detect_operation(git_dir).map(|kind| kind.label().to_string())
}

/// Refuses amend/undo while a merge/rebase/cherry-pick/revert/am is in progress.
/// The user finishes it in the terminal (F13/§12) rather than letting the app
/// silently rewrite a half-applied history.
async fn ensure_no_operation_in_progress(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<(), AppError> {
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    if let Some(kind) = detect_operation(&git_dir) {
        return Err(AppError::conflict(format!(
            "A {} is in progress. Finish or abort it in the terminal before changing history.",
            kind.label()
        )));
    }
    Ok(())
}

/// Reads a single commit as a `CommitSummary` using the same machine format as
/// history paging (`%x1f`/`%x1e` separators), so parsing stays in one place.
async fn read_commit_summary(
    runner: &GitRunner,
    repo_path: &Path,
    rev: &str,
) -> Result<CommitSummary, AppError> {
    let log_out = runner
        .run_read(
            repo_path,
            &[
                "log",
                "-1",
                "--format=%H%x1f%an%x1f%ae%x1f%aI%x1f%P%x1f%s%x1f%b%x1e",
                "--shortstat",
                rev,
            ],
        )
        .await?;

    crate::git::log::parse_log_output(&log_out.stdout_string(), &std::collections::HashSet::new())
        .into_iter()
        .next()
        .ok_or_else(|| AppError::other("Failed to read commit summary"))
}

async fn latest_head_summary(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<CommitSummary, AppError> {
    read_commit_summary(runner, repo_path, "HEAD").await
}

/// Directory Git resolves hooks from for this repository.
async fn hooks_dir(runner: &GitRunner, repo_path: &Path) -> PathBuf {
    if let Ok(out) = runner
        .run_read(repo_path, &["config", "--path", "--get", "core.hooksPath"])
        .await
    {
        if out.success() {
            let configured = out.stdout_string().trim().to_string();
            if !configured.is_empty() {
                let path = PathBuf::from(configured);
                return if path.is_absolute() {
                    path
                } else {
                    repo_path.join(path)
                };
            }
        }
    }
    get_real_git_dir(runner, repo_path)
        .await
        .unwrap_or_else(|_| repo_path.join(".git"))
        .join("hooks")
}

/// Whether a hook file is present and executable, which is how Git decides to
/// run it. A directory or non-executable file with the hook name is ignored.
fn hook_file_enabled(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Whether any hook that can reject a commit is installed.
async fn has_commit_hooks(runner: &GitRunner, repo_path: &Path) -> bool {
    let dir = hooks_dir(runner, repo_path).await;
    ["pre-commit", "prepare-commit-msg", "commit-msg"]
        .iter()
        .any(|name| hook_file_enabled(&dir.join(name)))
}

/// Turn a failed `git commit` invocation into an [`AppError`].
///
/// Git exits 1 when a hook rejects the commit. When a commit hook is installed
/// (and was not bypassed), that failure is reported as a hook failure with the
/// stripped hook output, so the UI can title it "Hook failed" and offer an
/// explicit `--no-verify` retry. Anything else (exit 128 from a missing
/// identity, signing failure, empty commit, ...) keeps Git's output as both
/// message and stderr.
async fn commit_failure(
    runner: &GitRunner,
    repo_path: &Path,
    stderr: String,
    no_verify: bool,
    exit_code: Option<i32>,
) -> AppError {
    let cleaned = crate::error::strip_ansi(&stderr);
    let trimmed = cleaned.trim().to_string();
    let lower = trimmed.to_ascii_lowercase();
    let nothing_to_commit = lower.contains("nothing to commit")
        || lower.contains("nothing added to commit")
        || lower.contains("no changes added to commit");
    if exit_code == Some(1)
        && !no_verify
        && !nothing_to_commit
        && has_commit_hooks(runner, repo_path).await
    {
        return AppError::hook_failed(stderr);
    }
    AppError::other(trimmed).with_stderr(cleaned)
}

/// Details the commit composer needs before offering "Amend last commit":
/// what HEAD is, whether it is already on a remote, whether it has a parent,
/// and whether a merge/rebase is currently in progress.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadCommitInfo {
    pub sha: String,
    pub short: String,
    pub subject: String,
    pub body: String,
    pub date: String,
    pub is_pushed: bool,
    pub has_parent: bool,
    pub operation_in_progress: Option<String>,
}

pub async fn head_commit_info(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<HeadCommitInfo, AppError> {
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let op = operation_in_progress(&git_dir);

    let head_out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD"])
        .await?;
    if !head_out.success() {
        return Err(AppError::other("There are no commits to amend yet."));
    }
    let head_sha = head_out.stdout_string().trim().to_string();

    let commit = read_commit_summary(runner, repo_path, "HEAD").await?;

    let has_parent = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD~1"])
        .await
        .map(|o| o.success())
        .unwrap_or(false);

    // "Already pushed" only warns (amend rewrites the remote branch); it does
    // not block, matching GitHub Desktop.
    let is_pushed = check_pushed(runner, repo_path, &head_sha)
        .await
        .unwrap_or(false);

    Ok(HeadCommitInfo {
        sha: commit.sha.clone(),
        short: commit.short.clone(),
        subject: commit.subject.clone(),
        body: commit.body.clone(),
        date: commit.date.clone(),
        is_pushed,
        has_parent,
        operation_in_progress: op,
    })
}

/// Commit a tree that preserves the index state of selected staged paths while
/// still taking working-tree content for selected paths that are not staged.
///
/// This is required for line-level staging: `git commit --only -- <path>`
/// takes the full working-tree content of `<path>` and would silently undo the
/// partial index. The temporary index starts as a copy of the real index so
/// selected staged paths (including renames) are committed exactly as staged;
/// unselected staged paths are reset to HEAD in the temporary index so they are
/// never committed. Real index entries are left untouched, except for paths
/// whose working-tree content was committed, which are added so they become
/// clean.
#[allow(clippy::too_many_arguments)]
async fn commit_using_temp_index(
    runner: &GitRunner,
    repo_path: &Path,
    git_dir: &Path,
    paths: &[String],
    paths_to_commit: &[String],
    staged_paths: &std::collections::HashMap<String, Option<String>>,
    summary: &str,
    body: Option<&str>,
    trailer_block: Option<&str>,
    author_args: &[String],
    no_verify: bool,
) -> Result<CommitSummary, AppError> {
    let temp_index = git_dir.join(format!("vantage-index-{}", uuid::Uuid::new_v4().simple()));
    let temp_index_str = temp_index.to_string_lossy().to_string();

    let real_index = git_dir.join("index");
    let init = if real_index.exists() {
        fs::copy(&real_index, &temp_index)
            .map(|_| ())
            .map_err(AppError::io)
    } else {
        Ok(())
    };
    if let Err(e) = init {
        let _ = fs::remove_file(&temp_index);
        return Err(e);
    }
    if !temp_index.exists() {
        let out = runner
            .run_env(
                Some(repo_path),
                &["read-tree", "HEAD"],
                20,
                true,
                &[("GIT_INDEX_FILE", &temp_index_str)],
            )
            .await?;
        if !out.success() {
            let _ = fs::remove_file(&temp_index);
            return Err(AppError::other(out.stderr));
        }
    }

    // Reset staged content that the user did not select.
    for (path, orig) in staged_paths {
        if paths.contains(path) {
            continue;
        }
        let mut args = vec!["reset", "-q", "HEAD", "--", path.as_str()];
        if let Some(orig) = orig {
            args.push(orig.as_str());
        }
        let out = runner
            .run_env(
                Some(repo_path),
                &args,
                20,
                true,
                &[
                    ("GIT_INDEX_FILE", &temp_index_str),
                    ("GIT_LITERAL_PATHSPECS", "1"),
                ],
            )
            .await?;
        if !out.success() {
            let _ = fs::remove_file(&temp_index);
            return Err(AppError::other(out.stderr));
        }
    }

    // Stage the working-tree content of selected paths that are not already
    // staged (including the old side of unstaged renames).
    let add_paths: Vec<&String> = paths_to_commit
        .iter()
        .filter(|p| !staged_paths.contains_key(*p))
        .collect();
    if !add_paths.is_empty() {
        let mut add_args = vec!["add", "-A", "--"];
        for p in &add_paths {
            add_args.push(p.as_str());
        }
        let out = runner
            .run_env(
                Some(repo_path),
                &add_args,
                30,
                true,
                &[
                    ("GIT_INDEX_FILE", &temp_index_str),
                    ("GIT_LITERAL_PATHSPECS", "1"),
                ],
            )
            .await?;
        if !out.success() {
            let _ = fs::remove_file(&temp_index);
            return Err(AppError::other(out.stderr));
        }
    }

    let mut commit_args: Vec<&str> = author_args.iter().map(String::as_str).collect();
    commit_args.extend_from_slice(&["commit", "-m", summary]);
    if no_verify {
        commit_args.push("--no-verify");
    }
    let body_str;
    if let Some(b) = body {
        if !b.trim().is_empty() {
            body_str = b.to_string();
            commit_args.push("-m");
            commit_args.push(&body_str);
        }
    }
    let trailer_str;
    if let Some(t) = trailer_block {
        trailer_str = t.to_string();
        commit_args.push("-m");
        commit_args.push(&trailer_str);
    }

    let out = runner
        .run_env(
            Some(repo_path),
            &commit_args,
            60,
            true,
            &[("GIT_INDEX_FILE", &temp_index_str)],
        )
        .await;
    let _ = fs::remove_file(&temp_index);
    let out = out?;
    if !out.success() {
        let exit_code = out.status.code();
        return Err(commit_failure(runner, repo_path, out.stderr, no_verify, exit_code).await);
    }

    // Make the real index agree with the new HEAD for paths that came from the
    // working tree, so they are clean while unstaged lines in partially staged
    // files remain visible. Reset (rather than add) so a post-commit hook that
    // touches the file cannot leak extra content into the index.
    if !add_paths.is_empty() {
        let mut reset_args = vec!["reset", "-q", "HEAD", "--"];
        for p in &add_paths {
            reset_args.push(p.as_str());
        }
        let _ = runner.run_write_literal(repo_path, &reset_args, 30).await;
    }

    latest_head_summary(runner, repo_path).await
}

fn remove_temp_index(path: &Path) {
    let _ = fs::remove_file(path);
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let _ = fs::remove_file(PathBuf::from(lock));
}

async fn run_update_index_remove(
    runner: &GitRunner,
    repo_path: &Path,
    temp_index: &str,
    paths: &[&str],
) -> Result<(), AppError> {
    let mut args = vec!["update-index", "--force-remove", "--"];
    args.extend_from_slice(paths);
    let out = runner
        .run_env(
            Some(repo_path),
            &args,
            20,
            true,
            &[("GIT_INDEX_FILE", temp_index)],
        )
        .await?;
    if out.success() {
        Ok(())
    } else {
        Err(AppError::other(out.stderr))
    }
}

/// Create a root commit from an index that contains exactly `paths`.
///
/// The real index is copied first so selected paths keep their exact staged
/// content (line-level staging included); every unselected entry is removed
/// from the copy. Selected paths without staged content are added from the
/// working tree. The temporary index is then committed with `git commit`, so
/// `pre-commit`, `commit-msg`, signing and the other commit hooks run exactly
/// as they do for a commit with an existing HEAD.
#[allow(clippy::too_many_arguments)]
async fn commit_root_using_temp_index(
    runner: &GitRunner,
    repo_path: &Path,
    git_dir: &Path,
    temp_index: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    trailer_block: Option<&str>,
    author_args: &[String],
    no_verify: bool,
) -> Result<(), AppError> {
    let temp_index_str = temp_index.to_string_lossy().to_string();
    let selected: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();

    // Paths recorded in the real index and paths with staged content. An
    // intent-to-add entry is in the index but has no staged content, so it must
    // be committed from the working tree rather than as an empty blob.
    let indexed_out = runner
        .run_read(repo_path, &["ls-files", "-z", "--stage"])
        .await?;
    let mut indexed_paths = Vec::new();
    for entry in indexed_out.stdout.split(|&b| b == 0) {
        if entry.is_empty() {
            continue;
        }
        if let Some(tab) = entry.iter().position(|&b| b == b'\t') {
            indexed_paths.push(String::from_utf8_lossy(&entry[tab + 1..]).to_string());
        }
    }
    let staged_out = runner
        .run_read(repo_path, &["diff", "--cached", "--name-only", "-z"])
        .await?;
    let staged_paths: std::collections::HashSet<String> = staged_out
        .stdout
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).to_string())
        .collect();
    let indexed_set: std::collections::HashSet<&str> =
        indexed_paths.iter().map(String::as_str).collect();

    let real_index = git_dir.join("index");
    if real_index.exists() {
        fs::copy(&real_index, temp_index).map_err(AppError::io)?;
    }

    // Drop everything the user did not select, plus selected intent-to-add
    // entries that have no staged content to preserve.
    let remove_paths: Vec<&str> = indexed_paths
        .iter()
        .map(String::as_str)
        .filter(|p| !selected.contains(*p) || !staged_paths.contains(*p))
        .collect();
    let mut chunk: Vec<&str> = Vec::new();
    let mut chunk_bytes = 0usize;
    for path in remove_paths {
        if !chunk.is_empty() && chunk_bytes + path.len() > 32 * 1024 {
            run_update_index_remove(runner, repo_path, &temp_index_str, &chunk).await?;
            chunk.clear();
            chunk_bytes = 0;
        }
        chunk.push(path);
        chunk_bytes += path.len() + 1;
    }
    if !chunk.is_empty() {
        run_update_index_remove(runner, repo_path, &temp_index_str, &chunk).await?;
    }

    // Selected paths that have no staged content are committed as they are in
    // the working tree (untracked files, intent-to-add entries, directories).
    let add_paths: Vec<&str> = paths
        .iter()
        .map(String::as_str)
        .filter(|p| !indexed_set.contains(*p) || !staged_paths.contains(*p))
        .collect();
    if !add_paths.is_empty() {
        let mut add_args = vec!["add", "--"];
        add_args.extend(add_paths);
        let out = runner
            .run_env(
                Some(repo_path),
                &add_args,
                30,
                true,
                &[
                    ("GIT_INDEX_FILE", &temp_index_str),
                    ("GIT_LITERAL_PATHSPECS", "1"),
                ],
            )
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    }

    // No pathspecs: the tree is exactly the temporary index we built, and
    // `git commit` runs the configured hooks and signing for the root commit.
    let mut commit_args: Vec<&str> = author_args.iter().map(String::as_str).collect();
    commit_args.extend_from_slice(&["commit", "-m", summary]);
    if no_verify {
        commit_args.push("--no-verify");
    }
    let body_str;
    if let Some(b) = body {
        if !b.trim().is_empty() {
            body_str = b.to_string();
            commit_args.push("-m");
            commit_args.push(&body_str);
        }
    }
    let trailer_str;
    if let Some(t) = trailer_block {
        trailer_str = t.to_string();
        commit_args.push("-m");
        commit_args.push(&trailer_str);
    }

    let out = runner
        .run_env(
            Some(repo_path),
            &commit_args,
            60,
            true,
            &[("GIT_INDEX_FILE", &temp_index_str)],
        )
        .await?;
    if !out.success() {
        let exit_code = out.status.code();
        return Err(commit_failure(runner, repo_path, out.stderr, no_verify, exit_code).await);
    }

    Ok(())
}

/// Extra options the commit composer can attach to a commit.
#[derive(Debug, Clone, Default)]
pub struct CommitExtras {
    /// Fully formatted trailer lines, e.g. `Signed-off-by: Ada <ada@example.com>`.
    pub trailers: Vec<String>,
    /// Create the commit even when it changes no files
    /// (`git commit --allow-empty`).
    pub allow_empty: bool,
}

/// Commit with the repository's configured identity.
pub async fn commit(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    co_authors: &[String],
) -> Result<CommitSummary, AppError> {
    commit_with_author(runner, repo_path, paths, summary, body, co_authors, None).await
}

/// Commit with an optional one-off author that applies to this commit only.
pub async fn commit_with_author(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    co_authors: &[String],
    author: Option<&CommitAuthor>,
) -> Result<CommitSummary, AppError> {
    commit_with_extras(
        runner,
        repo_path,
        paths,
        summary,
        body,
        co_authors,
        author,
        &CommitExtras::default(),
    )
    .await
}

/// Commit with a one-off author and extra composer options (trailers, empty
/// commits).
#[allow(clippy::too_many_arguments)]
pub async fn commit_with_extras(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    co_authors: &[String],
    author: Option<&CommitAuthor>,
    extras: &CommitExtras,
) -> Result<CommitSummary, AppError> {
    commit_with_options_and_extras(
        runner, repo_path, paths, summary, body, co_authors, author, extras, false,
    )
    .await
}

/// Commit with every option, including an explicit hook bypass.
///
/// `no_verify = true` adds `--no-verify` to `git commit` (skips pre-commit and
/// commit-msg hooks; signing still runs). The caller must have obtained an
/// explicit user confirmation before enabling it.
#[allow(clippy::too_many_arguments)]
pub async fn commit_with_options(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    co_authors: &[String],
    author: Option<&CommitAuthor>,
    no_verify: bool,
) -> Result<CommitSummary, AppError> {
    commit_with_options_and_extras(
        runner,
        repo_path,
        paths,
        summary,
        body,
        co_authors,
        author,
        &CommitExtras::default(),
        no_verify,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn commit_with_options_and_extras(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    co_authors: &[String],
    author: Option<&CommitAuthor>,
    extras: &CommitExtras,
    no_verify: bool,
) -> Result<CommitSummary, AppError> {
    if summary.trim().is_empty() {
        return Err(AppError::other("Commit summary cannot be empty"));
    }

    if paths.is_empty() && !extras.allow_empty {
        return Err(AppError::other("No files selected for commit"));
    }

    // Validate the optional one-off author before touching the index so a typo
    // never leaves a half-staged tree behind.
    let author = match author {
        Some(author) => Some(author.validated()?),
        None => None,
    };
    let author_args = author
        .as_ref()
        .map(CommitAuthor::config_args)
        .unwrap_or_default();

    // Validate the co-author selection and compute the trailer paragraph BEFORE
    // touching the index, so an invalid entry never stages anything.
    //
    // The block is derived from the exact message that will be committed (summary
    // plus body). If the user already typed a `Co-authored-by:` trailer by hand,
    // `co_author_trailer_block` returns only the entries that are still missing,
    // which also makes this idempotent when a commit is amended.
    let existing_message = match body {
        Some(b) if !b.trim().is_empty() => format!("{}\n\n{}", summary, b),
        _ => summary.to_string(),
    };
    let trailer_block = crate::git::coauthors::merged_trailer_block(
        &existing_message,
        co_authors,
        &extras.trailers,
    )?;

    // Acquire per-repo mutex across the entire staging & commit operation
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    // Fail with an actionable message instead of git's raw "Author identity
    // unknown" error, and do it before staging anything. A one-off author
    // overrides the config, so the check is unnecessary in that case.
    if author.is_none() {
        ensure_commit_identity(runner, repo_path).await?;
    }

    // Never let an unresolved conflict reach git as a raw "unmerged" error.
    let conflicts = unmerged_paths(runner, repo_path).await?;
    if !conflicts.is_empty() {
        return Err(AppError::conflict(unmerged_message(
            "Cannot commit while files still have conflicts. Resolve them, then try again.",
            &conflicts,
        )));
    }

    // An empty commit changes no files, so there is no index to reconcile:
    // plain `git commit --allow-empty` runs hooks and signing like any other
    // commit. `--allow-empty` is deliberately not combined with the pathspec
    // flows below; the composer only offers it when nothing is selected.
    if extras.allow_empty && paths.is_empty() {
        // `--only` with no pathspec keeps any pre-staged index entries out of
        // the commit, so "empty" really records only the message and leaves
        // the index (and working tree) untouched.
        let mut commit_args: Vec<&str> = author_args.iter().map(String::as_str).collect();
        commit_args.extend_from_slice(&["commit", "--allow-empty", "--only", "-m", summary]);
        if no_verify {
            commit_args.push("--no-verify");
        }
        let body_str;
        if let Some(b) = body {
            if !b.trim().is_empty() {
                body_str = b.to_string();
                commit_args.push("-m");
                commit_args.push(&body_str);
            }
        }
        let trailer_str;
        if let Some(t) = &trailer_block {
            trailer_str = t.clone();
            commit_args.push("-m");
            commit_args.push(&trailer_str);
        }

        let out = runner.run_write(repo_path, &commit_args, 60).await?;
        if !out.success() {
            let exit_code = out.status.code();
            return Err(commit_failure(runner, repo_path, out.stderr, no_verify, exit_code).await);
        }
        return latest_head_summary(runner, repo_path).await;
    }

    // Check if HEAD exists
    let has_head = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD"])
        .await
        .map(|o| o.success())
        .unwrap_or(false);

    if has_head {
        // Find which selected paths are untracked and detect renames (R05)
        let status_out = runner
            .run_read(
                repo_path,
                &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
            )
            .await?;

        let mut untracked_in_paths = Vec::new();
        let mut paths_to_commit: Vec<String> = paths.to_vec();
        // Staged paths (new path -> optional original path, for renames).
        let mut staged_paths: std::collections::HashMap<String, Option<String>> =
            std::collections::HashMap::new();

        let raw_parts: Vec<&[u8]> = status_out.stdout.split(|&b| b == 0).collect();
        let mut i = 0;
        while i < raw_parts.len() {
            let part = raw_parts[i];
            if part.is_empty() {
                i += 1;
                continue;
            }

            if part.starts_with(b"? ") {
                let un_path = String::from_utf8_lossy(&part[2..]).to_string();
                if paths.contains(&un_path) {
                    untracked_in_paths.push(un_path);
                }
                i += 1;
            } else if part.starts_with(b"2 ") {
                // Rename entry in porcelain v2: header contains <path>, next part contains <origPath>
                // Format: 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\0<origPath>\0
                let line = String::from_utf8_lossy(part);
                if let Some(path) = porcelain_v2_path(&line, 9) {
                    if i + 1 < raw_parts.len() {
                        let orig_path = String::from_utf8_lossy(raw_parts[i + 1]).to_string();
                        let xy = line.as_bytes().get(2).copied().unwrap_or(b'.');
                        if xy != b'.' {
                            staged_paths.insert(path.to_string(), Some(orig_path.clone()));
                        }
                        if paths.contains(&path.to_string())
                            && !paths_to_commit.contains(&orig_path)
                        {
                            paths_to_commit.push(orig_path);
                        }
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            } else if part.starts_with(b"1 ") {
                let line = String::from_utf8_lossy(part);
                if let Some(path) = porcelain_v2_path(&line, 8) {
                    if line.as_bytes().get(2).copied().unwrap_or(b'.') != b'.' {
                        staged_paths.insert(path.to_string(), None);
                    }
                }
                i += 1;
            } else {
                // Unmerged ("u ") and unrelated entries hold no staging.
                i += 1;
            }
        }

        // If any selected path has staged content, commit the index state for
        // that path. `git commit --only` would otherwise replace it with the
        // full working-tree content and silently include unstaged lines.
        let selected_staged: Vec<String> = paths
            .iter()
            .filter(|p| staged_paths.contains_key(*p))
            .cloned()
            .collect();
        if !selected_staged.is_empty() {
            let git_dir = get_real_git_dir(runner, repo_path).await?;
            return commit_using_temp_index(
                runner,
                repo_path,
                &git_dir,
                paths,
                &paths_to_commit,
                &staged_paths,
                summary,
                body,
                trailer_block.as_deref(),
                &author_args,
                no_verify,
            )
            .await;
        }

        // For untracked selected files, mark them intent-to-add literally so git commit --only recognises them
        if !untracked_in_paths.is_empty() {
            let mut add_args = vec!["add", "-N", "--"];
            for p in &untracked_in_paths {
                add_args.push(p);
            }
            let add_out = runner.run_write_literal(repo_path, &add_args, 20).await?;
            if !add_out.success() {
                return Err(AppError::other(add_out.stderr));
            }
        }

        // Commit using --only -- <paths_to_commit> with literal pathspecs
        let mut commit_args: Vec<&str> = author_args.iter().map(String::as_str).collect();
        commit_args.extend_from_slice(&["commit", "-m", summary]);
        if no_verify {
            commit_args.push("--no-verify");
        }
        let body_str;
        if let Some(b) = body {
            if !b.trim().is_empty() {
                body_str = b.to_string();
                commit_args.push("-m");
                commit_args.push(&body_str);
            }
        }
        // Co-author trailers land as their own paragraph: blank line before them,
        // one entry per line.
        let trailer_str;
        if let Some(t) = &trailer_block {
            trailer_str = t.clone();
            commit_args.push("-m");
            commit_args.push(&trailer_str);
        }
        commit_args.push("--only");
        commit_args.push("--");
        for p in &paths_to_commit {
            commit_args.push(p);
        }

        let commit_res = runner.run_write_literal(repo_path, &commit_args, 60).await;
        match commit_res {
            Ok(out) if out.success() => {}
            Ok(out) => {
                // Roll back intent-to-add if commit failed so index remains intact
                if !untracked_in_paths.is_empty() {
                    let mut reset_args = vec!["reset", "HEAD", "--"];
                    for p in &untracked_in_paths {
                        reset_args.push(p);
                    }
                    let _ = runner.run_write_literal(repo_path, &reset_args, 20).await;
                }
                let exit_code = out.status.code();
                return Err(
                    commit_failure(runner, repo_path, out.stderr, no_verify, exit_code).await,
                );
            }
            Err(e) => {
                if !untracked_in_paths.is_empty() {
                    let mut reset_args = vec!["reset", "HEAD", "--"];
                    for p in &untracked_in_paths {
                        reset_args.push(p);
                    }
                    let _ = runner.run_write_literal(repo_path, &reset_args, 20).await;
                }
                return Err(e);
            }
        }
    } else {
        // Initial / root commit (unborn branch). Commit a temporary index that
        // contains exactly the selected paths so `git commit` runs the user's
        // hooks and signing configuration, like any other commit (R04).
        let git_dir = get_real_git_dir(runner, repo_path).await?;
        let temp_index = git_dir.join(format!("vantage-index-{}", uuid::Uuid::new_v4().simple()));

        let root_result = commit_root_using_temp_index(
            runner,
            repo_path,
            &git_dir,
            &temp_index,
            paths,
            summary,
            body,
            trailer_block.as_deref(),
            &author_args,
            no_verify,
        )
        .await;
        remove_temp_index(&temp_index);
        root_result?;

        // Reconcile the real index with the new HEAD for the selected paths
        // only: they now look committed, while unselected staged entries and
        // any unstaged working-tree lines are left untouched.
        let mut reset_args = vec!["reset", "-q", "HEAD", "--"];
        for p in paths {
            reset_args.push(p.as_str());
        }
        let _ = runner.run_write_literal(repo_path, &reset_args, 30).await;
    }

    // Return latest commit summary
    let log_out = runner
        .run_read(
            repo_path,
            &[
                "log",
                "-1",
                "--format=%H%x1f%an%x1f%ae%x1f%aI%x1f%P%x1f%s%x1f%b%x1e",
                "--shortstat",
                "HEAD",
            ],
        )
        .await?;

    let commits = crate::git::log::parse_log_output(
        &log_out.stdout_string(),
        &std::collections::HashSet::new(),
    );
    commits
        .into_iter()
        .next()
        .ok_or_else(|| AppError::other("Failed to get commit summary after commit"))
}

/// Amend HEAD, optionally folding in the selected paths. Creates a backup ref
/// first so the rewrite is always recoverable from Recovery. Author date is
/// left untouched (git's `--amend` default); we deliberately do not pass
/// `--reset-author`. An empty `paths` slice performs a message/body-only amend.
///
/// `body` follows the same rule as the UI composer: `None` keeps the body the
/// commit already has, `Some("")` clears it, and `Some(text)` replaces it.
pub async fn amend_commit(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
) -> Result<CommitSummary, AppError> {
    amend_commit_with_author(runner, repo_path, paths, summary, body, None).await
}

/// Amend with an optional one-off author, applied to this rewrite only.
pub async fn amend_commit_with_author(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    author: Option<&CommitAuthor>,
) -> Result<CommitSummary, AppError> {
    amend_commit_with_options(runner, repo_path, paths, summary, body, author, false).await
}

/// Amend with every option, including an explicit hook bypass.
pub async fn amend_commit_with_options(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
    summary: &str,
    body: Option<&str>,
    author: Option<&CommitAuthor>,
    no_verify: bool,
) -> Result<CommitSummary, AppError> {
    if summary.trim().is_empty() {
        return Err(AppError::other("Commit summary cannot be empty"));
    }

    let author = match author {
        Some(author) => Some(author.validated()?),
        None => None,
    };
    let author_args = author
        .as_ref()
        .map(CommitAuthor::config_args)
        .unwrap_or_default();
    // `git commit --amend` keeps the original author even when `-c user.name`
    // changes. An explicit override therefore needs `--author`, while the
    // committer identity still comes from the `-c` args above.
    let amend_author = author.as_ref().map(|a| format!("{} <{}>", a.name, a.email));

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_operation_in_progress(runner, repo_path).await?;

    if author.is_none() {
        ensure_commit_identity(runner, repo_path).await?;
    }

    let head_out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD"])
        .await?;
    if !head_out.success() {
        return Err(AppError::other("There are no commits to amend yet."));
    }
    let old_head = head_out.stdout_string().trim().to_string();
    let old_short: String = old_head.chars().take(7).collect();

    // `git commit --amend -m <subject>` replaces the whole message, so an
    // unspecified body must be read from HEAD before the rewrite. `Some("")`
    // stays an explicit request to clear it.
    let original_body = if body.is_none() {
        let output = runner
            .run_read(repo_path, &["log", "-1", "--format=%b"])
            .await?;
        let text = output.stdout_string();
        let text = text.trim_end_matches('\n').to_string();
        (!text.trim().is_empty()).then_some(text)
    } else {
        None
    };

    // Backup the pre-amend commit before rewriting it.
    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}-amend", backup_id);
    let update_res = runner
        .run_write(repo_path, &["update-ref", &backup_ref, &old_head], 20)
        .await?;
    if !update_res.success() {
        return Err(AppError::other("Failed to create backup ref before amend"));
    }

    // Stage selected untracked files as intent-to-add so `--only` recognises
    // them, and pull in the origin side of any selected renames.
    let mut paths_to_commit: Vec<String> = paths.to_vec();
    let mut untracked_in_paths: Vec<String> = Vec::new();

    if !paths.is_empty() {
        let status_out = runner
            .run_read(
                repo_path,
                &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
            )
            .await?;

        let raw_parts: Vec<&[u8]> = status_out.stdout.split(|&b| b == 0).collect();
        let mut i = 0;
        while i < raw_parts.len() {
            let part = raw_parts[i];
            if part.is_empty() {
                i += 1;
                continue;
            }

            if part.starts_with(b"? ") {
                let un_path = String::from_utf8_lossy(&part[2..]).to_string();
                if paths.contains(&un_path) {
                    untracked_in_paths.push(un_path);
                }
                i += 1;
            } else if part.starts_with(b"2 ") {
                let line = String::from_utf8_lossy(part);
                let tokens: Vec<&str> = line.split(' ').collect();
                if tokens.len() >= 9 && i + 1 < raw_parts.len() {
                    let path = tokens[tokens.len() - 1].to_string();
                    let orig_path = String::from_utf8_lossy(raw_parts[i + 1]).to_string();
                    if paths.contains(&path) && !paths_to_commit.contains(&orig_path) {
                        paths_to_commit.push(orig_path);
                    }
                    i += 2;
                    continue;
                }
                i += 1;
            } else {
                i += 1;
            }
        }

        if !untracked_in_paths.is_empty() {
            let mut add_args = vec!["add", "-N", "--"];
            for p in &untracked_in_paths {
                add_args.push(p);
            }
            let add_out = runner.run_write_literal(repo_path, &add_args, 20).await?;
            if !add_out.success() {
                return Err(AppError::other(add_out.stderr));
            }
        }
    }

    let mut commit_args: Vec<&str> = author_args.iter().map(String::as_str).collect();
    commit_args.extend_from_slice(&["commit", "--amend", "-m", summary]);
    if no_verify {
        commit_args.push("--no-verify");
    }
    if let Some(spec) = &amend_author {
        commit_args.push("--author");
        commit_args.push(spec);
    }
    let body_to_write = match body {
        Some(b) if b.trim().is_empty() => None,
        Some(b) => Some(b.to_string()),
        None => original_body,
    };
    if let Some(b) = &body_to_write {
        commit_args.push("-m");
        commit_args.push(b);
    }
    // Message-only amend leaves the index untouched; otherwise limit the amend
    // to the explicitly selected paths.
    if !paths.is_empty() {
        commit_args.push("--only");
        commit_args.push("--");
        for p in &paths_to_commit {
            commit_args.push(p);
        }
    }

    let commit_res = runner.run_write_literal(repo_path, &commit_args, 60).await;
    match commit_res {
        Ok(out) if out.success() => {}
        Ok(out) => {
            if !untracked_in_paths.is_empty() {
                let mut reset_args = vec!["reset", "HEAD", "--"];
                for p in &untracked_in_paths {
                    reset_args.push(p);
                }
                let _ = runner.run_write_literal(repo_path, &reset_args, 20).await;
            }
            let exit_code = out.status.code();
            return Err(commit_failure(runner, repo_path, out.stderr, no_verify, exit_code).await);
        }
        Err(e) => {
            if !untracked_in_paths.is_empty() {
                let mut reset_args = vec!["reset", "HEAD", "--"];
                for p in &untracked_in_paths {
                    reset_args.push(p);
                }
                let _ = runner.run_write_literal(repo_path, &reset_args, 20).await;
            }
            return Err(e);
        }
    }

    let record = BackupRecord {
        id: format!("{}-amend", backup_id),
        kind: "amend".to_string(),
        head_sha: Some(old_head),
        stash_sha: None,
        paths: Vec::new(),
        untracked_dir: None,
        created_at: Utc::now().to_rfc3339(),
        description: format!("Amended commit {}", old_short),
    };
    save_backup_record(runner, repo_path, &record).await?;

    read_commit_summary(runner, repo_path, "HEAD").await
}

/// Result of undoing the last commit: the removed commit, where its backup
/// lives, and a human message for the toast.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoCommitResult {
    pub undone: CommitSummary,
    pub backup_ref: String,
    pub message: String,
}

/// Pure helper so the wording of the undo outcome is unit-tested and shared.
pub fn undo_success_message(short: &str, subject: &str) -> String {
    format!(
        "Undid commit {} ({}). Its changes are staged and the message is ready to re-commit.",
        short, subject
    )
}

/// Check out `sha` directly, leaving HEAD detached at that commit.
///
/// A merge/rebase/cherry-pick/revert in progress is refused first: checking
/// out mid-operation would strand its state. Dirty-tree handling is git's own
/// ([`DirtyAction::Bring`]): changes are carried across when git can, and when
/// they would be overwritten git's message is surfaced as [`AppError::Dirty`]
/// without discarding anything.
pub async fn checkout_commit(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
) -> Result<(), AppError> {
    ensure_no_operation_in_progress(runner, repo_path).await?;
    crate::git::refs::checkout_target(
        runner,
        repo_path,
        sha,
        crate::git::refs::DirtyAction::Bring,
        None,
        false,
    )
    .await
    .map(|_| ())
}

/// `reset --soft HEAD~1`: move the branch back one commit while keeping the
/// undone changes in the index and working tree, so nothing is lost and the
/// commit can be re-created. A backup ref of the removed commit is saved first.
pub async fn undo_last_commit(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<UndoCommitResult, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_operation_in_progress(runner, repo_path).await?;

    let head_out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD"])
        .await?;
    if !head_out.success() {
        return Err(AppError::other("There are no commits to undo yet."));
    }
    let old_head = head_out.stdout_string().trim().to_string();

    let parent_out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD~1"])
        .await?;
    if !parent_out.success() {
        return Err(AppError::other(
            "Cannot undo the initial commit — there is no earlier commit to reset to.",
        ));
    }

    // Undoing a published commit rewrites history every clone already has.
    // Refuse it here, inside the lock, so no caller can bypass the check.
    if check_pushed(runner, repo_path, &old_head)
        .await
        .unwrap_or(false)
    {
        return Err(AppError::new(
            "Pushed",
            "This commit is already on the remote. Undoing it would rewrite published \
             history - revert it instead.",
        ));
    }

    let undone = read_commit_summary(runner, repo_path, "HEAD").await?;

    // Backup the commit we are about to remove so it is never silently lost.
    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}-undo", backup_id);
    let update_res = runner
        .run_write(repo_path, &["update-ref", &backup_ref, &old_head], 20)
        .await?;
    if !update_res.success() {
        return Err(AppError::other("Failed to create backup ref before undo"));
    }

    let out = runner
        .run_write(repo_path, &["reset", "--soft", "HEAD~1"], 30)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }

    let record = BackupRecord {
        id: format!("{}-undo", backup_id),
        kind: "undo".to_string(),
        head_sha: Some(old_head),
        stash_sha: None,
        paths: Vec::new(),
        untracked_dir: None,
        created_at: Utc::now().to_rfc3339(),
        description: format!("Undo commit {}", undone.short),
    };
    save_backup_record(runner, repo_path, &record).await?;

    Ok(UndoCommitResult {
        message: undo_success_message(&undone.short, &undone.subject),
        backup_ref,
        undone,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartialAction {
    Stage,
    Unstage,
    Discard,
}

/// Partial operations only accept repository-relative paths. Reject absolute
/// paths and parent traversal so a malformed IPC call cannot touch files
/// outside the repository.
pub(crate) fn validate_relative_path(path: &str) -> Result<(), AppError> {
    let p = Path::new(path);
    if path.is_empty() || p.is_absolute() {
        return Err(AppError::other("Invalid file path for a partial operation"));
    }
    for component in p.components() {
        if matches!(component, std::path::Component::ParentDir) {
            return Err(AppError::other("Invalid file path for a partial operation"));
        }
    }
    Ok(())
}

async fn has_head(runner: &GitRunner, repo_path: &Path) -> bool {
    runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD"])
        .await
        .map(|o| o.success())
        .unwrap_or(false)
}

async fn ensure_no_conflicts(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    if out
        .stdout
        .split(|b| *b == 0)
        .any(|part| part.starts_with(b"u "))
    {
        return Err(AppError::conflict(
            "Resolve the conflicted files before staging or discarding individual lines.",
        ));
    }
    Ok(())
}

async fn path_is_tracked(
    runner: &GitRunner,
    repo_path: &Path,
    path: &str,
) -> Result<bool, AppError> {
    let out = runner
        .run_read_literal(repo_path, &["ls-files", "--error-unmatch", "--", path])
        .await?;
    Ok(out.success())
}

/// Run the authoritative diff for the tree we are about to modify.
/// `staged` selects HEAD→index; otherwise index→worktree.
async fn partial_diff(
    runner: &GitRunner,
    repo_path: &Path,
    path: &str,
    staged: bool,
    ignore_whitespace: bool,
) -> Result<Vec<u8>, AppError> {
    let head = has_head(runner, repo_path).await;
    let mut args = vec!["diff"];
    if staged {
        args.push("--cached");
    }
    args.extend_from_slice(&["-U0", "-M", "--no-color", "--no-ext-diff"]);
    if ignore_whitespace {
        args.push("-w");
    }
    if staged && head {
        args.push("HEAD");
    }
    args.push("--");
    args.push(path);

    let out = runner.run_read_literal(repo_path, &args).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    if !out.stdout.is_empty() || staged {
        return Ok(out.stdout);
    }

    // An untracked file has no index entry, so `git diff` is empty. Show it as
    // a new-file diff. Do not do this for tracked files that simply have no
    // unstaged changes (that would fake an entire-file addition).
    let full_path = repo_path.join(path);
    if full_path.exists() && !path_is_tracked(runner, repo_path, path).await? {
        let mut no_index_args = vec!["diff", "--no-index", "-U0", "--no-color", "--no-ext-diff"];
        if ignore_whitespace {
            no_index_args.push("-w");
        }
        no_index_args.push("--");
        no_index_args.push("/dev/null");
        no_index_args.push(path);
        let no_index = runner.run_read(repo_path, &no_index_args).await?;
        // `git diff --no-index` exits with 1 when files differ; stdout is the
        // patch we want.
        if !no_index.stdout.is_empty() {
            return Ok(no_index.stdout);
        }
    }

    Ok(Vec::new())
}

async fn apply_patch_bytes(
    runner: &GitRunner,
    repo_path: &Path,
    patch: &[u8],
    reverse: bool,
    cached: bool,
) -> Result<(), AppError> {
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let patch_path = git_dir.join(format!(
        "vantage-patch-{}.patch",
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&patch_path, patch)?;
    let patch_arg = patch_path.to_string_lossy().to_string();

    let build_args = |check: bool| {
        let mut args = vec!["apply", "--unidiff-zero", "--whitespace=nowarn"];
        if cached {
            args.push("--cached");
        }
        if reverse {
            args.push("--reverse");
        }
        if check {
            args.push("--check");
        }
        args.push(&patch_arg);
        args
    };

    // Check first so we can give a precise, reassuring error. `git apply`
    // itself is all-or-nothing, so no partial application is possible.
    let check_args = build_args(true);
    let check = runner.run_write(repo_path, &check_args, 30).await;
    let check = match check {
        Ok(out) => out,
        Err(e) => {
            let _ = fs::remove_file(&patch_path);
            return Err(e);
        }
    };
    if !check.success() {
        let _ = fs::remove_file(&patch_path);
        return Err(AppError::other(format!(
            "Cannot apply the selected lines because the index or working tree changed since the diff was shown. Nothing was changed. {}",
            check.stderr.trim()
        )));
    }

    let apply_args = build_args(false);
    let applied = runner.run_write(repo_path, &apply_args, 30).await;
    let _ = fs::remove_file(&patch_path);
    let applied = applied?;
    if !applied.success() {
        return Err(AppError::other(format!(
            "Git could not apply the selected lines. Nothing was changed. {}",
            applied.stderr.trim()
        )));
    }
    Ok(())
}

/// Snapshot the file before a line-level discard. This mirrors the file-level
/// discard backup: tracked changes go into a stash referenced by
/// `refs/vantage/backup/*`, untracked (or root-commit) files are copied into
/// `.git/vantage-trash/<id>` with a manifest.
async fn create_line_discard_backup(
    runner: &GitRunner,
    repo_path: &Path,
    path: &str,
    line_count: usize,
) -> Result<(BackupRecord, String), AppError> {
    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}", backup_id);

    let status_out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    let is_untracked = status_out
        .stdout
        .split(|b| *b == 0)
        .any(|part| part.starts_with(b"? ") && String::from_utf8_lossy(&part[2..]) == path);

    let head_exists = has_head(runner, repo_path).await;
    let mut stash_sha = None;
    let mut untracked_dir = None;

    if !is_untracked && head_exists {
        let stash_out = runner
            .run_write(repo_path, &["stash", "create"], 30)
            .await?;
        let sha = stash_out.stdout_string().trim().to_string();
        if sha.is_empty() {
            return Err(AppError::other(
                "Could not create a backup before discarding lines. Nothing was changed.",
            ));
        }
        let update = runner
            .run_write(repo_path, &["update-ref", &backup_ref, &sha], 20)
            .await?;
        if !update.success() {
            return Err(AppError::other(
                "Could not record the discard backup. Nothing was changed.",
            ));
        }
        stash_sha = Some(sha);
    } else {
        let git_dir = get_real_git_dir(runner, repo_path).await?;
        let trash_dir = git_dir.join("vantage-trash").join(&backup_id);
        let dest = trash_dir.join("files").join(path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(AppError::io)?;
        }
        let src = repo_path.join(path);
        fs::copy(&src, &dest).map_err(AppError::io)?;
        let manifest = serde_json::to_string_pretty(&vec![path.to_string()])?;
        fs::write(trash_dir.join("manifest.json"), manifest).map_err(AppError::io)?;
        untracked_dir = Some(backup_id.clone());
    }

    let record = BackupRecord {
        id: backup_id.clone(),
        kind: "discard".to_string(),
        head_sha: None,
        stash_sha,
        paths: vec![path.to_string()],
        untracked_dir,
        created_at: Utc::now().to_rfc3339(),
        description: format!(
            "Discarded {} line{} from {}",
            line_count,
            if line_count == 1 { "" } else { "s" },
            path
        ),
    };

    save_backup_record(runner, repo_path, &record).await?;

    Ok((record, backup_ref))
}

async fn remove_line_discard_backup(
    runner: &GitRunner,
    repo_path: &Path,
    record: &BackupRecord,
    backup_ref: &str,
) {
    let _ = runner
        .run_write(repo_path, &["update-ref", "-d", backup_ref], 10)
        .await;
    if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
        let _ = fs::remove_file(
            git_dir
                .join("vantage-backups")
                .join(format!("{}.json", record.id)),
        );
        if let Some(trash_id) = &record.untracked_dir {
            let _ = fs::remove_dir_all(git_dir.join("vantage-trash").join(trash_id));
        }
    }
}

/// Stage, unstage, or discard selected lines in one file.
///
/// The entire operation runs under the repository write lock. The patch is
/// synthesized from a freshly generated diff, checked with `git apply
/// --check`, and then applied atomically. On any failure nothing is modified.
pub async fn partial_lines(
    runner: &GitRunner,
    repo_path: &Path,
    path: &str,
    selection: &[SelectedLine],
    action: PartialAction,
    ignore_whitespace: bool,
) -> Result<Option<BackupInfo>, AppError> {
    validate_relative_path(path)?;
    if selection.is_empty() {
        return Err(AppError::other("No lines selected"));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_conflicts(runner, repo_path).await?;

    let staged_source = action == PartialAction::Unstage;
    let raw = partial_diff(runner, repo_path, path, staged_source, ignore_whitespace).await?;
    if raw.is_empty() {
        return Err(AppError::other(
            "No changes for this file in the selected view. Refresh the diff and try again.",
        ));
    }

    let target = match action {
        PartialAction::Stage => PatchTarget::Stage,
        PartialAction::Unstage => PatchTarget::Unstage,
        PartialAction::Discard => PatchTarget::Discard,
    };
    let synthesized = synthesize(&raw, selection, target)?;

    match synthesized {
        Synthesized::ResetIndex => {
            let head = has_head(runner, repo_path).await;
            let args = if head {
                vec!["reset", "-q", "HEAD", "--", path]
            } else {
                vec!["rm", "-q", "--cached", "--", path]
            };
            let out = runner.run_write_literal(repo_path, &args, 20).await?;
            if !out.success() {
                return Err(AppError::other(out.stderr));
            }
            Ok(None)
        }
        Synthesized::AddFile(patch) => {
            // Creating a partial index entry cannot be done by reversing a
            // deletion patch, so this synthesized new-file patch is applied
            // forward.
            apply_patch_bytes(runner, repo_path, &patch, false, true).await?;
            Ok(None)
        }
        Synthesized::Patch(patch) => {
            if action != PartialAction::Discard {
                // Unstage applies the HEAD→index patch in reverse so exactly
                // the selected lines leave the index.
                let reverse = action == PartialAction::Unstage;
                apply_patch_bytes(runner, repo_path, &patch, reverse, true).await?;
                return Ok(None);
            }

            let line_count = selection
                .iter()
                .filter(|s| {
                    s.kind == crate::state::LineKind::Add || s.kind == crate::state::LineKind::Del
                })
                .count();

            // Validate that the worktree patch applies before creating a
            // backup, then apply it. The backup is rolled back if Git refuses
            // the patch after the check (e.g. an external writer won the race).
            let git_dir = get_real_git_dir(runner, repo_path).await?;
            let patch_path = git_dir.join(format!(
                "vantage-patch-{}.patch",
                uuid::Uuid::new_v4().simple()
            ));
            fs::write(&patch_path, &patch)?;
            let patch_arg = patch_path.to_string_lossy().to_string();
            let check_args = vec![
                "apply",
                "--unidiff-zero",
                "--whitespace=nowarn",
                "--reverse",
                "--check",
                patch_arg.as_str(),
            ];
            let check = runner.run_write(repo_path, &check_args, 30).await;
            let _ = fs::remove_file(&patch_path);
            let check = check?;
            if !check.success() {
                return Err(AppError::other(format!(
                    "Cannot discard the selected lines because the file changed since the diff was shown. Nothing was changed. {}",
                    check.stderr.trim()
                )));
            }

            let (record, backup_ref) =
                create_line_discard_backup(runner, repo_path, path, line_count).await?;

            if let Err(e) = apply_patch_bytes(runner, repo_path, &patch, true, false).await {
                remove_line_discard_backup(runner, repo_path, &record, &backup_ref).await;
                return Err(e);
            }

            Ok(Some(BackupInfo {
                r#ref: backup_ref,
                created_at: record.created_at,
                kind: record.kind,
                description: record.description,
            }))
        }
    }
}

pub async fn discard(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
) -> Result<BackupInfo, AppError> {
    if paths.is_empty() {
        return Err(AppError::other("No files selected for discard"));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}", backup_id);

    // 1. Separate tracked vs untracked using porcelain v2 with untracked-files=all (R22)
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();

    let status_out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;

    let parts: Vec<&[u8]> = status_out.stdout.split(|&b| b == 0).collect();
    for p in paths {
        let mut is_untracked = false;
        for part in &parts {
            if part.starts_with(b"? ") {
                let un_path = String::from_utf8_lossy(&part[2..]);
                if un_path == *p {
                    is_untracked = true;
                    break;
                }
            }
        }
        if is_untracked {
            untracked.push(p.clone());
        } else {
            tracked.push(p.clone());
        }
    }

    // 2. If there are tracked changes, create stash snapshot of tracked state
    let mut stash_sha_opt = None;
    if !tracked.is_empty() {
        let stash_out = runner
            .run_write(repo_path, &["stash", "create"], 30)
            .await?;
        let sha = stash_out.stdout_string().trim().to_string();
        if !sha.is_empty() {
            let update_res = runner
                .run_write(repo_path, &["update-ref", &backup_ref, &sha], 20)
                .await?;
            if !update_res.success() {
                return Err(AppError::other("Failed to record discard backup ref"));
            }
            stash_sha_opt = Some(sha);
        }

        // Discard tracked paths literally (R02)
        let mut checkout_args = vec!["checkout", "HEAD", "--"];
        for t in &tracked {
            checkout_args.push(t.as_str());
        }
        let out = runner
            .run_write_literal(repo_path, &checkout_args, 20)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    }

    // 3. Move untracked files to <real_git_dir>/relay-trash/<backup_id> (R09)
    let mut untracked_dir_opt = None;
    if !untracked.is_empty() {
        let git_dir = get_real_git_dir(runner, repo_path).await?;
        let trash_dir = git_dir.join("vantage-trash").join(&backup_id);
        let trash_files_dir = trash_dir.join("files");

        for u in &untracked {
            let src = repo_path.join(u);
            let dest = trash_files_dir.join(u);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(AppError::io)?;
            }
            if fs::rename(&src, &dest).is_err() {
                // If rename fails (e.g. cross-device), fallback to copy and delete
                fs::copy(&src, &dest).map_err(AppError::io)?;
                let _ = fs::remove_file(&src);
            }
        }

        let manifest_file = trash_dir.join("manifest.json");
        let manifest_json = serde_json::to_string_pretty(&untracked)?;
        fs::write(&manifest_file, manifest_json).map_err(AppError::io)?;

        untracked_dir_opt = Some(backup_id.clone());

        // Even for untracked-only discard, record an empty tree or head ref so ref lookup works
        if stash_sha_opt.is_none() {
            let head_out = runner.run_read(repo_path, &["rev-parse", "HEAD"]).await;
            if let Ok(ho) = head_out {
                let h_sha = ho.stdout_string().trim().to_string();
                if !h_sha.is_empty() {
                    let _ = runner
                        .run_write(repo_path, &["update-ref", &backup_ref, &h_sha], 20)
                        .await;
                }
            }
        }
    }

    let record = BackupRecord {
        id: backup_id.clone(),
        kind: "discard".to_string(),
        head_sha: None,
        stash_sha: stash_sha_opt,
        paths: tracked,
        untracked_dir: untracked_dir_opt,
        created_at: Utc::now().to_rfc3339(),
        description: format!("Discarded {} files", paths.len()),
    };

    save_backup_record(runner, repo_path, &record).await?;

    Ok(BackupInfo {
        r#ref: backup_ref,
        created_at: record.created_at,
        kind: "discard".to_string(),
        description: record.description,
    })
}

/// Stage every change to one path: a modification, a deletion, or a new file.
///
/// The path is passed as a literal pathspec so `*`, `?`, and `[` in a filename
/// are never treated as glob characters.
pub async fn stage_path(runner: &GitRunner, repo_path: &Path, path: &str) -> Result<(), AppError> {
    let out = runner
        .run_write_literal(repo_path, &["add", "-A", "--", path], 20)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// Unstage one path, leaving its working-tree content untouched.
///
/// `git restore --staged` restores the index entry from HEAD, so an unborn
/// branch (a fresh `git init` whose files were staged but never committed) has
/// nothing to restore from. That case falls back to dropping the index entry
/// with `git rm --cached`; every other failure is returned as git's stderr.
pub async fn unstage_path(
    runner: &GitRunner,
    repo_path: &Path,
    path: &str,
) -> Result<(), AppError> {
    let out = runner
        .run_write_literal(repo_path, &["restore", "--staged", "--", path], 20)
        .await?;
    if out.success() {
        return Ok(());
    }
    if !is_unborn_head_error(&out.stderr) {
        return Err(AppError::other(out.stderr));
    }

    let fallback = runner
        .run_write_literal(repo_path, &["rm", "--cached", "--quiet", "--", path], 20)
        .await?;
    if !fallback.success() {
        return Err(AppError::other(fallback.stderr));
    }
    Ok(())
}

/// Stage every change in the working tree, untracked files included.
///
/// The bulk counterpart of [`stage_path`]: one git call for the whole list, so
/// "select all" costs the same as ticking a single box.
pub async fn stage_all(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let out = runner
        .run_write_literal(repo_path, &["add", "-A"], 60)
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// Stage several paths in one call, with literal pathspecs.
///
/// The commit path uses this so the index always contains every path the UI
/// handed over, even when an individual stage from an earlier click had not
/// landed yet — otherwise a ticked file could be dropped from the commit.
pub async fn stage_paths(
    runner: &GitRunner,
    repo_path: &Path,
    paths: &[String],
) -> Result<(), AppError> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["add", "-A", "--"];
    for path in paths {
        args.push(path.as_str());
    }
    let out = runner.run_write_literal(repo_path, &args, 60).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(())
}

/// Unstage everything, leaving the working tree untouched.
///
/// Like [`unstage_path`], an unborn HEAD has nothing to restore from, so that
/// case drops the index entries instead.
pub async fn unstage_all(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let out = runner
        .run_write_literal(repo_path, &["restore", "--staged", "--", "."], 60)
        .await?;
    if out.success() {
        return Ok(());
    }
    if !is_unborn_head_error(&out.stderr) {
        return Err(AppError::other(out.stderr));
    }

    let fallback = runner
        .run_write_literal(
            repo_path,
            &["rm", "--cached", "--quiet", "-r", "--", "."],
            60,
        )
        .await?;
    if !fallback.success() {
        return Err(AppError::other(fallback.stderr));
    }
    Ok(())
}

/// Whether git refused an operation because HEAD has no commit yet.
fn is_unborn_head_error(stderr: &str) -> bool {
    stderr.contains("HEAD")
        || stderr.contains("ambiguous argument")
        || stderr.contains("could not resolve")
}

async fn revert_locked(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
) -> Result<CommitSummary, AppError> {
    // Check if working tree is clean
    let status_out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    if !status_out.stdout.is_empty() {
        return Err(AppError::dirty(
            "Working tree is dirty. Commit or discard your changes first before reverting.",
        ));
    }

    // Check if merge commit (has multiple parents)
    let parent_out = runner
        .run_read(repo_path, &["rev-parse", &format!("{}^@", sha)])
        .await?;
    let parents = parent_out.stdout_string();
    let is_merge = parents.lines().count() > 1;

    let mut args = vec!["revert", "--no-edit"];
    if is_merge {
        args.push("-m");
        args.push("1");
    }
    args.push(sha);

    let out = runner.run_write(repo_path, &args, 30).await?;
    if !out.success() {
        let _ = runner
            .run_write(repo_path, &["revert", "--abort"], 10)
            .await;
        return Err(AppError::conflict(format!(
            "Revert failed with conflicts (revert was aborted): {}",
            out.stderr
        )));
    }

    // Return latest commit summary
    let log_out = runner
        .run_read(
            repo_path,
            &[
                "log",
                "-1",
                "--format=%H%x1f%an%x1f%ae%x1f%aI%x1f%P%x1f%s%x1f%b%x1e",
                "--shortstat",
                "HEAD",
            ],
        )
        .await?;

    let commits = crate::git::log::parse_log_output(
        &log_out.stdout_string(),
        &std::collections::HashSet::new(),
    );
    commits
        .into_iter()
        .next()
        .ok_or_else(|| AppError::other("Failed to get commit summary after revert"))
}

pub async fn revert(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
) -> Result<CommitSummary, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;
    revert_locked(runner, repo_path, sha).await
}

pub async fn revert_range(
    runner: &GitRunner,
    repo_path: &Path,
    from: &str,
    to: &str,
) -> Result<Vec<CommitSummary>, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let rev_out = runner
        .run_read(repo_path, &["rev-list", &format!("{}..{}", from, to)])
        .await?;
    if !rev_out.success() {
        return Err(AppError::other(rev_out.stderr));
    }

    let shas: Vec<String> = rev_out
        .stdout_string()
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    let mut reverted = Vec::new();
    for sha in &shas {
        let c = revert_locked(runner, repo_path, sha).await?;
        reverted.push(c);
    }

    Ok(reverted)
}

/// Where a cherry-pick lands. The commits themselves are applied in the order
/// they are passed; callers selecting a history range pass the oldest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CherryPickTarget {
    /// Apply onto the branch that is already checked out.
    Current,
    /// Check out an existing local branch, then apply onto it.
    Branch(String),
    /// Create a branch at the current HEAD, check it out, then apply onto it.
    NewBranch(String),
}

/// What a cherry-pick did. A conflict is a normal outcome, not an error: Git
/// leaves the operation in progress so the UI can offer Continue or Abort.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CherryPickOutcome {
    /// The branch the commits were applied onto.
    pub branch: String,
    /// How many commits were requested.
    pub total: usize,
    /// Git stopped on conflicts and left a cherry-pick in progress.
    pub conflicted: bool,
}

/// Cherry-pick one commit or a sequence of commits onto a branch.
///
/// Runs under the repository lock and refuses a dirty tree, a detached HEAD,
/// or another merge/rebase/cherry-pick/revert already in progress. On conflict
/// the operation is deliberately left in progress (not aborted) so the
/// existing Continue/Abort flow can finish or back it out.
pub async fn cherry_pick(
    runner: &GitRunner,
    repo_path: &Path,
    shas: &[String],
    target: CherryPickTarget,
) -> Result<CherryPickOutcome, AppError> {
    let shas: Vec<String> = shas
        .iter()
        .map(|sha| sha.trim().to_string())
        .filter(|sha| !sha.is_empty())
        .collect();
    if shas.is_empty() {
        return Err(AppError::other(
            "Select at least one commit to cherry-pick.",
        ));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let git_dir = get_real_git_dir(runner, repo_path).await?;
    if let Some(op) = operation_in_progress(&git_dir) {
        return Err(AppError::conflict(format!(
            "A {} is already in progress. Finish or abort it before cherry-picking.",
            op
        )));
    }

    let status_out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    if !status_out.success() {
        return Err(AppError::other(status_out.stderr));
    }
    if !status_out.stdout.is_empty() {
        return Err(AppError::dirty(
            "Working tree is dirty. Commit or discard your changes first before cherry-picking.",
        ));
    }

    let branch_out = runner
        .run_read(repo_path, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await?;
    if !branch_out.success() {
        return Err(AppError::other(branch_out.stderr));
    }
    let current = branch_out.stdout_string().trim().to_string();
    if current.is_empty() || current == "HEAD" {
        return Err(AppError::other(
            "HEAD is detached. Check out a branch before cherry-picking.",
        ));
    }

    let branch = match target {
        CherryPickTarget::Current => current,
        CherryPickTarget::Branch(name) => {
            let name = name.trim().to_string();
            if name.is_empty() {
                return Err(AppError::new(
                    "Validation",
                    "Choose a branch to cherry-pick onto.",
                ));
            }
            let exists = runner
                .run_read(
                    repo_path,
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{name}"),
                    ],
                )
                .await?;
            if !exists.success() {
                return Err(AppError::not_found(format!(
                    "Branch '{name}' no longer exists."
                )));
            }
            if name != current {
                let switch = runner
                    .run_write(repo_path, &["checkout", &name], 20)
                    .await?;
                if !switch.success() {
                    return Err(AppError::other(switch.stderr));
                }
            }
            name
        }
        CherryPickTarget::NewBranch(name) => {
            let name = name.trim().to_string();
            crate::git::refs::validate_branch_name(runner, repo_path, &name).await?;
            let exists = runner
                .run_read(
                    repo_path,
                    &[
                        "show-ref",
                        "--verify",
                        "--quiet",
                        &format!("refs/heads/{name}"),
                    ],
                )
                .await?;
            if exists.success() {
                return Err(AppError::new(
                    "Validation",
                    format!("A branch named '{name}' already exists."),
                ));
            }
            let create = runner
                .run_write(repo_path, &["checkout", "-b", &name], 20)
                .await?;
            if !create.success() {
                return Err(AppError::other(create.stderr));
            }
            name
        }
    };

    let mut args: Vec<&str> = vec!["cherry-pick", "--no-edit"];
    args.extend(shas.iter().map(String::as_str));
    let out = runner
        .run_env(
            Some(repo_path),
            &args,
            60,
            true,
            &[("GIT_EDITOR", "true"), ("GIT_SEQUENCE_EDITOR", "true")],
        )
        .await?;

    if !out.success() {
        let operation = detect_operation(&git_dir);
        let conflicted = operation == Some(OperationKind::CherryPick)
            || !unmerged_paths(runner, repo_path)
                .await
                .unwrap_or_default()
                .is_empty();
        if conflicted {
            return Ok(CherryPickOutcome {
                branch,
                total: shas.len(),
                conflicted: true,
            });
        }
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr));
    }

    Ok(CherryPickOutcome {
        branch,
        total: shas.len(),
        conflicted: false,
    })
}

pub async fn check_pushed(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
) -> Result<bool, AppError> {
    let out = runner
        .run_read(repo_path, &["branch", "-r", "--contains", sha])
        .await?;
    if !out.success() {
        return Ok(false);
    }
    let stdout = out.stdout_string();
    let is_pushed = stdout.lines().any(|l| !l.trim().is_empty());
    Ok(is_pushed)
}

pub async fn reset_to(
    runner: &GitRunner,
    repo_path: &Path,
    target_sha: &str,
    also_discard_dirty: bool,
) -> Result<BackupInfo, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    // Check dirty status under the lock (R06)
    let status_out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    let is_dirty = !status_out.stdout.is_empty();

    if is_dirty && !also_discard_dirty {
        return Err(AppError::dirty(
            "Working tree has uncommitted changes. Commit or discard your changes first before resetting.",
        ));
    }

    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}-reset", backup_id);

    // 1. Save backup ref of HEAD
    let head_out = runner.run_read(repo_path, &["rev-parse", "HEAD"]).await?;
    if !head_out.success() {
        return Err(AppError::other("Failed to resolve HEAD before reset"));
    }
    let head_sha = head_out.stdout_string().trim().to_string();

    let update_head_res = runner
        .run_write(repo_path, &["update-ref", &backup_ref, &head_sha], 20)
        .await?;
    if !update_head_res.success() {
        return Err(AppError::other("Failed to create backup ref of HEAD"));
    }

    // 2. If dirty changes should also be backed up
    let mut stash_sha_opt = None;
    if is_dirty && also_discard_dirty {
        let stash_out = runner
            .run_write(repo_path, &["stash", "create"], 30)
            .await?;
        if !stash_out.success() {
            return Err(AppError::other(
                "Failed to create stash backup of dirty state",
            ));
        }
        let stash_sha = stash_out.stdout_string().trim().to_string();
        if !stash_sha.is_empty() {
            let dirty_ref = format!("{}-dirty", backup_ref);
            let update_dirty_res = runner
                .run_write(repo_path, &["update-ref", &dirty_ref, &stash_sha], 20)
                .await?;
            if !update_dirty_res.success() {
                return Err(AppError::other("Failed to save dirty backup ref"));
            }
            stash_sha_opt = Some(stash_sha);
        }
    }

    // 3. Reset hard to target_sha
    let out = runner
        .run_write(repo_path, &["reset", "--hard", target_sha], 30)
        .await?;

    if !out.success() {
        return Err(AppError::other(out.stderr));
    }

    let record = BackupRecord {
        id: format!("{}-reset", backup_id),
        kind: "reset".to_string(),
        head_sha: Some(head_sha),
        stash_sha: stash_sha_opt,
        paths: Vec::new(),
        untracked_dir: None,
        created_at: Utc::now().to_rfc3339(),
        description: format!("Reset to {}", target_sha),
    };

    save_backup_record(runner, repo_path, &record).await?;

    Ok(BackupInfo {
        r#ref: backup_ref,
        created_at: record.created_at,
        kind: "reset".to_string(),
        description: record.description,
    })
}

/// Return the paths that still have unmerged (conflicted) index entries.
pub async fn unmerged_paths(runner: &GitRunner, repo_path: &Path) -> Result<Vec<String>, AppError> {
    let out = runner
        .run_read(repo_path, &["ls-files", "-u", "-z"])
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(parse_unmerged_ls_files(&out.stdout))
}

/// Build an error message that names the files blocking an operation.
fn unmerged_message(reason: &str, paths: &[String]) -> String {
    let mut msg = reason.to_string();
    if !paths.is_empty() {
        msg.push_str("\n\nFiles with conflicts:");
        for p in paths {
            msg.push_str("\n  ");
            msg.push_str(p);
        }
    }
    msg
}

/// Which side of a conflicted path a resolution takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSide {
    /// The checked-out branch's version (stage 2).
    Ours,
    /// The incoming branch's version (stage 3).
    Theirs,
}

impl ConflictSide {
    /// Lower-case name used in prompts and messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ours => "ours",
            Self::Theirs => "theirs",
        }
    }

    /// The `git checkout` flag that takes this side.
    fn checkout_flag(self) -> &'static str {
        match self {
            Self::Ours => "--ours",
            Self::Theirs => "--theirs",
        }
    }
}

/// One unmerged path with the index stages git recorded for it.
///
/// A modify/delete conflict has no stage for the deleted side, and a path added
/// on both branches has no base. `has_*` lets the UI explain what resolving
/// each side will do (keep the edits, or delete the file) before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictEntry {
    pub path: String,
    pub has_base: bool,
    pub has_ours: bool,
    pub has_theirs: bool,
}

impl ConflictEntry {
    /// Short description of the conflict shape for the dialog's kind chip.
    pub fn kind_label(&self) -> &'static str {
        match (self.has_base, self.has_ours, self.has_theirs) {
            (true, true, true) => "modified in both",
            (false, true, true) => "added in both",
            (true, true, false) => "deleted by them",
            (true, false, true) => "deleted by us",
            (false, true, false) => "added by us",
            (false, false, true) => "added by them",
            (true, false, false) => "deleted in both",
            (false, false, false) => "unmerged",
        }
    }

    /// Whether the chosen side has content: a deletion conflict has no stage
    /// for the side that deleted it.
    pub fn has_side(&self, side: ConflictSide) -> bool {
        match side {
            ConflictSide::Ours => self.has_ours,
            ConflictSide::Theirs => self.has_theirs,
        }
    }

    /// Whether taking the other side of this conflict deletes the file.
    pub fn side_deletes(&self, side: ConflictSide) -> bool {
        !self.has_side(side)
    }
}

/// Parse `git ls-files -u -z` into one entry per path.
///
/// Record shape: `<mode> <object> <stage>\t<path>\0`, up to three stages per
/// path (1 = base, 2 = ours, 3 = theirs).
fn parse_conflict_entries(output: &[u8]) -> Vec<ConflictEntry> {
    let mut entries: Vec<ConflictEntry> = Vec::new();
    for record in output.split(|&b| b == 0) {
        if record.is_empty() {
            continue;
        }
        let Some(tab) = record.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let meta = String::from_utf8_lossy(&record[..tab]);
        let Some(stage) = meta.split(' ').nth(2).and_then(|s| s.parse::<u8>().ok()) else {
            continue;
        };
        let path = String::from_utf8_lossy(&record[tab + 1..]).to_string();
        if path.is_empty() {
            continue;
        }
        let index = match entries.iter().position(|entry| entry.path == path) {
            Some(index) => index,
            None => {
                entries.push(ConflictEntry {
                    path,
                    has_base: false,
                    has_ours: false,
                    has_theirs: false,
                });
                entries.len() - 1
            }
        };
        match stage {
            1 => entries[index].has_base = true,
            2 => entries[index].has_ours = true,
            3 => entries[index].has_theirs = true,
            _ => {}
        }
    }
    entries
}

/// Every unmerged path, with the stages git recorded for it.
pub async fn conflict_entries(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Vec<ConflictEntry>, AppError> {
    let out = runner
        .run_read(repo_path, &["ls-files", "-u", "-z"])
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr));
    }
    Ok(parse_conflict_entries(&out.stdout))
}

/// Resolve one conflicted path by taking `side`'s content and staging it.
///
/// `git checkout --ours|--theirs` writes the chosen stage to the working tree
/// but leaves the index unmerged, so the following `git add` is what actually
/// resolves the path. When the chosen side deleted the file there is no stage
/// to check out, and `git rm` removes it from the index and the working tree
/// instead. Pathspecs are literal: a file named `*.txt` is that file.
pub async fn resolve_conflict(
    runner: &GitRunner,
    repo_path: &Path,
    path: &str,
    side: ConflictSide,
) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let entries = conflict_entries(runner, repo_path).await?;
    let entry = entries
        .iter()
        .find(|entry| entry.path == path)
        .ok_or_else(|| {
            AppError::conflict(format!(
                "`{path}` is not conflicted any more; refresh the list and try again."
            ))
        })?;

    if entry.has_side(side) {
        let out = runner
            .run_write_literal(
                repo_path,
                &["checkout", side.checkout_flag(), "--", path],
                30,
            )
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
        let out = runner
            .run_write_literal(repo_path, &["add", "-A", "--", path], 30)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    } else {
        // The chosen side deleted the file: drop it from the index and the
        // working tree instead of leaving half a resolution behind. `git rm`
        // already stages the deletion, so there is nothing left to add.
        let out = runner
            .run_write_literal(repo_path, &["rm", "-q", "--", path], 30)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    }

    Ok(())
}

fn continue_args(kind: OperationKind) -> &'static [&'static str] {
    match kind {
        OperationKind::Merge => &["merge", "--continue"],
        OperationKind::Rebase => &["rebase", "--continue"],
        OperationKind::CherryPick => &["cherry-pick", "--continue"],
        OperationKind::Revert => &["revert", "--continue"],
        OperationKind::Am => &["am", "--continue"],
    }
}

fn abort_args(kind: OperationKind) -> &'static [&'static str] {
    match kind {
        OperationKind::Merge => &["merge", "--abort"],
        OperationKind::Rebase => &["rebase", "--abort"],
        OperationKind::CherryPick => &["cherry-pick", "--abort"],
        OperationKind::Revert => &["revert", "--abort"],
        OperationKind::Am => &["am", "--abort"],
    }
}

/// Finish an in-progress merge/rebase/cherry-pick/revert/am.
///
/// `GIT_EDITOR=true` is always set so the continue step can never block waiting
/// for an editor. Unmerged paths are checked first: continuing with conflicts
/// would only make git stop again (and can leave a half-written commit
/// message), so the error names the files and nothing is mutated. Other
/// failures carry git's own stderr.
pub async fn continue_operation(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let kind = detect_operation(&git_dir).ok_or_else(|| {
        AppError::other("No merge, rebase, cherry-pick, revert, or am session is in progress.")
    })?;

    let remaining = unmerged_paths(runner, repo_path).await?;
    if !remaining.is_empty() {
        return Err(AppError::conflict(unmerged_message(
            &format!(
                "Cannot continue the {}: resolve the remaining conflicts first.",
                kind.label()
            ),
            &remaining,
        )));
    }

    let out = runner
        .run_env(
            Some(repo_path),
            continue_args(kind),
            60,
            true,
            &[("GIT_EDITOR", "true")],
        )
        .await?;

    if !out.success() {
        let remaining = unmerged_paths(runner, repo_path).await.unwrap_or_default();
        let reason = format!(
            "Cannot continue the {}: {}",
            kind.label(),
            out.stderr.trim()
        );
        return Err(
            AppError::conflict(unmerged_message(&reason, &remaining)).with_stderr(out.stderr)
        );
    }

    Ok(())
}

/// Abandon an in-progress merge/rebase/cherry-pick/revert/am. Refused when
/// nothing is in progress so the UI can explain instead of running a no-op git
/// command.
pub async fn abort_operation(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let kind = detect_operation(&git_dir).ok_or_else(|| {
        AppError::other("There is no merge, rebase, cherry-pick, revert, or am session to abort.")
    })?;

    let out = runner
        .run_env(
            Some(repo_path),
            abort_args(kind),
            60,
            true,
            &[("GIT_EDITOR", "true")],
        )
        .await?;

    if !out.success() {
        return Err(AppError::other(out.stderr));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct TempTestRepo {
        path: std::path::PathBuf,
    }

    impl TempTestRepo {
        async fn new(runner: &GitRunner) -> Self {
            let path = std::env::temp_dir().join(format!("vantage_test_{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&path).unwrap();

            runner
                .run_write(&path, &["init", "-b", "main"], 10)
                .await
                .unwrap();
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
            // Keep hook tests hermetic when the machine sets a global
            // `core.hooksPath` for its own repositories.
            runner
                .run_write(&path, &["config", "core.hooksPath", ".git/hooks"], 10)
                .await
                .unwrap();

            Self { path }
        }
    }

    impl Drop for TempTestRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[cfg(unix)]
    fn write_hook(repo_path: &Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;

        let hooks = repo_path.join(".git").join("hooks");
        fs::create_dir_all(&hooks).unwrap();
        let path = hooks.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
    }

    fn temp_index_leftovers(repo_path: &Path) -> Vec<String> {
        fs::read_dir(repo_path.join(".git"))
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with("vantage-index-"))
            .collect()
    }

    #[tokio::test]
    async fn test_selective_root_commit_preserves_pre_staged_files() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        // No HEAD exists yet (root commit)
        // 1. Pre-stage secret.txt into the index
        let secret_file = repo.path.join("secret.txt");
        fs::write(&secret_file, "secret credentials").unwrap();
        runner
            .run_write(&repo.path, &["add", "secret.txt"], 10)
            .await
            .unwrap();

        // 2. Create chosen.txt
        let chosen_file = repo.path.join("chosen.txt");
        fs::write(&chosen_file, "public content").unwrap();

        // 3. Commit ONLY chosen.txt
        let commit_res = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "root commit with chosen file only",
            None,
            &[],
        )
        .await
        .expect("selective root commit must succeed");

        assert_eq!(commit_res.subject, "root commit with chosen file only");

        // 4. Verify that secret.txt was NOT committed into HEAD
        let show_out = runner
            .run_read(&repo.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap();
        let show_str = show_out.stdout_string();
        assert!(
            show_str.contains("chosen.txt"),
            "HEAD must contain chosen.txt"
        );
        assert!(
            !show_str.contains("secret.txt"),
            "HEAD must NOT contain secret.txt"
        );

        // 5. Verify secret.txt is STILL staged in index
        let status_out = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap();
        let status_str = status_out.stdout_string();
        assert!(
            status_str.contains("A  secret.txt"),
            "secret.txt must still be staged in index"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_root_commit_uses_staged_content_and_keeps_unstaged_lines() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("f.txt");
        fs::write(&f, "one\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        // Stage "one", then add an unstaged line on top.
        fs::write(&f, "one\ntwo\n").unwrap();

        commit(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "root commit from staged content",
            None,
            &[],
        )
        .await
        .expect("root commit from staged content must succeed");

        let committed = runner
            .run_read(&repo.path, &["show", "HEAD:f.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(
            committed, b"one\n",
            "the root commit must use the staged content"
        );
        assert_eq!(
            fs::read_to_string(&f).unwrap(),
            "one\ntwo\n",
            "unstaged working-tree content must stay in place"
        );

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains(" M f.txt"),
            "only the unstaged line should remain changed: {status}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_root_commit_runs_hooks_and_commits_only_selected_paths() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        write_hook(
            &repo.path,
            "pre-commit",
            "echo pre-commit >> \"$PWD/hook.log\"\n\
             git diff --cached --name-only > \"$PWD/hook-index.txt\"",
        );
        write_hook(
            &repo.path,
            "commit-msg",
            "echo commit-msg >> \"$PWD/hook.log\"",
        );

        // An unselected file is already staged; only chosen.txt is selected.
        fs::write(repo.path.join("secret.txt"), "secret credentials").unwrap();
        runner
            .run_write(&repo.path, &["add", "secret.txt"], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("chosen.txt"), "public content").unwrap();

        let summary = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "root commit with hooks",
            None,
            &[],
        )
        .await
        .expect("root commit with hooks must succeed");
        assert_eq!(summary.subject, "root commit with hooks");

        let hook_log = fs::read_to_string(repo.path.join("hook.log")).unwrap();
        assert!(hook_log.contains("pre-commit"), "hook log: {hook_log}");
        assert!(hook_log.contains("commit-msg"), "hook log: {hook_log}");

        // The hooks must have seen the temporary index, which contains only
        // the selected path even though secret.txt is staged in the real index.
        let hook_index = fs::read_to_string(repo.path.join("hook-index.txt")).unwrap();
        assert_eq!(hook_index.trim(), "chosen.txt");

        let show = runner
            .run_read(&repo.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert!(show.contains("chosen.txt"), "HEAD: {show}");
        assert!(!show.contains("secret.txt"), "HEAD: {show}");

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains("A  secret.txt"),
            "unselected staged file must be preserved: {status}"
        );
        assert!(
            !status.lines().any(|line| line.ends_with("chosen.txt")),
            "selected path must look committed: {status}"
        );
        assert!(
            temp_index_leftovers(&repo.path).is_empty(),
            "temporary index must be cleaned up"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_root_commit_failing_hook_aborts_without_commit() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        write_hook(
            &repo.path,
            "pre-commit",
            "echo 'blocked by pre-commit' >&2\nexit 1",
        );

        fs::write(repo.path.join("chosen.txt"), "public content").unwrap();
        runner
            .run_write(&repo.path, &["add", "chosen.txt"], 10)
            .await
            .unwrap();

        let err = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "root commit rejected by hook",
            None,
            &[],
        )
        .await
        .expect_err("a failing pre-commit hook must abort the root commit");
        assert!(
            err.message.contains("blocked by pre-commit"),
            "error must carry the hook output: {}",
            err.message
        );

        let head = runner
            .run_read(&repo.path, &["rev-parse", "--verify", "HEAD"])
            .await
            .unwrap();
        assert!(
            !head.success(),
            "a rejected root commit must leave HEAD unborn"
        );

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains("A  chosen.txt"),
            "the real index must be untouched after a rejected commit: {status}"
        );
        assert!(
            temp_index_leftovers(&repo.path).is_empty(),
            "temporary index must be cleaned up after a rejected commit"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_root_commit_uses_configured_commit_signing() {
        use std::os::unix::fs::PermissionsExt;

        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        // A disposable signing program keeps the test independent of the
        // machine's GPG installation while still exercising `commit.gpgsign`.
        // Use `printf '%s\n'` (not `printf --`) so it behaves the same under
        // bash and dash on every Linux runner.
        //
        // Git writes the commit buffer to the signer's stdin. Drain it to EOF
        // before exiting like a real gpg does: a signer that exits early can
        // make git's write fail with EPIPE, which git reports as "gpg failed
        // to sign the data" even though the signature was printed. That race
        // is what made this test flaky on CI.
        let fake_gpg = repo.path.join("fake-gpg");
        fs::write(
            &fake_gpg,
            "#!/bin/sh\n\
             cat >/dev/null\n\
             printf '%s\\n' '[GNUPG:] SIG_CREATED D 1 10 00 0 FAKEKEY' >&2\n\
             printf '%s\\n' '-----BEGIN PGP SIGNATURE-----' '' 'ZmFrZQ==' '-----END PGP SIGNATURE-----'\n\
             exit 0\n",
        )
        .unwrap();
        let mut perms = fs::metadata(&fake_gpg).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&fake_gpg, perms).unwrap();

        runner
            .run_write(
                &repo.path,
                &["config", "gpg.program", fake_gpg.to_str().unwrap()],
                10,
            )
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["config", "user.signingkey", "FAKEKEY"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["config", "commit.gpgsign", "true"], 10)
            .await
            .unwrap();

        fs::write(repo.path.join("signed.txt"), "signed content").unwrap();

        commit(
            &runner,
            &repo.path,
            &["signed.txt".to_string()],
            "signed root commit",
            None,
            &[],
        )
        .await
        .expect("signed root commit must succeed");

        let raw = runner
            .run_read(&repo.path, &["cat-file", "commit", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            raw.contains("gpgsig -----BEGIN PGP SIGNATURE-----"),
            "root commit must use commit.gpgsign: {raw}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_commit_with_existing_history_runs_hooks_and_preserves_selection() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("init.txt"), "initial").unwrap();
        runner
            .run_write(&repo.path, &["add", "init.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        write_hook(
            &repo.path,
            "pre-commit",
            "echo pre-commit >> \"$PWD/hook.log\"",
        );

        fs::write(repo.path.join("other_staged.txt"), "pre-staged content").unwrap();
        runner
            .run_write(&repo.path, &["add", "other_staged.txt"], 10)
            .await
            .unwrap();
        fs::write(repo.path.join("chosen.txt"), "selected content").unwrap();

        let summary = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "normal commit with hooks",
            None,
            &[],
        )
        .await
        .expect("normal commit with hooks must succeed");
        assert_eq!(summary.subject, "normal commit with hooks");

        let hook_log = fs::read_to_string(repo.path.join("hook.log")).unwrap();
        assert!(hook_log.contains("pre-commit"), "hook log: {hook_log}");

        let show = runner
            .run_read(&repo.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert!(show.contains("chosen.txt"), "HEAD: {show}");
        assert!(!show.contains("other_staged.txt"), "HEAD: {show}");

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains("A  other_staged.txt"),
            "unselected staged file must be preserved: {status}"
        );
        assert!(
            temp_index_leftovers(&repo.path).is_empty(),
            "normal commits must not leave a temporary index behind"
        );
    }

    #[tokio::test]
    async fn test_discard_literal_wildcard_filenames() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        // Create initial commit
        let other_file = repo.path.join("other.txt");
        fs::write(&other_file, "original other\n").unwrap();
        let wildcard_file = repo.path.join("*.txt");
        fs::write(&wildcard_file, "original wildcard\n").unwrap();

        runner
            .run_write(&repo.path, &["add", "other.txt", "*.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        // Dirty both files
        fs::write(&other_file, "modified other\n").unwrap();
        fs::write(&wildcard_file, "modified wildcard\n").unwrap();

        // Discard ONLY the file named literally "*.txt"
        let backup = discard(&runner, &repo.path, &["*.txt".to_string()])
            .await
            .expect("literal discard must succeed");

        assert_eq!(backup.kind, "discard");

        // Verify: other.txt is STILL modified, while *.txt was discarded back to original
        let other_content = fs::read_to_string(&other_file).unwrap();
        assert_eq!(
            other_content, "modified other\n",
            "other.txt must NOT be discarded"
        );

        let wildcard_content = fs::read_to_string(&wildcard_file).unwrap();
        assert_eq!(
            wildcard_content, "original wildcard\n",
            "*.txt must be discarded"
        );
    }

    #[tokio::test]
    async fn test_partial_discard_undo_preserves_unselected_dirty_files() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let a_file = repo.path.join("a.txt");
        let b_file = repo.path.join("b.txt");
        fs::write(&a_file, "initial a\n").unwrap();
        fs::write(&b_file, "initial b\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "a.txt", "b.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        // Edit both a and b
        fs::write(&a_file, "modified a\n").unwrap();
        fs::write(&b_file, "modified b\n").unwrap();

        // Discard ONLY a.txt
        let backup = discard(&runner, &repo.path, &["a.txt".to_string()])
            .await
            .unwrap();

        assert_eq!(fs::read_to_string(&a_file).unwrap(), "initial a\n");
        assert_eq!(fs::read_to_string(&b_file).unwrap(), "modified b\n");

        // Undo discard of a.txt
        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .expect("Undo of partial discard must succeed without overwriting b.txt");

        assert_eq!(fs::read_to_string(&a_file).unwrap(), "modified a\n");
        assert_eq!(fs::read_to_string(&b_file).unwrap(), "modified b\n");
    }

    #[tokio::test]
    async fn test_untracked_discard_and_undo() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let init_file = repo.path.join("init.txt");
        fs::write(&init_file, "init").unwrap();
        runner
            .run_write(&repo.path, &["add", "init.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        // Create untracked file inside subdirectory
        let sub_file = repo.path.join("sub").join("untracked.txt");
        fs::create_dir_all(sub_file.parent().unwrap()).unwrap();
        fs::write(&sub_file, "untracked content\n").unwrap();

        let backup = discard(&runner, &repo.path, &["sub/untracked.txt".to_string()])
            .await
            .expect("discarding untracked file must succeed");

        assert!(
            !sub_file.exists(),
            "sub/untracked.txt must be removed from working tree"
        );

        // Restore backup
        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .expect("Restoring untracked backup must succeed");

        assert!(sub_file.exists(), "sub/untracked.txt must be restored");
        assert_eq!(
            fs::read_to_string(&sub_file).unwrap(),
            "untracked content\n"
        );
    }

    #[tokio::test]
    async fn test_reset_dirty_undo_restores_head_and_dirty_state() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        let c1_sha = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&f, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2"], 10)
            .await
            .unwrap();

        // Create dirty work on top of c2
        fs::write(&f, "v2 dirty work\n").unwrap();

        // Reset to c1 with also_discard_dirty = true
        let backup = reset_to(&runner, &repo.path, &c1_sha, true).await.unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "v1\n");

        // Restore backup
        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .unwrap();

        // Check HEAD is restored to c2
        let restored_head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        let c2_sha = runner
            .run_read(&repo.path, &["log", "-1", "--format=%H", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(restored_head, c2_sha);

        // Check dirty state is restored
        assert_eq!(fs::read_to_string(&f).unwrap(), "v2 dirty work\n");
    }

    #[tokio::test]
    async fn test_reset_to_refuses_a_dirty_tree_without_touching_files() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let tracked = repo.path.join("tracked.txt");
        fs::write(&tracked, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "tracked.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        let c1_sha = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&tracked, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2"], 10)
            .await
            .unwrap();
        let c2_sha = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&tracked, "uncommitted edit\n").unwrap();
        let untracked = repo.path.join("untracked.txt");
        fs::write(&untracked, "new file\n").unwrap();

        let error = reset_to(&runner, &repo.path, &c1_sha, false)
            .await
            .expect_err("a dirty tree must be refused");
        assert_eq!(error.code, "Dirty");

        let head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(head, c2_sha, "HEAD must not move");
        assert_eq!(
            fs::read_to_string(&tracked).unwrap(),
            "uncommitted edit\n",
            "tracked edits must be kept"
        );
        assert_eq!(
            fs::read_to_string(&untracked).unwrap(),
            "new file\n",
            "untracked files must be kept"
        );
        assert!(
            list_backups(&runner, &repo.path).await.unwrap().is_empty(),
            "a refused reset creates no backup ref"
        );
    }

    #[tokio::test]
    async fn test_selective_commit_preserves_pre_staged_files() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let init_file = repo.path.join("init.txt");
        fs::write(&init_file, "initial").unwrap();
        runner
            .run_write(&repo.path, &["add", "init.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let other_staged = repo.path.join("other_staged.txt");
        fs::write(&other_staged, "pre-staged content").unwrap();
        runner
            .run_write(&repo.path, &["add", "other_staged.txt"], 10)
            .await
            .unwrap();

        let chosen_file = repo.path.join("chosen_file.txt");
        fs::write(&chosen_file, "selected content").unwrap();

        let commit_res = commit(
            &runner,
            &repo.path,
            &["chosen_file.txt".to_string()],
            "commit selected file only",
            None,
            &[],
        )
        .await
        .expect("selective commit should succeed");

        assert_eq!(commit_res.subject, "commit selected file only");

        let status_out = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap();
        let status_str = status_out.stdout_string();
        assert!(status_str.contains("A  other_staged.txt"));
        assert!(!status_str.contains("chosen_file.txt"));
    }

    fn line_sel(
        kind: crate::state::LineKind,
        old_no: Option<u32>,
        new_no: Option<u32>,
        text: &str,
    ) -> SelectedLine {
        SelectedLine {
            kind,
            old_no,
            new_no,
            text: text.to_string(),
        }
    }

    #[tokio::test]
    async fn test_partial_stage_only_selected_lines() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\nb\nc\nd\ne\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, "a\nB\nc\nd\nE\n").unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .expect("partial stage should succeed");

        let cached = runner
            .run_read(&repo.path, &["diff", "--cached", "--", "f.txt"])
            .await
            .unwrap()
            .stdout_string();
        assert!(cached.contains("+B"));
        assert!(!cached.contains("+E"));

        let unstaged = runner
            .run_read(&repo.path, &["diff", "--", "f.txt"])
            .await
            .unwrap()
            .stdout_string();
        assert!(unstaged.contains("+E"));
        assert!(!unstaged.contains("+B"));
        assert_eq!(fs::read_to_string(&f).unwrap(), "a\nB\nc\nd\nE\n");
    }

    #[tokio::test]
    async fn test_commit_after_partial_stage_ignores_unstaged_lines() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\nb\nc\nd\ne\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, "a\nB\nc\nd\nE\n").unwrap();
        partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .unwrap();

        let summary = commit(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "partial commit",
            None,
            &[],
        )
        .await
        .expect("commit after partial stage should succeed");
        assert_eq!(summary.subject, "partial commit");

        let head_file = runner
            .run_read(&repo.path, &["show", "HEAD:f.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(head_file, b"a\nB\nc\nd\ne\n");
        assert_eq!(fs::read_to_string(&f).unwrap(), "a\nB\nc\nd\nE\n");

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(status.contains(" M f.txt"), "status was: {}", status);
    }

    #[tokio::test]
    async fn test_partial_unstage_only_selected_lines() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\nb\nc\nd\ne\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, "a\nB\nc\nd\nE\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Unstage,
            false,
        )
        .await
        .expect("partial unstage should succeed");

        let cached = runner
            .run_read(&repo.path, &["diff", "--cached", "--", "f.txt"])
            .await
            .unwrap()
            .stdout_string();
        assert!(cached.contains("+E"));
        assert!(!cached.contains("+B"));

        let unstaged = runner
            .run_read(&repo.path, &["diff", "--", "f.txt"])
            .await
            .unwrap()
            .stdout_string();
        assert!(unstaged.contains("+B"));
        assert!(!unstaged.contains("+E"));
    }

    #[tokio::test]
    async fn test_partial_discard_preserves_unselected_and_undo_restores() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\nb\nc\nd\ne\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, "a\nB\nc\nd\nE\n").unwrap();

        let backup = partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Discard,
            false,
        )
        .await
        .expect("partial discard should succeed")
        .expect("partial discard must return a backup");

        // Only the selected replacement was discarded.
        assert_eq!(fs::read_to_string(&f).unwrap(), "a\nb\nc\nd\nE\n");

        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .expect("undo should restore the file snapshot");
        assert_eq!(fs::read_to_string(&f).unwrap(), "a\nB\nc\nd\nE\n");
    }

    #[tokio::test]
    async fn test_partial_stage_preserves_crlf() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, b"a\r\nb\r\nc\r\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, b"a\r\nB\r\nc\r\n").unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .expect("CRLF partial stage should succeed");

        let index_content = runner
            .run_read(&repo.path, &["show", ":f.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(index_content, b"a\r\nB\r\nc\r\n");
        assert_eq!(fs::read(&f).unwrap(), b"a\r\nB\r\nc\r\n");
    }

    #[tokio::test]
    async fn test_partial_stage_untracked_subset() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let f = repo.path.join("new.txt");
        fs::write(&f, "one\ntwo\nthree\n").unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "new.txt",
            &[
                line_sel(crate::state::LineKind::Add, None, Some(1), "one"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "two"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .expect("partial untracked stage should succeed");

        let index_content = runner
            .run_read(&repo.path, &["show", ":new.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(index_content, b"one\ntwo\n");
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\ntwo\nthree\n");
    }

    #[tokio::test]
    async fn test_partial_commit_excludes_unselected_staged_file() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\nb\nc\nd\ne\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let other = repo.path.join("other.txt");
        fs::write(&other, "staged elsewhere\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "other.txt"], 10)
            .await
            .unwrap();

        fs::write(&f, "a\nB\nc\nd\nE\n").unwrap();
        partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .unwrap();

        commit(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "partial commit only",
            None,
            &[],
        )
        .await
        .expect("partial commit should succeed");

        let committed_files = runner
            .run_read(&repo.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert!(committed_files.contains("f.txt"));
        assert!(!committed_files.contains("other.txt"));

        let head_file = runner
            .run_read(&repo.path, &["show", "HEAD:f.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(head_file, b"a\nB\nc\nd\ne\n");

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(status.contains("A  other.txt"), "status was: {}", status);
        assert!(status.contains(" M f.txt"), "status was: {}", status);
    }

    #[tokio::test]
    async fn test_empty_commit_requires_the_option() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let refused = commit(&runner, &repo.path, &[], "empty commit", None, &[]).await;
        assert!(refused.is_err(), "an empty commit needs an explicit opt-in");

        // A pre-staged file that was not selected must stay out of the empty
        // commit and remain staged for the next real commit.
        fs::write(repo.path.join("other.txt"), "staged\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "other.txt"], 10)
            .await
            .unwrap();

        let extras = CommitExtras {
            allow_empty: true,
            ..CommitExtras::default()
        };
        let made = commit_with_extras(
            &runner,
            &repo.path,
            &[],
            "empty commit",
            Some("no files changed"),
            &[],
            None,
            &extras,
        )
        .await
        .expect("--allow-empty commit should succeed");
        assert_eq!(made.subject, "empty commit");

        let count = runner
            .run_read(&repo.path, &["rev-list", "--count", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(count.trim(), "2");

        let committed_files = runner
            .run_read(&repo.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            committed_files.trim().is_empty(),
            "empty commit must not include pre-staged files: {committed_files}"
        );
        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains("A  other.txt"),
            "pre-staged file must stay staged: {status}"
        );
    }

    #[tokio::test]
    async fn test_sign_off_and_co_author_trailers() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "a\n").unwrap();

        let co = vec!["Jane Doe <jane@example.com>".to_string()];
        let extras = CommitExtras {
            trailers: vec![crate::git::identity::sign_off_trailer(
                "Vantage Test",
                "vantage@test.local",
            )],
            allow_empty: false,
        };
        commit_with_extras(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "add file",
            None,
            &co,
            None,
            &extras,
        )
        .await
        .expect("commit with trailers should succeed");

        let message = runner
            .run_read(&repo.path, &["log", "-1", "--format=%B"])
            .await
            .unwrap()
            .stdout_string();
        assert!(message.contains("Co-authored-by: Jane Doe <jane@example.com>"));
        assert!(message.contains("Signed-off-by: Vantage Test <vantage@test.local>"));

        // A sign-off the user already typed is not appended again.
        fs::write(&f, "b\n").unwrap();
        commit_with_extras(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "second",
            Some("Signed-off-by: Vantage Test <vantage@test.local>"),
            &[],
            None,
            &extras,
        )
        .await
        .unwrap();
        let message = runner
            .run_read(&repo.path, &["log", "-1", "--format=%B"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(message.matches("Signed-off-by: Vantage Test").count(), 1);
    }

    #[tokio::test]
    async fn test_partial_unstage_new_file_subset() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let f = repo.path.join("new.txt");
        fs::write(&f, "one\ntwo\nthree\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "new.txt"], 10)
            .await
            .unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "new.txt",
            &[line_sel(crate::state::LineKind::Add, None, Some(2), "two")],
            PartialAction::Unstage,
            false,
        )
        .await
        .expect("partial new-file unstage should succeed");

        let index_content = runner
            .run_read(&repo.path, &["show", ":new.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(index_content, b"one\nthree\n");
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\ntwo\nthree\n");
    }

    #[tokio::test]
    async fn test_partial_stage_whole_deleted_file() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("gone.txt");
        fs::write(&f, "a\nb\nc\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "gone.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();
        fs::remove_file(&f).unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "gone.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(1), None, "a"),
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Del, Some(3), None, "c"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .expect("staging a whole deletion should succeed");

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(status.contains("D  gone.txt"));
    }

    #[tokio::test]
    async fn test_partial_discard_untracked_subset_and_undo() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let f = repo.path.join("new.txt");
        fs::write(&f, "one\ntwo\nthree\n").unwrap();

        let backup = partial_lines(
            &runner,
            &repo.path,
            "new.txt",
            &[line_sel(crate::state::LineKind::Add, None, Some(2), "two")],
            PartialAction::Discard,
            false,
        )
        .await
        .expect("partial untracked discard should succeed")
        .expect("backup expected");

        assert_eq!(fs::read_to_string(&f).unwrap(), "one\nthree\n");
        assert!(backup.description.contains("new.txt"));

        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .expect("undo should restore the untracked file");
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\ntwo\nthree\n");
    }

    #[tokio::test]
    async fn test_partial_discard_whole_untracked_file_and_undo() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let f = repo.path.join("new.txt");
        fs::write(&f, "one\ntwo\n").unwrap();

        let backup = partial_lines(
            &runner,
            &repo.path,
            "new.txt",
            &[
                line_sel(crate::state::LineKind::Add, None, Some(1), "one"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "two"),
            ],
            PartialAction::Discard,
            false,
        )
        .await
        .expect("whole untracked discard should succeed")
        .expect("backup expected");

        assert!(!f.exists(), "discarding every line should remove the file");
        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .expect("undo should restore the untracked file");
        assert_eq!(fs::read_to_string(&f).unwrap(), "one\ntwo\n");
    }

    #[tokio::test]
    async fn test_partial_stage_part_of_deleted_file() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("gone.txt");
        fs::write(&f, "a\nb\nc\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "gone.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();
        fs::remove_file(&f).unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "gone.txt",
            &[line_sel(crate::state::LineKind::Del, Some(2), None, "b")],
            PartialAction::Stage,
            false,
        )
        .await
        .expect("partial deletion stage should succeed");

        let index_content = runner
            .run_read(&repo.path, &["show", ":gone.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(index_content, b"a\nc\n");
    }

    #[tokio::test]
    async fn test_partial_unstage_part_of_deleted_file() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("gone.txt");
        fs::write(&f, "a\nb\nc\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "gone.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["rm", "gone.txt"], 10)
            .await
            .unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "gone.txt",
            &[line_sel(crate::state::LineKind::Del, Some(2), None, "b")],
            PartialAction::Unstage,
            false,
        )
        .await
        .expect("partial deletion unstage should succeed");

        let index_content = runner
            .run_read(&repo.path, &["show", ":gone.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(index_content, b"b\n");
    }

    #[tokio::test]
    async fn test_partial_stage_no_newline() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, b"a\nb").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, b"a\nB").unwrap();

        partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(2), None, "b"),
                line_sel(crate::state::LineKind::Add, None, Some(2), "B"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .expect("whole no-newline hunk should stage");

        let index_content = runner
            .run_read(&repo.path, &["show", ":f.txt"])
            .await
            .unwrap()
            .stdout;
        assert_eq!(index_content, b"a\nB");
    }

    #[tokio::test]
    async fn test_partial_stage_refuses_binary_without_changes() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("image.bin");
        fs::write(&f, [0u8, 1, 2, 3, 4, 5, 0, 7]).unwrap();
        runner
            .run_write(&repo.path, &["add", "image.bin"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();
        fs::write(&f, [0u8, 9, 9, 9, 9, 9, 0, 7]).unwrap();

        let before = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();

        let err = partial_lines(
            &runner,
            &repo.path,
            "image.bin",
            &[line_sel(crate::state::LineKind::Add, None, Some(1), "x")],
            PartialAction::Stage,
            false,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("Binary"));

        let after = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(before, after);
    }

    #[tokio::test]
    async fn test_partial_stage_refuses_conflicted_index() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();

        runner
            .run_write(&repo.path, &["checkout", "-b", "side"], 10)
            .await
            .unwrap();
        fs::write(&f, "side\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "side"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["checkout", "-"], 10)
            .await
            .unwrap();
        fs::write(&f, "main\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "main"], 10)
            .await
            .unwrap();
        let _ = runner.run_write(&repo.path, &["merge", "side"], 10).await;

        let err = partial_lines(
            &runner,
            &repo.path,
            "f.txt",
            &[
                line_sel(crate::state::LineKind::Del, Some(1), None, "main"),
                line_sel(crate::state::LineKind::Add, None, Some(1), "merged"),
            ],
            PartialAction::Stage,
            false,
        )
        .await
        .unwrap_err();
        assert!(err.message.contains("conflicted"));
    }

    #[tokio::test]
    async fn test_commit_appends_co_author_trailer_once() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("a.txt"), "a").unwrap();

        let co = vec!["Jane Doe <jane@example.com>".to_string()];
        commit(
            &runner,
            &repo.path,
            &["a.txt".to_string()],
            "add a",
            None,
            &co,
        )
        .await
        .expect("commit with co-author must succeed");

        let msg = runner
            .run_read(&repo.path, &["log", "-1", "--format=%B"])
            .await
            .unwrap()
            .stdout_string();

        assert_eq!(
            msg.matches("Co-authored-by: Jane Doe <jane@example.com>")
                .count(),
            1,
            "trailer must appear exactly once: {:?}",
            msg
        );
        // Trailer block is preceded by a blank line.
        assert!(
            msg.contains("\n\nCo-authored-by: Jane Doe <jane@example.com>"),
            "trailer must sit in its own paragraph: {:?}",
            msg
        );
    }

    #[tokio::test]
    async fn test_commit_does_not_duplicate_manually_typed_trailer() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("b.txt"), "b").unwrap();

        let co = vec!["Jane Doe <jane@example.com>".to_string()];
        let body = "Body line.\n\nCo-authored-by: Jane Doe <jane@example.com>";
        commit(
            &runner,
            &repo.path,
            &["b.txt".to_string()],
            "add b",
            Some(body),
            &co,
        )
        .await
        .expect("commit must succeed");

        let msg = runner
            .run_read(&repo.path, &["log", "-1", "--format=%B"])
            .await
            .unwrap()
            .stdout_string();

        assert_eq!(
            msg.matches("Co-authored-by: Jane Doe <jane@example.com>")
                .count(),
            1,
            "manually typed trailer must not be duplicated: {:?}",
            msg
        );
        assert!(msg.contains("Body line."));
    }

    #[tokio::test]
    async fn test_commit_rejects_invalid_co_author_without_committing() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("c.txt"), "c").unwrap();

        let co = vec!["Jane <jane@example.com>\nSigned-off-by: Evil <e@e.com>".to_string()];
        let err = commit(
            &runner,
            &repo.path,
            &["c.txt".to_string()],
            "should not commit",
            None,
            &co,
        )
        .await
        .expect_err("invalid co-author must be rejected");

        assert!(err.message.contains("newlines"), "got: {}", err.message);

        // Nothing was committed and nothing was staged.
        let head = runner
            .run_read(&repo.path, &["rev-parse", "--verify", "HEAD"])
            .await
            .unwrap();
        assert!(!head.success(), "no commit should have been created");

        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains("?? c.txt"),
            "file must remain untracked: {:?}",
            status
        );
    }

    #[tokio::test]
    async fn test_check_pushed() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("test.txt");
        fs::write(&f, "content").unwrap();
        runner
            .run_write(&repo.path, &["add", "test.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "msg"], 10)
            .await
            .unwrap();

        let head_sha = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        let is_pushed = check_pushed(&runner, &repo.path, &head_sha).await.unwrap();
        assert!(!is_pushed);
    }

    #[tokio::test]
    async fn test_revert_requires_clean_tree_and_reverts_commit() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();

        fs::write(&f, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2"], 10)
            .await
            .unwrap();

        let c2_sha = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        let dirty_file = repo.path.join("dirty.txt");
        fs::write(&dirty_file, "dirty").unwrap();
        let dirty_err = revert(&runner, &repo.path, &c2_sha).await;
        assert!(dirty_err.is_err(), "Revert must fail on dirty tree");

        fs::remove_file(&dirty_file).unwrap();

        let rev_summary = revert(&runner, &repo.path, &c2_sha)
            .await
            .expect("Revert should succeed on clean tree");
        assert!(rev_summary.subject.contains("Revert"));

        let content = fs::read_to_string(&f).unwrap();
        assert_eq!(content, "v1\n");
    }

    #[tokio::test]
    async fn test_prune_old_backups() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let old_ts = Utc::now().timestamp() - (40 * 24 * 3600);
        let recent_ts = Utc::now().timestamp() - (2 * 24 * 3600);

        let old_ref = format!("refs/vantage/backup/{}-reset", old_ts);
        let recent_ref = format!("refs/vantage/backup/{}-reset", recent_ts);

        runner
            .run_write(&repo.path, &["update-ref", &old_ref, "HEAD"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["update-ref", &recent_ref, "HEAD"], 10)
            .await
            .unwrap();

        let removed = prune_old_backups(&runner, &repo.path).await;
        assert_eq!(removed, 1, "only the 40-day-old backup is pruned");

        let backups = list_backups(&runner, &repo.path).await.unwrap();
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].r#ref, recent_ref);
    }

    #[test]
    fn test_operation_in_progress_detection() {
        let base = std::env::temp_dir().join(format!("vantage_op_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();

        // At rest.
        assert_eq!(operation_in_progress(&base), None);

        // Merge.
        fs::write(base.join("MERGE_HEAD"), "abc\n").unwrap();
        assert_eq!(operation_in_progress(&base), Some("merge".to_string()));
        fs::remove_file(base.join("MERGE_HEAD")).unwrap();

        // Rebase (directory marker).
        fs::create_dir_all(base.join("rebase-merge")).unwrap();
        assert_eq!(operation_in_progress(&base), Some("rebase".to_string()));
        fs::remove_dir_all(base.join("rebase-merge")).unwrap();

        // A `git am` series is a rebase-apply directory marked `applying`.
        fs::create_dir_all(base.join("rebase-apply")).unwrap();
        fs::write(base.join("rebase-apply/applying"), "").unwrap();
        assert_eq!(
            operation_in_progress(&base),
            Some("git am session".to_string())
        );
        fs::remove_dir_all(base.join("rebase-apply")).unwrap();

        // Cherry-pick takes precedence over revert ordering.
        fs::write(base.join("CHERRY_PICK_HEAD"), "abc\n").unwrap();
        assert_eq!(
            operation_in_progress(&base),
            Some("cherry-pick".to_string())
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn test_amend_preserves_author_date_and_updates_message() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "frist commit"], 10)
            .await
            .unwrap();

        let author_before = runner
            .run_read(&repo.path, &["log", "-1", "--format=%aI"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        let original_head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        // Add a forgotten file, then amend with a corrected message.
        let extra = repo.path.join("forgotten.txt");
        fs::write(&extra, "forgotten\n").unwrap();

        let amended = amend_commit(
            &runner,
            &repo.path,
            &["forgotten.txt".to_string()],
            "first commit (fixed)",
            None,
        )
        .await
        .expect("amend should succeed");

        assert_eq!(amended.subject, "first commit (fixed)");
        assert_ne!(amended.sha, original_head, "amend must rewrite the commit");

        let author_after = runner
            .run_read(&repo.path, &["log", "-1", "--format=%aI"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(
            author_before, author_after,
            "amend must preserve the author date"
        );

        // The forgotten file is now part of HEAD.
        let files = runner
            .run_read(&repo.path, &["show", "--name-only", "--format=", "HEAD"])
            .await
            .unwrap()
            .stdout_string();
        assert!(files.contains("forgotten.txt"));

        // A recoverable backup of the pre-amend commit exists.
        let backups = list_backups(&runner, &repo.path).await.unwrap();
        assert!(backups.iter().any(|b| b.kind == "amend"));

        // Recovery restores the original commit.
        let amend_backup = backups.iter().find(|b| b.kind == "amend").unwrap();
        restore_backup(&runner, &repo.path, &amend_backup.r#ref)
            .await
            .unwrap();
        let restored = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(restored, original_head);
    }

    #[tokio::test]
    async fn test_undo_last_commit_soft_resets_and_keeps_message() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        let c1 = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&f, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2 subject"], 10)
            .await
            .unwrap();

        let result = undo_last_commit(&runner, &repo.path)
            .await
            .expect("undo should succeed");

        // HEAD moved back to c1.
        let new_head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(new_head, c1);

        // Message is preserved for re-commit.
        assert_eq!(result.undone.subject, "c2 subject");
        assert!(result.message.contains("c2 subject"));

        // The undone changes are staged (soft reset), not lost.
        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.contains("M  file.txt"),
            "undone change must remain staged: {}",
            status
        );

        // A recoverable backup of the undone commit exists and restores it.
        let backups = list_backups(&runner, &repo.path).await.unwrap();
        let undo_backup = backups.iter().find(|b| b.kind == "undo").unwrap();
        restore_backup(&runner, &repo.path, &undo_backup.r#ref)
            .await
            .unwrap();
        let restored = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_ne!(restored, c1);
        assert_eq!(fs::read_to_string(&f).unwrap(), "v2\n");
    }

    #[tokio::test]
    async fn test_undo_and_amend_refuse_mid_merge() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();

        // Simulate a merge in progress.
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        fs::write(git_dir.join("MERGE_HEAD"), "abc\n").unwrap();

        let undo_err = undo_last_commit(&runner, &repo.path).await;
        assert!(undo_err.is_err(), "undo must refuse mid-merge");
        assert_eq!(undo_err.unwrap_err().code, "Conflict");

        let amend_err = amend_commit(&runner, &repo.path, &[], "nope", None).await;
        assert!(amend_err.is_err(), "amend must refuse mid-merge");
        assert_eq!(amend_err.unwrap_err().code, "Conflict");
    }

    #[tokio::test]
    async fn test_undo_refuses_on_unborn_or_initial_commit() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        // Unborn HEAD (no commits yet).
        let unborn_err = undo_last_commit(&runner, &repo.path).await;
        assert!(unborn_err.is_err());
        assert_eq!(unborn_err.unwrap_err().code, "Other");

        // Single initial commit has no parent to reset to.
        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "root"], 10)
            .await
            .unwrap();

        let root_err = undo_last_commit(&runner, &repo.path).await;
        assert!(root_err.is_err(), "must refuse to undo the initial commit");
        assert!(root_err.unwrap_err().message.contains("initial commit"));
    }

    #[tokio::test]
    async fn test_checkout_commit_detaches_and_returns_to_branch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        let c1 = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&f, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2"], 10)
            .await
            .unwrap();
        let branch = runner
            .run_read(&repo.path, &["symbolic-ref", "--short", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        checkout_commit(&runner, &repo.path, &c1)
            .await
            .expect("checking out a historical commit should detach");

        let head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(head, c1);
        assert_eq!(
            fs::read_to_string(&f).unwrap(),
            "v1\n",
            "the old contents are checked out"
        );
        let symbolic = runner
            .run_read(&repo.path, &["symbolic-ref", "-q", "HEAD"])
            .await
            .unwrap();
        assert!(!symbolic.success(), "HEAD must be detached at the commit");

        crate::git::refs::checkout_branch(&runner, &repo.path, &branch)
            .await
            .expect("returning to the branch should work");
        assert_eq!(fs::read_to_string(&f).unwrap(), "v2\n");
    }

    #[tokio::test]
    async fn test_checkout_commit_refuses_to_overwrite_dirty_files() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        let c1 = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&f, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2"], 10)
            .await
            .unwrap();
        let c2 = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&f, "uncommitted\n").unwrap();
        let err = checkout_commit(&runner, &repo.path, &c1)
            .await
            .expect_err("git refuses a checkout that would overwrite local changes");
        assert_eq!(err.code, "Dirty");

        let head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(head, c2, "a refused checkout leaves HEAD alone");
        assert_eq!(
            fs::read_to_string(&f).unwrap(),
            "uncommitted\n",
            "the local change is never discarded"
        );
    }

    #[tokio::test]
    async fn test_checkout_commit_refuses_mid_merge() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        let c1 = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        fs::write(git_dir.join("MERGE_HEAD"), "abc\n").unwrap();

        let err = checkout_commit(&runner, &repo.path, &c1)
            .await
            .expect_err("checkout must refuse while a merge is in progress");
        assert_eq!(err.code, "Conflict");
        assert!(err.message.contains("merge"));
    }

    #[tokio::test]
    async fn test_undo_refuses_a_pushed_tip() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "c1"], 10)
            .await
            .unwrap();
        fs::write(&f, "v2\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "c2"], 10)
            .await
            .unwrap();
        let head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        let bare = std::env::temp_dir().join(format!("vantage_bare_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&bare).unwrap();
        runner
            .run_write(&bare, &["init", "--bare"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &["remote", "add", "origin", &bare.to_string_lossy()],
                10,
            )
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["push", "-u", "origin", "HEAD"], 10)
            .await
            .unwrap();

        assert!(
            check_pushed(&runner, &repo.path, &head).await.unwrap(),
            "the pushed tip is on the remote"
        );

        let err = undo_last_commit(&runner, &repo.path)
            .await
            .expect_err("a published commit must not be undone");
        assert_eq!(err.code, "Pushed");
        assert!(err.message.contains("already on the remote"), "{err}");

        let still = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(still, head, "the refused undo leaves HEAD where it was");

        let _ = fs::remove_dir_all(&bare);
    }

    #[tokio::test]
    async fn test_amend_message_only_without_paths() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "typo msg"], 10)
            .await
            .unwrap();

        let amended = amend_commit(&runner, &repo.path, &[], "fixed msg", None)
            .await
            .expect("message-only amend should succeed");
        assert_eq!(amended.subject, "fixed msg");

        // No working-tree changes should have been introduced.
        let status = runner
            .run_read(&repo.path, &["status", "--porcelain"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            status.trim().is_empty(),
            "index must stay clean: {}",
            status
        );
    }

    #[tokio::test]
    async fn test_amend_preserves_existing_body_when_body_not_supplied() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &[
                    "commit",
                    "-m",
                    "original subject",
                    "-m",
                    "Original body line one.\nOriginal body line two.",
                ],
                10,
            )
            .await
            .unwrap();

        // A message-only amend with no body argument must not delete the body.
        let amended = amend_commit(&runner, &repo.path, &[], "edited subject", None)
            .await
            .expect("clean-tree amend should succeed");
        assert_eq!(amended.subject, "edited subject");
        assert_eq!(
            amended.body, "Original body line one.\nOriginal body line two.",
            "an unspecified body must be carried over from the original commit"
        );
    }

    #[tokio::test]
    async fn test_amend_uses_the_edited_body() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &["commit", "-m", "subject", "-m", "Original body"],
                10,
            )
            .await
            .unwrap();

        let amended = amend_commit(
            &runner,
            &repo.path,
            &[],
            "subject",
            Some("Edited body\n\nWith a second paragraph."),
        )
        .await
        .expect("edited body amend should succeed");
        assert_eq!(amended.body, "Edited body\n\nWith a second paragraph.");
    }

    #[tokio::test]
    async fn test_amend_clears_the_body_when_explicitly_empty() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &["commit", "-m", "subject", "-m", "Body to clear"],
                10,
            )
            .await
            .unwrap();

        // `Some("")` means the user cleared the Description field.
        let amended = amend_commit(&runner, &repo.path, &[], "subject", Some(""))
            .await
            .expect("clearing the body should succeed");
        assert!(amended.body.is_empty());
    }

    #[tokio::test]
    async fn test_amend_refuses_without_a_head_commit() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let error = amend_commit(&runner, &repo.path, &[], "nope", None)
            .await
            .expect_err("an unborn HEAD has nothing to amend");
        assert_eq!(error.code, "Other");
        assert!(error.message.contains("no commits to amend"));
    }

    #[tokio::test]
    async fn test_amend_refuses_an_empty_summary() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "subject"], 10)
            .await
            .unwrap();

        let error = amend_commit(&runner, &repo.path, &[], "   ", Some("body"))
            .await
            .expect_err("an empty subject must be rejected");
        assert_eq!(error.code, "Other");
        assert!(error.message.contains("cannot be empty"));
    }

    #[test]
    fn test_operation_command_mapping() {
        assert_eq!(
            continue_args(OperationKind::Merge),
            &["merge", "--continue"]
        );
        assert_eq!(
            continue_args(OperationKind::Rebase),
            &["rebase", "--continue"]
        );
        assert_eq!(
            continue_args(OperationKind::CherryPick),
            &["cherry-pick", "--continue"]
        );
        assert_eq!(
            continue_args(OperationKind::Revert),
            &["revert", "--continue"]
        );
        assert_eq!(continue_args(OperationKind::Am), &["am", "--continue"]);

        assert_eq!(abort_args(OperationKind::Merge), &["merge", "--abort"]);
        assert_eq!(abort_args(OperationKind::Rebase), &["rebase", "--abort"]);
        assert_eq!(
            abort_args(OperationKind::CherryPick),
            &["cherry-pick", "--abort"]
        );
        assert_eq!(abort_args(OperationKind::Revert), &["revert", "--abort"]);
        assert_eq!(abort_args(OperationKind::Am), &["am", "--abort"]);
    }

    #[tokio::test]
    async fn test_conflict_blocks_commit_and_continue_resolves() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();

        let base_branch = runner
            .run_read(&repo.path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        runner
            .run_write(&repo.path, &["checkout", "-b", "other"], 10)
            .await
            .unwrap();
        fs::write(&f, "other\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "other"], 10)
            .await
            .unwrap();

        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        fs::write(&f, "base two\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "base two"], 10)
            .await
            .unwrap();

        // Conflict the merge.
        let merge_out = runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        assert!(!merge_out.success(), "merge should conflict");

        // Unmerged path is reported and the operation is detected.
        let paths = unmerged_paths(&runner, &repo.path).await.unwrap();
        assert_eq!(paths, vec!["f.txt".to_string()]);

        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), Some(OperationKind::Merge));

        // Commit is refused with a message naming the remaining file.
        let err = commit(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "should not commit",
            None,
            &[],
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "Conflict");
        assert!(err.message.contains("f.txt"), "message: {}", err.message);

        // Continue while unresolved surfaces the file list.
        let err = continue_operation(&runner, &repo.path).await.unwrap_err();
        assert_eq!(err.code, "Conflict");
        assert!(err.message.contains("f.txt"), "message: {}", err.message);

        // Resolve, then continue succeeds and clears the operation.
        fs::write(&f, "resolved\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        continue_operation(&runner, &repo.path)
            .await
            .expect("continue should succeed once conflicts are resolved");
        assert_eq!(
            detect_operation(&get_real_git_dir(&runner, &repo.path).await.unwrap()),
            None
        );
    }

    #[tokio::test]
    async fn test_rebase_operation_reports_branch_and_continues() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        let base_branch = runner
            .run_read(&repo.path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        runner
            .run_write(&repo.path, &["checkout", "-b", "topic"], 10)
            .await
            .unwrap();
        fs::write(&f, "topic\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "topic"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        fs::write(&f, "base two\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "base two"], 10)
            .await
            .unwrap();

        let rebase_out = runner
            .run_write(&repo.path, &["rebase", "topic"], 20)
            .await
            .unwrap();
        assert!(!rebase_out.success(), "rebase should conflict");

        // HEAD is detached during a rebase; head-name still maps it to the
        // branch the UI is viewing.
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), Some(OperationKind::Rebase));
        assert_eq!(
            crate::git::status::rebase_head_branch(&git_dir),
            Some(base_branch.clone())
        );
        assert_eq!(
            unmerged_paths(&runner, &repo.path).await.unwrap(),
            ["f.txt"]
        );

        abort_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), None);
        assert_eq!(fs::read_to_string(&f).unwrap(), "base two\n");
        assert_eq!(
            runner
                .run_read(&repo.path, &["rev-parse", "--abbrev-ref", "HEAD"])
                .await
                .unwrap()
                .stdout_string()
                .trim(),
            base_branch,
            "aborting a detached rebase returns to the branch it started from"
        );

        // Rebase again and finish it.
        runner
            .run_write(&repo.path, &["rebase", "topic"], 20)
            .await
            .unwrap();
        fs::write(&f, "resolved\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        continue_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), None);
        let subject = runner
            .run_read(&repo.path, &["log", "-1", "--format=%s"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(subject.trim(), "base two");
    }

    #[tokio::test]
    async fn test_commit_and_amend_accept_one_off_author() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        fs::write(repo.path.join("f.txt"), "one\n").unwrap();

        let author = CommitAuthor {
            name: "Ada Lovelace".to_string(),
            email: "ada@example.com".to_string(),
        };
        commit_with_author(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "authored",
            None,
            &[],
            Some(&author),
        )
        .await
        .unwrap();

        let log = runner
            .run_read(&repo.path, &["log", "-1", "--format=%an%x1f%ae"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(log.trim(), "Ada Lovelace\u{1f}ada@example.com");

        // The override is per-command: the repository config is untouched.
        let configured = runner
            .run_read(&repo.path, &["config", "user.name"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(configured.trim(), "Vantage Test");

        let amended_author = CommitAuthor {
            name: "Grace Hopper".to_string(),
            email: "grace@example.com".to_string(),
        };
        amend_commit_with_author(
            &runner,
            &repo.path,
            &[],
            "authored again",
            None,
            Some(&amended_author),
        )
        .await
        .unwrap();

        let amended = runner
            .run_read(&repo.path, &["log", "-1", "--format=%an%x1f%ae%x1f%s"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(
            amended.trim(),
            "Grace Hopper\u{1f}grace@example.com\u{1f}authored again"
        );
    }

    #[tokio::test]
    async fn test_commit_rejects_invalid_one_off_author() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        fs::write(repo.path.join("f.txt"), "one\n").unwrap();

        let author = CommitAuthor {
            name: "Ada".to_string(),
            email: "not-an-email".to_string(),
        };
        let err = commit_with_author(
            &runner,
            &repo.path,
            &["f.txt".to_string()],
            "nope",
            None,
            &[],
            Some(&author),
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, "Validation");
    }

    #[tokio::test]
    async fn stage_paths_stages_exactly_the_given_list() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("a.txt"), "a\n").unwrap();
        fs::write(repo.path.join("b.txt"), "b\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "a.txt", "b.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        // One modified, one brand new, one left alone.
        fs::write(repo.path.join("a.txt"), "a changed\n").unwrap();
        fs::write(repo.path.join("c.txt"), "c\n").unwrap();
        fs::write(repo.path.join("b.txt"), "b changed\n").unwrap();

        stage_paths(
            &runner,
            &repo.path,
            &["a.txt".to_string(), "c.txt".to_string()],
        )
        .await
        .unwrap();

        let staged = runner
            .run_read(&repo.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert!(staged.contains("a.txt"), "staged: {staged}");
        assert!(staged.contains("c.txt"), "untracked path must be staged");
        assert!(
            !staged.contains("b.txt"),
            "a path outside the list must stay unstaged"
        );
        assert_eq!(
            fs::read_to_string(repo.path.join("b.txt")).unwrap(),
            "b changed\n",
            "staging must not touch working-tree content"
        );
    }

    #[tokio::test]
    async fn test_stage_and_unstage_every_path() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("tracked.txt"), "tracked\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "tracked.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        // One modified file plus one never-tracked file.
        fs::write(repo.path.join("tracked.txt"), "tracked changed\n").unwrap();
        fs::write(repo.path.join("fresh.txt"), "fresh\n").unwrap();
        stage_all(&runner, &repo.path).await.unwrap();

        let staged = runner
            .run_read(&repo.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert!(staged.contains("tracked.txt"), "staged: {staged}");
        assert!(staged.contains("fresh.txt"), "untracked must be staged too");

        unstage_all(&runner, &repo.path).await.unwrap();
        let staged = runner
            .run_read(&repo.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert!(staged.trim().is_empty(), "index should be clean again");
        assert_eq!(
            fs::read_to_string(repo.path.join("fresh.txt")).unwrap(),
            "fresh\n",
            "unstaging must not delete working-tree content"
        );

        // Unborn HEAD: nothing to restore from, so the index is dropped.
        let unborn = TempTestRepo::new(&runner).await;
        fs::write(unborn.path.join("new.txt"), "new\n").unwrap();
        stage_all(&runner, &unborn.path).await.unwrap();
        unstage_all(&runner, &unborn.path).await.unwrap();
        let staged = runner
            .run_read(&unborn.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert!(staged.trim().is_empty());
        assert!(unborn.path.join("new.txt").exists());
    }

    #[tokio::test]
    async fn test_stage_and_unstage_single_paths() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        fs::write(repo.path.join("keep.txt"), "keep\n").unwrap();
        fs::write(repo.path.join("*.txt"), "literal\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "keep.txt", "*.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        // Stage only the file literally named "*.txt"; `keep.txt` stays dirty.
        fs::write(repo.path.join("keep.txt"), "keep changed\n").unwrap();
        fs::write(repo.path.join("*.txt"), "literal changed\n").unwrap();
        stage_path(&runner, &repo.path, "*.txt").await.unwrap();

        let staged = runner
            .run_read(&repo.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(staged.trim(), "*.txt");
        assert_eq!(
            fs::read_to_string(repo.path.join("*.txt")).unwrap(),
            "literal changed\n",
            "staging must not touch working-tree content"
        );

        unstage_path(&runner, &repo.path, "*.txt").await.unwrap();
        let staged = runner
            .run_read(&repo.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert!(staged.trim().is_empty(), "index should be clean again");
        assert_eq!(
            fs::read_to_string(repo.path.join("*.txt")).unwrap(),
            "literal changed\n",
            "unstaging must not touch working-tree content"
        );

        // Unborn HEAD: `restore --staged` has no commit to restore from.
        let unborn = TempTestRepo::new(&runner).await;
        fs::write(unborn.path.join("new.txt"), "new\n").unwrap();
        stage_path(&runner, &unborn.path, "new.txt").await.unwrap();
        unstage_path(&runner, &unborn.path, "new.txt")
            .await
            .unwrap();

        let staged = runner
            .run_read(&unborn.path, &["diff", "--cached", "--name-only"])
            .await
            .unwrap()
            .stdout_string();
        assert!(
            staged.trim().is_empty(),
            "unborn HEAD should fall back to dropping the index entry"
        );
        assert_eq!(
            fs::read_to_string(unborn.path.join("new.txt")).unwrap(),
            "new\n"
        );
    }

    #[tokio::test]
    async fn test_abort_operation_refused_when_nothing_in_progress() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();

        let err = abort_operation(&runner, &repo.path).await.unwrap_err();
        assert!(
            err.message.contains("no merge") || err.message.contains("No merge"),
            "message: {}",
            err.message
        );
    }

    // ---- conflict resolution --------------------------------------------

    /// Create a merge conflict on `f.txt`: the checked-out branch has `main`,
    /// the `other` branch has `other`, both edited from a `base` commit.
    /// Returns the checked-out branch name.
    async fn start_conflicting_merge(runner: &GitRunner, repo: &TempTestRepo) -> String {
        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        let base_branch = runner
            .run_read(&repo.path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        runner
            .run_write(&repo.path, &["checkout", "-b", "other"], 10)
            .await
            .unwrap();
        fs::write(&f, "other\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "other"], 10)
            .await
            .unwrap();

        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        fs::write(&f, "main\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "main"], 10)
            .await
            .unwrap();

        let out = runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        assert!(!out.success(), "merge should conflict");
        base_branch
    }

    async fn head_sha(runner: &GitRunner, repo: &TempTestRepo) -> String {
        runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string()
    }

    async fn branch_name(runner: &GitRunner, repo: &TempTestRepo) -> String {
        runner
            .run_read(&repo.path, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string()
    }

    #[test]
    fn test_parse_conflict_entries_stage_matrix() {
        let input = b"100644 aaa 1\tf.txt\x00100644 bbb 2\tf.txt\x00100644 ccc 3\tf.txt\x00100644 ddd 2\tadd-add.txt\x00100644 eee 3\tadd-add.txt\x00100644 fff 1\tdel.txt\x00100644 ggg 2\tdel.txt\x00";
        let entries = parse_conflict_entries(input);
        assert_eq!(entries.len(), 3);

        let both = &entries[0];
        assert_eq!(both.path, "f.txt");
        assert!(both.has_base && both.has_ours && both.has_theirs);
        assert_eq!(both.kind_label(), "modified in both");
        assert!(both.has_side(ConflictSide::Ours));
        assert!(!both.side_deletes(ConflictSide::Theirs));

        let added = &entries[1];
        assert!(!added.has_base && added.has_ours && added.has_theirs);
        assert_eq!(added.kind_label(), "added in both");

        let deleted = &entries[2];
        assert!(deleted.has_base && deleted.has_ours && !deleted.has_theirs);
        assert_eq!(deleted.kind_label(), "deleted by them");
        assert!(deleted.side_deletes(ConflictSide::Theirs));
        assert!(!deleted.side_deletes(ConflictSide::Ours));
    }

    #[tokio::test]
    async fn test_conflict_entries_report_the_merge_stage_matrix() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        start_conflicting_merge(&runner, &repo).await;

        let entries = conflict_entries(&runner, &repo.path).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "f.txt");
        assert!(entries[0].has_base && entries[0].has_ours && entries[0].has_theirs);
        assert_eq!(entries[0].kind_label(), "modified in both");
    }

    #[tokio::test]
    async fn test_resolve_conflict_takes_each_side_and_stages_it() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        start_conflicting_merge(&runner, &repo).await;

        // Theirs: the incoming branch's content, staged.
        resolve_conflict(&runner, &repo.path, "f.txt", ConflictSide::Theirs)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "other\n");
        assert!(unmerged_paths(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
        let staged = runner
            .run_read(&repo.path, &["show", ":f.txt"])
            .await
            .unwrap()
            .stdout_string();
        assert_eq!(staged, "other\n", "the resolution must be what is staged");

        // Redo the conflict and take ours this time.
        runner
            .run_write(&repo.path, &["merge", "--abort"], 20)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        resolve_conflict(&runner, &repo.path, "f.txt", ConflictSide::Ours)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "main\n");
        assert!(unmerged_paths(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_resolve_conflict_deletion_side_removes_the_file() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let d = repo.path.join("d.txt");

        fs::write(&d, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "d.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        let base_branch = branch_name(&runner, &repo).await;

        runner
            .run_write(&repo.path, &["checkout", "-b", "other"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["rm", "-q", "d.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "delete"], 10)
            .await
            .unwrap();

        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        fs::write(&d, "main\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "modify"], 10)
            .await
            .unwrap();
        let out = runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        assert!(!out.success(), "modify/delete should conflict");

        let entries = conflict_entries(&runner, &repo.path).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].has_base && entries[0].has_ours && !entries[0].has_theirs);
        assert!(entries[0].side_deletes(ConflictSide::Theirs));

        resolve_conflict(&runner, &repo.path, "d.txt", ConflictSide::Theirs)
            .await
            .unwrap();
        assert!(!d.exists(), "taking the deleting side removes the file");
        assert!(unmerged_paths(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_resolve_conflict_refuses_a_path_that_is_not_unmerged() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        fs::write(repo.path.join("clean.txt"), "clean\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "clean.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();

        let err = resolve_conflict(&runner, &repo.path, "clean.txt", ConflictSide::Ours)
            .await
            .unwrap_err();
        assert_eq!(err.code, "Conflict");
        assert!(
            err.message.contains("clean.txt"),
            "message: {}",
            err.message
        );
    }

    #[tokio::test]
    async fn test_resolve_conflict_treats_the_path_as_literal() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let glob = repo.path.join("*.txt");
        let plain = repo.path.join("a.txt");
        for f in [&glob, &plain] {
            fs::write(f, "base\n").unwrap();
        }
        runner
            .run_write(&repo.path, &["add", "-A"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        let base_branch = branch_name(&runner, &repo).await;

        runner
            .run_write(&repo.path, &["checkout", "-b", "other"], 10)
            .await
            .unwrap();
        for f in [&glob, &plain] {
            fs::write(f, "other\n").unwrap();
        }
        runner
            .run_write(&repo.path, &["commit", "-am", "other"], 10)
            .await
            .unwrap();

        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        for f in [&glob, &plain] {
            fs::write(f, "main\n").unwrap();
        }
        runner
            .run_write(&repo.path, &["commit", "-am", "main"], 10)
            .await
            .unwrap();
        let out = runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        assert!(!out.success(), "both files should conflict");
        let plain_before = fs::read_to_string(&plain).unwrap();
        assert!(plain_before.contains("<<<<<<<"), "a.txt is conflicted");

        // The path is a file literally named `*.txt`; without literal
        // pathspecs git would expand it and also take `a.txt`.
        resolve_conflict(&runner, &repo.path, "*.txt", ConflictSide::Theirs)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&glob).unwrap(), "other\n");
        assert_eq!(
            unmerged_paths(&runner, &repo.path).await.unwrap(),
            ["a.txt"],
            "resolving `*.txt` must leave the glob-matched a.txt unmerged"
        );
        assert_eq!(
            fs::read_to_string(&plain).unwrap(),
            plain_before,
            "the working tree of a.txt is untouched"
        );
    }

    #[tokio::test]
    async fn test_resolve_conflict_rename_delete_takes_each_side() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let old = repo.path.join("old.txt");
        let renamed = repo.path.join("renamed.txt");
        fs::write(&old, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "-A"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        let base_branch = branch_name(&runner, &repo).await;

        runner
            .run_write(&repo.path, &["checkout", "-b", "other"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["mv", "old.txt", "renamed.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "rename"], 10)
            .await
            .unwrap();

        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["rm", "-q", "old.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "delete"], 10)
            .await
            .unwrap();

        let out = runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        assert!(!out.success(), "rename/delete should conflict");

        // The renamed path keeps the base stage and the renamed side only.
        let entries = conflict_entries(&runner, &repo.path).await.unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "renamed.txt");
        assert!(entries[0].has_base && !entries[0].has_ours && entries[0].has_theirs);
        assert_eq!(entries[0].kind_label(), "deleted by us");

        // Taking their side keeps the renamed file.
        resolve_conflict(&runner, &repo.path, "renamed.txt", ConflictSide::Theirs)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&renamed).unwrap(), "base\n");
        assert!(unmerged_paths(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());

        // Redo the merge and take our side, which deleted it.
        runner
            .run_write(&repo.path, &["merge", "--abort"], 20)
            .await
            .unwrap();
        let out = runner
            .run_write(&repo.path, &["merge", "other"], 20)
            .await
            .unwrap();
        assert!(!out.success());
        resolve_conflict(&runner, &repo.path, "renamed.txt", ConflictSide::Ours)
            .await
            .unwrap();
        assert!(!renamed.exists(), "our side deleted the renamed file");
        assert!(unmerged_paths(&runner, &repo.path)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn test_continue_precheck_names_files_without_mutating() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        start_conflicting_merge(&runner, &repo).await;
        let before = head_sha(&runner, &repo).await;

        let err = continue_operation(&runner, &repo.path).await.unwrap_err();
        assert_eq!(err.code, "Conflict");
        assert!(err.message.contains("f.txt"), "message: {}", err.message);
        assert!(
            err.message.contains("resolve"),
            "message should say what to do: {}",
            err.message
        );

        // The pre-check must not have run git's continue (which would have
        // written a merge commit or changed HEAD).
        assert_eq!(head_sha(&runner, &repo).await, before);
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), Some(OperationKind::Merge));
    }

    #[tokio::test]
    async fn test_abort_operation_restores_head_for_each_kind() {
        let runner = GitRunner::new();

        // Merge.
        let repo = TempTestRepo::new(&runner).await;
        let base_branch = start_conflicting_merge(&runner, &repo).await;
        let before = head_sha(&runner, &repo).await;
        abort_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(head_sha(&runner, &repo).await, before);
        assert_eq!(branch_name(&runner, &repo).await, base_branch);
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), None);

        // Cherry-pick.
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["checkout", "-b", "topic"], 10)
            .await
            .unwrap();
        fs::write(&f, "topic\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "topic"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["checkout", "-"], 10)
            .await
            .unwrap();
        fs::write(&f, "main\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "main"], 10)
            .await
            .unwrap();
        let before = head_sha(&runner, &repo).await;
        let out = runner
            .run_write(&repo.path, &["cherry-pick", "topic"], 20)
            .await
            .unwrap();
        assert!(!out.success(), "cherry-pick should conflict");
        abort_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(head_sha(&runner, &repo).await, before);

        // Revert: the commit is conflicted by a later edit of the same line.
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        fs::write(&f, "one\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "one"], 10)
            .await
            .unwrap();
        let one = head_sha(&runner, &repo).await;
        fs::write(&f, "two\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "two"], 10)
            .await
            .unwrap();
        let before = head_sha(&runner, &repo).await;
        let out = runner
            .run_write(&repo.path, &["revert", "--no-edit", &one], 20)
            .await
            .unwrap();
        assert!(!out.success(), "revert should conflict");
        abort_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(head_sha(&runner, &repo).await, before);
    }

    #[tokio::test]
    async fn test_am_operation_is_detected_and_aborted() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("f.txt");
        let patches = repo.path.join("patches");
        fs::create_dir_all(&patches).unwrap();

        fs::write(&f, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "f.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "base"], 10)
            .await
            .unwrap();
        let base_branch = branch_name(&runner, &repo).await;

        runner
            .run_write(&repo.path, &["checkout", "-b", "topic"], 10)
            .await
            .unwrap();
        fs::write(&f, "topic\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "topic"], 10)
            .await
            .unwrap();
        runner
            .run_write(
                &repo.path,
                &["format-patch", "-1", "-o", patches.to_str().unwrap()],
                20,
            )
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["checkout", &base_branch], 10)
            .await
            .unwrap();
        fs::write(&f, "main\n").unwrap();
        runner
            .run_write(&repo.path, &["commit", "-am", "main"], 10)
            .await
            .unwrap();

        let patch = fs::read_dir(&patches)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path().to_string_lossy().to_string())
            .next()
            .expect("one patch");
        let before = head_sha(&runner, &repo).await;
        let out = runner
            .run_write(&repo.path, &["am", &patch], 20)
            .await
            .unwrap();
        assert!(!out.success(), "am should conflict");

        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), Some(OperationKind::Am));

        abort_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(head_sha(&runner, &repo).await, before);
        assert_eq!(branch_name(&runner, &repo).await, base_branch);
        assert_eq!(detect_operation(&git_dir), None);
    }

    async fn commit_test_file(
        runner: &GitRunner,
        repo_path: &Path,
        file: &str,
        contents: &str,
        message: &str,
    ) -> String {
        fs::write(repo_path.join(file), contents).unwrap();
        runner
            .run_write(repo_path, &["add", file], 10)
            .await
            .unwrap();
        runner
            .run_write(repo_path, &["commit", "-m", message], 10)
            .await
            .unwrap();
        runner
            .run_read(repo_path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string()
    }

    async fn subjects(runner: &GitRunner, repo_path: &Path) -> Vec<String> {
        runner
            .run_read(repo_path, &["log", "--format=%s"])
            .await
            .unwrap()
            .stdout_string()
            .lines()
            .map(str::to_string)
            .collect()
    }

    async fn tree_sha(runner: &GitRunner, repo_path: &Path, rev: &str) -> String {
        runner
            .run_read(repo_path, &["rev-parse", &format!("{rev}^{{tree}}")])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string()
    }

    #[tokio::test]
    async fn test_squash_commits_into_one_with_message_and_backup() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        commit_test_file(&runner, &repo.path, "a.txt", "a\n", "first").await;
        let c2 = commit_test_file(&runner, &repo.path, "b.txt", "b\n", "second").await;
        let c3 = commit_test_file(&runner, &repo.path, "c.txt", "c\n", "third").await;
        let tree_before = tree_sha(&runner, &repo.path, "HEAD").await;

        let squashed = squash_commits(
            &runner,
            &repo.path,
            &c2,
            "Combined work",
            Some("Includes second and third"),
        )
        .await
        .expect("squash should succeed");
        assert_eq!(squashed.subject, "Combined work");
        assert_eq!(squashed.body, "Includes second and third");
        assert_eq!(
            subjects(&runner, &repo.path).await,
            vec!["Combined work", "first"]
        );
        assert_eq!(
            tree_sha(&runner, &repo.path, "HEAD").await,
            tree_before,
            "squash must preserve the final tree"
        );
        assert_eq!(
            runner
                .run_read(&repo.path, &["status", "--porcelain"])
                .await
                .unwrap()
                .stdout_string()
                .trim(),
            "",
            "working tree must stay clean"
        );

        let backups = list_backups(&runner, &repo.path).await.unwrap();
        let backup = backups
            .iter()
            .find(|b| b.kind == "squash")
            .expect("a squash backup must be recorded");
        // Recovery restores the exact pre-squash history.
        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .unwrap();
        let restored = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(restored, c3);
    }

    #[tokio::test]
    async fn test_squash_refuses_dirty_pushed_merge_and_initial_ranges() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        // Root commit only: squashing down to it is refused.
        let root = commit_test_file(&runner, &repo.path, "a.txt", "a\n", "root").await;
        fs::write(repo.path.join("b.txt"), "b\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "b.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "second"], 10)
            .await
            .unwrap();
        let second = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        commit_test_file(&runner, &repo.path, "c.txt", "c\n", "third").await;
        let root_err = squash_commits(&runner, &repo.path, &root, "combined", None)
            .await
            .unwrap_err();
        assert!(
            root_err.message.contains("initial commit"),
            "message: {}",
            root_err.message
        );

        // Dirty tree is refused before any backup or move.
        fs::write(repo.path.join("a.txt"), "dirty\n").unwrap();
        let dirty_err = squash_commits(&runner, &repo.path, &second, "combined", None)
            .await
            .unwrap_err();
        assert_eq!(dirty_err.code, "Dirty");
        assert_eq!(
            fs::read_to_string(repo.path.join("a.txt")).unwrap(),
            "dirty\n"
        );
        fs::write(repo.path.join("a.txt"), "a\n").unwrap();

        // A commit reachable from a remote branch is refused.
        runner
            .run_write(
                &repo.path,
                &["update-ref", "refs/remotes/origin/main", &second],
                10,
            )
            .await
            .unwrap();
        let pushed_err = squash_commits(&runner, &repo.path, &second, "combined", None)
            .await
            .unwrap_err();
        assert!(
            pushed_err.message.contains("already on the remote"),
            "message: {}",
            pushed_err.message
        );
        runner
            .run_write(
                &repo.path,
                &["update-ref", "-d", "refs/remotes/origin/main"],
                10,
            )
            .await
            .unwrap();
        assert!(
            list_backups(&runner, &repo.path).await.unwrap().is_empty(),
            "refusals must not leave backup refs"
        );

        // A merge commit in the range is refused.
        runner
            .run_write(&repo.path, &["checkout", "-b", "side"], 10)
            .await
            .unwrap();
        commit_test_file(&runner, &repo.path, "side.txt", "s\n", "side work").await;
        runner
            .run_write(&repo.path, &["checkout", "-"], 10)
            .await
            .unwrap();
        commit_test_file(&runner, &repo.path, "main.txt", "m\n", "main work").await;
        runner
            .run_write(
                &repo.path,
                &["merge", "--no-ff", "side", "-m", "merge side"],
                10,
            )
            .await
            .unwrap();
        let merge_err = squash_commits(&runner, &repo.path, &second, "combined", None)
            .await
            .unwrap_err();
        assert!(
            merge_err.message.contains("merge commit"),
            "message: {}",
            merge_err.message
        );
    }

    #[tokio::test]
    async fn test_squash_refuses_in_progress_operation() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        commit_test_file(&runner, &repo.path, "a.txt", "a\n", "first").await;
        let second = commit_test_file(&runner, &repo.path, "b.txt", "b\n", "second").await;

        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        fs::write(git_dir.join("MERGE_HEAD"), format!("{second}\n")).unwrap();
        let err = squash_commits(&runner, &repo.path, &second, "combined", None)
            .await
            .unwrap_err();
        assert_eq!(err.code, "Conflict");
        assert!(
            err.message.contains("in progress"),
            "message: {}",
            err.message
        );
        let err = move_commit(&runner, &repo.path, &second, MoveDirection::Down)
            .await
            .unwrap_err();
        assert_eq!(err.code, "Conflict");
    }

    #[tokio::test]
    async fn test_move_commit_up_and_down_swap_adjacent_history() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        commit_test_file(&runner, &repo.path, "a.txt", "a\n", "init").await;
        let _a = commit_test_file(&runner, &repo.path, "b.txt", "b\n", "A").await;
        let b = commit_test_file(&runner, &repo.path, "c.txt", "c\n", "B").await;
        commit_test_file(&runner, &repo.path, "d.txt", "d\n", "C").await;
        let old_head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        let old_tree = tree_sha(&runner, &repo.path, "HEAD").await;

        // Move B up past C: newest-first becomes B, C, A, init.
        move_commit(&runner, &repo.path, &b, MoveDirection::Up)
            .await
            .expect("move up should succeed");
        assert_eq!(
            subjects(&runner, &repo.path).await,
            vec!["B", "C", "A", "init"]
        );
        assert_eq!(
            tree_sha(&runner, &repo.path, "HEAD").await,
            old_tree,
            "reordering must preserve the final tree"
        );
        assert_eq!(
            runner
                .run_read(&repo.path, &["status", "--porcelain"])
                .await
                .unwrap()
                .stdout_string()
                .trim(),
            "",
            "working tree must stay clean after a reorder"
        );
        let backups = list_backups(&runner, &repo.path).await.unwrap();
        let backup = backups
            .iter()
            .find(|b| b.kind == "reorder")
            .expect("a reorder backup must be recorded");
        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .unwrap();
        assert_eq!(
            subjects(&runner, &repo.path).await,
            vec!["C", "B", "A", "init"]
        );
        assert_eq!(
            runner
                .run_read(&repo.path, &["rev-parse", "HEAD"])
                .await
                .unwrap()
                .stdout_string()
                .trim()
                .to_string(),
            old_head
        );

        // Move B down past A: newest-first becomes C, A, B, init.
        move_commit(&runner, &repo.path, &b, MoveDirection::Down)
            .await
            .expect("move down should succeed");
        assert_eq!(
            subjects(&runner, &repo.path).await,
            vec!["C", "A", "B", "init"]
        );
        assert_eq!(tree_sha(&runner, &repo.path, "HEAD").await, old_tree);
        // Move the rewritten A up past C using its current SHA.
        let a_now = runner
            .run_read(&repo.path, &["rev-parse", "HEAD~1"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        move_commit(&runner, &repo.path, &a_now, MoveDirection::Up)
            .await
            .expect("move up uses the rewritten SHA");
        assert_eq!(
            subjects(&runner, &repo.path).await,
            vec!["A", "C", "B", "init"]
        );
        assert_eq!(tree_sha(&runner, &repo.path, "HEAD").await, old_tree);
    }

    #[tokio::test]
    async fn test_move_commit_refuses_boundaries_pushed_and_conflict() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let root = commit_test_file(&runner, &repo.path, "a.txt", "base\n", "init").await;
        let a = commit_test_file(&runner, &repo.path, "a.txt", "A\n", "A").await;
        let b = commit_test_file(&runner, &repo.path, "a.txt", "B\n", "B").await;

        // Dirty tree refused, nothing changed.
        fs::write(repo.path.join("untracked.txt"), "x\n").unwrap();
        let dirty = move_commit(&runner, &repo.path, &b, MoveDirection::Down)
            .await
            .unwrap_err();
        assert_eq!(dirty.code, "Dirty");
        fs::remove_file(repo.path.join("untracked.txt")).unwrap();

        // HEAD cannot move up; the initial commit cannot move either way.
        let head_up = move_commit(&runner, &repo.path, &b, MoveDirection::Up)
            .await
            .unwrap_err();
        assert!(
            head_up.message.contains("cannot move up"),
            "{}",
            head_up.message
        );
        let initial_down = move_commit(&runner, &repo.path, &root, MoveDirection::Down)
            .await
            .unwrap_err();
        assert!(
            initial_down.message.contains("initial commit"),
            "{}",
            initial_down.message
        );
        let initial_up = move_commit(&runner, &repo.path, &root, MoveDirection::Up)
            .await
            .unwrap_err();
        assert!(
            initial_up.message.contains("initial commit"),
            "{}",
            initial_up.message
        );

        // Pushed neighbor refuses the reorder.
        runner
            .run_write(
                &repo.path,
                &["update-ref", "refs/remotes/origin/main", &a],
                10,
            )
            .await
            .unwrap();
        let pushed = move_commit(&runner, &repo.path, &b, MoveDirection::Down)
            .await
            .unwrap_err();
        assert!(
            pushed.message.contains("already on the remote"),
            "{}",
            pushed.message
        );
        runner
            .run_write(
                &repo.path,
                &["update-ref", "-d", "refs/remotes/origin/main"],
                10,
            )
            .await
            .unwrap();

        // Swapping A and B conflicts on a.txt; the original history is
        // restored and no rebase or backup is left behind.
        let conflict = move_commit(&runner, &repo.path, &a, MoveDirection::Up)
            .await
            .unwrap_err();
        assert_eq!(conflict.code, "Conflict", "message: {}", conflict.message);
        assert_eq!(
            runner
                .run_read(&repo.path, &["rev-parse", "HEAD"])
                .await
                .unwrap()
                .stdout_string()
                .trim()
                .to_string(),
            b
        );
        assert_eq!(fs::read_to_string(repo.path.join("a.txt")).unwrap(), "B\n");
        assert_eq!(
            runner
                .run_read(&repo.path, &["status", "--porcelain"])
                .await
                .unwrap()
                .stdout_string()
                .trim(),
            ""
        );
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert!(operation_in_progress(&git_dir).is_none());
        assert!(
            list_backups(&runner, &repo.path).await.unwrap().is_empty(),
            "a conflicted reorder must clean up its backup ref"
        );
    }

    #[tokio::test]
    async fn test_move_commit_refuses_merge_commit_and_history_off_branch() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        commit_test_file(&runner, &repo.path, "base.txt", "base\n", "init").await;
        runner
            .run_write(&repo.path, &["checkout", "-b", "side"], 10)
            .await
            .unwrap();
        let side = commit_test_file(&runner, &repo.path, "side.txt", "s\n", "side").await;
        runner
            .run_write(&repo.path, &["checkout", "-"], 10)
            .await
            .unwrap();
        commit_test_file(&runner, &repo.path, "main.txt", "m\n", "main").await;
        let main_tip = commit_test_file(&runner, &repo.path, "main2.txt", "m2\n", "main 2").await;
        runner
            .run_write(
                &repo.path,
                &["merge", "--no-ff", "side", "-m", "merge side"],
                10,
            )
            .await
            .unwrap();
        let merge_sha = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        let merge_err = move_commit(&runner, &repo.path, &merge_sha, MoveDirection::Down)
            .await
            .unwrap_err();
        assert!(
            merge_err.message.contains("merge commit"),
            "{}",
            merge_err.message
        );

        // A commit only reachable through the second parent of a merge is not
        // on the first-parent chain and cannot be reordered here.
        let side_err = move_commit(&runner, &repo.path, &side, MoveDirection::Down)
            .await
            .unwrap_err();
        assert!(
            side_err.message.contains("first-parent"),
            "{}",
            side_err.message
        );

        // Reordering a commit below a merge would replay the merge through a
        // linear rebase, which flattens it; refuse and leave history intact.
        let below_merge_err = move_commit(&runner, &repo.path, &main_tip, MoveDirection::Down)
            .await
            .unwrap_err();
        assert!(
            below_merge_err.message.contains("merge commit"),
            "{}",
            below_merge_err.message
        );
        assert_eq!(
            runner
                .run_read(&repo.path, &["rev-parse", "HEAD"])
                .await
                .unwrap()
                .stdout_string()
                .trim(),
            merge_sha
        );
        assert_eq!(
            runner
                .run_read(&repo.path, &["status", "--porcelain"])
                .await
                .unwrap()
                .stdout_string()
                .trim(),
            ""
        );
        assert!(
            list_backups(&runner, &repo.path).await.unwrap().is_empty(),
            "a refused reorder must not leave a backup ref"
        );
    }
    #[tokio::test]
    async fn test_backup_browser_restores_and_deletes_tracked_discard() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        fs::write(&f, "v2\n").unwrap();
        let backup = discard(&runner, &repo.path, &["file.txt".to_string()])
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "v1\n");

        let listed = list_backups(&runner, &repo.path).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].r#ref, backup.r#ref);
        assert_eq!(listed[0].kind, "discard");

        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "v2\n");

        delete_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .unwrap();
        assert!(
            list_backups(&runner, &repo.path).await.unwrap().is_empty(),
            "deleting a backup removes its ref and metadata"
        );
        let ref_check = runner
            .run_read(&repo.path, &["rev-parse", "--verify", &backup.r#ref])
            .await
            .unwrap();
        assert!(!ref_check.success(), "backup ref must be gone");
    }

    #[tokio::test]
    async fn test_history_restore_refuses_a_dirty_working_tree() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();
        let head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        fs::write(&f, "amended\n").unwrap();
        amend_commit(
            &runner,
            &repo.path,
            &["file.txt".to_string()],
            "amended commit",
            None,
        )
        .await
        .unwrap();
        let backups = list_backups(&runner, &repo.path).await.unwrap();
        let amend_backup = backups.iter().find(|b| b.kind == "amend").unwrap();

        fs::write(&f, "unsaved work\n").unwrap();
        let err = restore_backup(&runner, &repo.path, &amend_backup.r#ref)
            .await
            .unwrap_err();
        assert!(
            err.message.contains("uncommitted changes"),
            "message: {}",
            err.message
        );
        assert_eq!(fs::read_to_string(&f).unwrap(), "unsaved work\n");
        let still_head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_ne!(still_head, head, "a refused restore must not move HEAD");

        fs::write(&f, "amended\n").unwrap();
        restore_backup(&runner, &repo.path, &amend_backup.r#ref)
            .await
            .unwrap();
        let restored_head = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(restored_head, head);
    }

    #[tokio::test]
    async fn test_untracked_trash_list_restore_overwrite_guard_and_delete() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let sub = repo.path.join("notes");
        fs::create_dir_all(&sub).unwrap();
        let f = sub.join("new.txt");
        fs::write(&f, "hello trash\n").unwrap();
        let backup = discard(&runner, &repo.path, &["notes/new.txt".to_string()])
            .await
            .unwrap();
        assert!(!f.exists());

        let trash = list_trash(&runner, &repo.path).await.unwrap();
        assert_eq!(trash.len(), 1);
        let entry = &trash[0];
        assert_eq!(entry.original_path, "notes/new.txt");
        assert_eq!(entry.size_bytes, "hello trash\n".len() as u64);
        assert!(!entry.destination_exists);
        assert!(
            entry.created_at.contains('T'),
            "trash entries carry a dated timestamp: {}",
            entry.created_at
        );
        let expected_id = backup.r#ref.rsplit('/').next().unwrap();
        assert_eq!(entry.id, expected_id);

        restore_trash(&runner, &repo.path, &entry.id, &entry.original_path, false)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "hello trash\n");
        assert!(list_trash(&runner, &repo.path).await.unwrap().is_empty());
        assert!(
            list_backups(&runner, &repo.path).await.unwrap().is_empty(),
            "an untracked-only backup is retired once its trash is restored"
        );

        // Discard again, then leave a newer file at the same path: restoring
        // must refuse to overwrite it unless overwrite is requested.
        fs::write(&f, "second copy\n").unwrap();
        discard(&runner, &repo.path, &["notes/new.txt".to_string()])
            .await
            .unwrap();
        fs::write(&f, "newer local file\n").unwrap();
        let trash = list_trash(&runner, &repo.path).await.unwrap();
        assert!(trash[0].destination_exists);
        let err = restore_trash(
            &runner,
            &repo.path,
            &trash[0].id,
            &trash[0].original_path,
            false,
        )
        .await
        .unwrap_err();
        assert!(
            err.message.contains("already exists"),
            "message: {}",
            err.message
        );
        assert_eq!(fs::read_to_string(&f).unwrap(), "newer local file\n");

        restore_trash(
            &runner,
            &repo.path,
            &trash[0].id,
            &trash[0].original_path,
            true,
        )
        .await
        .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "second copy\n");

        // Delete removes the trashed copy and its now-empty backup record.
        fs::remove_file(&f).unwrap();
        fs::write(&f, "delete me\n").unwrap();
        discard(&runner, &repo.path, &["notes/new.txt".to_string()])
            .await
            .unwrap();
        let trash = list_trash(&runner, &repo.path).await.unwrap();
        delete_trash(&runner, &repo.path, &trash[0].id, &trash[0].original_path)
            .await
            .unwrap();
        assert!(!f.exists());
        assert!(list_trash(&runner, &repo.path).await.unwrap().is_empty());
        assert!(list_backups(&runner, &repo.path).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_restore_discard_backup_restores_mixed_tracked_and_untracked() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("tracked.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "tracked.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();
        fs::write(&f, "v2\n").unwrap();
        let untracked = repo.path.join("scratch.txt");
        fs::write(&untracked, "draft\n").unwrap();

        let backup = discard(
            &runner,
            &repo.path,
            &["tracked.txt".to_string(), "scratch.txt".to_string()],
        )
        .await
        .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "v1\n");
        assert!(!untracked.exists());

        restore_backup(&runner, &repo.path, &backup.r#ref)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "v2\n");
        assert_eq!(fs::read_to_string(&untracked).unwrap(), "draft\n");
    }

    #[tokio::test]
    async fn test_prune_removes_old_backup_records_and_trash() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let untracked = repo.path.join("old-notes.txt");
        fs::write(&untracked, "old draft\n").unwrap();
        let backup = discard(&runner, &repo.path, &["old-notes.txt".to_string()])
            .await
            .unwrap();
        let id = backup.r#ref.rsplit('/').next().unwrap().to_string();
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        let record_path = git_dir.join("vantage-backups").join(format!("{id}.json"));
        let content = fs::read_to_string(&record_path).unwrap();
        let mut record: BackupRecord = serde_json::from_str(&content).unwrap();
        record.created_at = (Utc::now() - chrono::Duration::days(40)).to_rfc3339();
        fs::write(&record_path, serde_json::to_string_pretty(&record).unwrap()).unwrap();

        let removed = prune_old_backups(&runner, &repo.path).await;
        assert_eq!(removed, 1);
        assert!(list_backups(&runner, &repo.path).await.unwrap().is_empty());
        assert!(!record_path.exists(), "prune removes the metadata record");
        assert!(
            !git_dir.join("vantage-trash").join(&id).exists(),
            "prune removes trash owned by the old backup"
        );
    }

    #[tokio::test]
    async fn test_backup_actions_refuse_non_backup_refs() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let f = repo.path.join("file.txt");
        fs::write(&f, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let err = delete_backup(&runner, &repo.path, "refs/heads/main")
            .await
            .unwrap_err();
        assert!(err.message.contains("Invalid backup"), "{}", err.message);
        let heads = runner
            .run_read(&repo.path, &["rev-parse", "--verify", "refs/heads/main"])
            .await
            .unwrap();
        assert!(
            heads.success(),
            "a branch ref must survive a rejected delete"
        );

        for bad in [
            "../escape",
            "refs/vantage/backup/../escape",
            "refs/vantage/backup/a/b",
            "refs/tags/v1",
        ] {
            assert!(delete_backup(&runner, &repo.path, bad).await.is_err());
            assert!(restore_backup(&runner, &repo.path, bad).await.is_err());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_trash_restore_rejects_traversal_and_symlinked_parents() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let base = repo.path.join("base.txt");
        fs::write(&base, "base\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "base.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "init"], 10)
            .await
            .unwrap();

        let outside =
            std::env::temp_dir().join(format!("vantage_outside_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(repo.path.join("linked")).unwrap();
        let f = repo.path.join("linked").join("escape.txt");
        fs::write(&f, "secret\n").unwrap();
        let backup = discard(&runner, &repo.path, &["linked/escape.txt".to_string()])
            .await
            .unwrap();
        let id = backup.r#ref.rsplit('/').next().unwrap().to_string();
        fs::remove_dir(repo.path.join("linked")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.path.join("linked")).unwrap();

        let err = restore_trash(&runner, &repo.path, &id, "linked/escape.txt", false)
            .await
            .unwrap_err();
        assert!(
            err.message.contains("symbolic link"),
            "message: {}",
            err.message
        );
        assert!(
            !outside.join("escape.txt").exists(),
            "restore must not write through a symlinked parent"
        );

        let err = restore_trash(&runner, &repo.path, &id, "../escape.txt", true)
            .await
            .unwrap_err();
        assert!(err.message.contains("Invalid file path"), "{}", err.message);

        let err = restore_trash(&runner, &repo.path, "../outside", "escape.txt", false)
            .await
            .unwrap_err();
        assert!(err.message.contains("Invalid trash"), "{}", err.message);
        let _ = fs::remove_dir_all(&outside);
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn test_failing_hook_reports_hook_error_and_no_verify_bypasses_once() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        write_hook(
            &repo.path,
            "pre-commit",
            "echo ran >> \"$PWD/hook-runs.txt\"\n\
             printf '\\033[31mblocked by pre-commit\\033[0m\\n' >&2\n\
             exit 1",
        );
        fs::write(repo.path.join("chosen.txt"), "public content\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "chosen.txt"], 10)
            .await
            .unwrap();

        let error = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "blocked commit",
            None,
            &[],
        )
        .await
        .expect_err("the failing hook must reject the commit");
        assert!(
            error.is_hook_failure(),
            "expected HookFailed, got {}: {}",
            error.code,
            error.message
        );
        let output = error.output().unwrap_or_default();
        assert!(output.contains("blocked by pre-commit"), "output: {output}");
        assert!(
            !output.contains('\u{1b}'),
            "hook output must be stripped of ANSI escapes: {output:?}"
        );
        assert_eq!(
            fs::read_to_string(repo.path.join("hook-runs.txt"))
                .unwrap()
                .lines()
                .count(),
            1
        );

        // Explicit bypass: succeeds and does not run pre-commit again.
        let summary = commit_with_options(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "blocked commit",
            None,
            &[],
            None,
            true,
        )
        .await
        .expect("--no-verify must commit despite the failing hook");
        assert_eq!(summary.subject, "blocked commit");
        assert_eq!(
            fs::read_to_string(repo.path.join("hook-runs.txt"))
                .unwrap()
                .lines()
                .count(),
            1,
            "the bypassed hook must not have run a second time"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_amend_failing_hook_reports_hook_error_and_supports_bypass() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let file = repo.path.join("file.txt");
        fs::write(&file, "v1\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "file.txt"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["commit", "-m", "initial"], 10)
            .await
            .unwrap();
        let before = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();

        write_hook(
            &repo.path,
            "commit-msg",
            "echo 'rejected by commit-msg' >&2\nexit 1",
        );
        let error =
            amend_commit_with_options(&runner, &repo.path, &[], "new subject", None, None, false)
                .await
                .expect_err("the failing commit-msg hook must reject the amend");
        assert!(error.is_hook_failure(), "code: {}", error.code);
        assert!(error
            .output()
            .unwrap_or_default()
            .contains("rejected by commit-msg"));
        let after_failure = runner
            .run_read(&repo.path, &["rev-parse", "HEAD"])
            .await
            .unwrap()
            .stdout_string()
            .trim()
            .to_string();
        assert_eq!(before, after_failure, "a rejected amend must not move HEAD");

        let amended =
            amend_commit_with_options(&runner, &repo.path, &[], "new subject", None, None, true)
                .await
                .expect("--no-verify must allow the amend");
        assert_eq!(amended.subject, "new subject");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_login_shell_env_overlay_reaches_pre_commit_hook() {
        let runner = GitRunner::new();
        runner.set_hook_env(vec![(
            "VANTAGE_HOOK_GREETING".to_string(),
            "hello-from-shell".to_string(),
        )]);
        let repo = TempTestRepo::new(&runner).await;
        write_hook(
            &repo.path,
            "pre-commit",
            "printf '%s' \"$VANTAGE_HOOK_GREETING\" > \"$PWD/hook-env.txt\"",
        );
        fs::write(repo.path.join("chosen.txt"), "content\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "chosen.txt"], 10)
            .await
            .unwrap();

        commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "commit sees overlay",
            None,
            &[],
        )
        .await
        .expect("commit should succeed");
        assert_eq!(
            fs::read_to_string(repo.path.join("hook-env.txt")).unwrap(),
            "hello-from-shell"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_custom_relative_hooks_path_is_recognised_and_non_hook_failures_stay_other() {
        use std::os::unix::fs::PermissionsExt;

        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let hooks = repo.path.join(".githooks");
        fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        fs::write(&hook, "#!/bin/sh\necho custom-hook-blocked >&2\nexit 1\n").unwrap();
        let mut perms = fs::metadata(&hook).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&hook, perms).unwrap();
        runner
            .run_write(&repo.path, &["config", "core.hooksPath", ".githooks"], 10)
            .await
            .unwrap();

        fs::write(repo.path.join("chosen.txt"), "one\n").unwrap();
        runner
            .run_write(&repo.path, &["add", "chosen.txt"], 10)
            .await
            .unwrap();
        let error = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "blocked by custom hook",
            None,
            &[],
        )
        .await
        .expect_err("the custom-path hook must reject the commit");
        assert!(
            error.is_hook_failure(),
            "code: {} message: {}",
            error.code,
            error.message
        );
        assert!(error
            .output()
            .unwrap_or_default()
            .contains("custom-hook-blocked"));

        // Same hook, but git fails for a non-hook reason (exit 128 from
        // signing): it must not be offered as a hook failure.
        let pass_hook = hooks.join("pre-commit");
        fs::write(&pass_hook, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms = fs::metadata(&pass_hook).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&pass_hook, perms).unwrap();
        runner
            .run_write(&repo.path, &["config", "commit.gpgsign", "true"], 10)
            .await
            .unwrap();
        runner
            .run_write(&repo.path, &["config", "gpg.program", "/usr/bin/false"], 10)
            .await
            .unwrap();
        let error = commit(
            &runner,
            &repo.path,
            &["chosen.txt".to_string()],
            "signing fails",
            None,
            &[],
        )
        .await
        .expect_err("signing failure must still fail the commit");
        assert!(!error.is_hook_failure(), "code: {}", error.code);
        assert_eq!(error.code, "Other");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_non_executable_hook_file_is_not_treated_as_installed() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        fs::write(
            repo.path.join(".git/hooks/pre-commit"),
            "#!/bin/sh\nexit 1\n",
        )
        .unwrap();
        assert!(
            !has_commit_hooks(&runner, &repo.path).await,
            "a non-executable hook file is not a hook Git will run"
        );
        let mut perms = fs::metadata(repo.path.join(".git/hooks/pre-commit"))
            .unwrap()
            .permissions();
        use std::os::unix::fs::PermissionsExt;
        perms.set_mode(0o755);
        fs::set_permissions(repo.path.join(".git/hooks/pre-commit"), perms).unwrap();
        assert!(has_commit_hooks(&runner, &repo.path).await);
    }
    async fn git_ok(runner: &GitRunner, repo_path: &Path, args: &[&str]) -> String {
        let out = runner.run_write(repo_path, args, 30).await.unwrap();
        assert!(out.success(), "git {args:?} failed: {}", out.stderr);
        out.stdout_string()
    }

    async fn seed_cherry_pick_repo(
        runner: &GitRunner,
        repo: &TempTestRepo,
    ) -> (String, String, String) {
        fs::write(repo.path.join("base.txt"), "base\n").unwrap();
        git_ok(runner, &repo.path, &["add", "base.txt"]).await;
        git_ok(runner, &repo.path, &["commit", "-m", "base"]).await;

        git_ok(runner, &repo.path, &["checkout", "-b", "topic"]).await;
        fs::write(repo.path.join("one.txt"), "one\n").unwrap();
        git_ok(runner, &repo.path, &["add", "one.txt"]).await;
        git_ok(runner, &repo.path, &["commit", "-m", "c1"]).await;
        let c1 = git_ok(runner, &repo.path, &["rev-parse", "HEAD"])
            .await
            .trim()
            .to_string();
        fs::write(repo.path.join("two.txt"), "two\n").unwrap();
        git_ok(runner, &repo.path, &["add", "two.txt"]).await;
        git_ok(runner, &repo.path, &["commit", "-m", "c2"]).await;
        let c2 = git_ok(runner, &repo.path, &["rev-parse", "HEAD"])
            .await
            .trim()
            .to_string();
        git_ok(runner, &repo.path, &["checkout", "main"]).await;
        let base = git_ok(runner, &repo.path, &["rev-parse", "HEAD"])
            .await
            .trim()
            .to_string();
        (base, c1, c2)
    }

    #[tokio::test]
    async fn test_cherry_pick_single_range_and_targets() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let (base, c1, c2) = seed_cherry_pick_repo(&runner, &repo).await;

        // Single commit onto the current branch.
        let outcome = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&c2),
            CherryPickTarget::Current,
        )
        .await
        .expect("single cherry-pick should succeed");
        assert_eq!(outcome.branch, "main");
        assert_eq!(outcome.total, 1);
        assert!(!outcome.conflicted);
        assert!(repo.path.join("two.txt").exists());
        assert!(!repo.path.join("one.txt").exists());
        let subject = git_ok(&runner, &repo.path, &["log", "-1", "--format=%s"]).await;
        assert_eq!(subject.trim(), "c2");

        // A range is applied oldest first, so the newest selected commit is on top.
        git_ok(&runner, &repo.path, &["reset", "--hard", &base]).await;
        let outcome = cherry_pick(
            &runner,
            &repo.path,
            &[c1.clone(), c2.clone()],
            CherryPickTarget::Current,
        )
        .await
        .expect("range cherry-pick should succeed");
        assert_eq!(outcome.total, 2);
        let log = git_ok(&runner, &repo.path, &["log", "-2", "--format=%s"]).await;
        assert_eq!(log.lines().collect::<Vec<_>>(), vec!["c2", "c1"]);
        assert!(repo.path.join("one.txt").exists());
        assert!(repo.path.join("two.txt").exists());

        // Cherry-pick onto another existing branch (checking it out first).
        git_ok(&runner, &repo.path, &["checkout", "-b", "target", &base]).await;
        git_ok(&runner, &repo.path, &["checkout", "main"]).await;
        let outcome = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&c1),
            CherryPickTarget::Branch("target".to_string()),
        )
        .await
        .expect("cherry-pick onto another branch should succeed");
        assert_eq!(outcome.branch, "target");
        let head = git_ok(&runner, &repo.path, &["rev-parse", "--abbrev-ref", "HEAD"]).await;
        assert_eq!(head.trim(), "target");
        assert!(repo.path.join("one.txt").exists());

        // Creating a new branch from the cherry-pick.
        let outcome = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&c2),
            CherryPickTarget::NewBranch("picked".to_string()),
        )
        .await
        .expect("cherry-pick into a new branch should succeed");
        assert_eq!(outcome.branch, "picked");
        let head = git_ok(&runner, &repo.path, &["rev-parse", "--abbrev-ref", "HEAD"]).await;
        assert_eq!(head.trim(), "picked");
        let subject = git_ok(&runner, &repo.path, &["log", "-1", "--format=%s"]).await;
        assert_eq!(subject.trim(), "c2");
    }

    #[tokio::test]
    async fn test_cherry_pick_guards_dirty_operation_and_detached() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;
        let (_base, c1, _c2) = seed_cherry_pick_repo(&runner, &repo).await;

        // Dirty working tree (including untracked files) is refused.
        fs::write(repo.path.join("dirty.txt"), "dirty\n").unwrap();
        let err = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&c1),
            CherryPickTarget::Current,
        )
        .await
        .expect_err("dirty tree must be refused");
        assert_eq!(err.code, "Dirty");
        fs::remove_file(repo.path.join("dirty.txt")).unwrap();

        // Another operation in progress is refused.
        fs::write(repo.path.join(".git/MERGE_HEAD"), "deadbeef\n").unwrap();
        let err = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&c1),
            CherryPickTarget::Current,
        )
        .await
        .expect_err("in-progress merge must be refused");
        assert_eq!(err.code, "Conflict");
        fs::remove_file(repo.path.join(".git/MERGE_HEAD")).unwrap();

        // Detached HEAD is refused.
        git_ok(&runner, &repo.path, &["checkout", "--detach", "HEAD"]).await;
        let err = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&c1),
            CherryPickTarget::Current,
        )
        .await
        .expect_err("detached HEAD must be refused");
        assert!(err.message.contains("detached"), "message: {}", err.message);

        // No commits selected is refused before touching git.
        git_ok(&runner, &repo.path, &["checkout", "main"]).await;
        let err = cherry_pick(&runner, &repo.path, &[], CherryPickTarget::Current)
            .await
            .expect_err("empty selection must be refused");
        assert!(err.message.contains("at least one commit"));
    }

    #[tokio::test]
    async fn test_cherry_pick_conflict_pauses_for_continue_and_abort() {
        let runner = GitRunner::new();
        let repo = TempTestRepo::new(&runner).await;

        let f = repo.path.join("f.txt");
        fs::write(&f, "base\n").unwrap();
        git_ok(&runner, &repo.path, &["add", "f.txt"]).await;
        git_ok(&runner, &repo.path, &["commit", "-m", "base"]).await;

        git_ok(&runner, &repo.path, &["checkout", "-b", "topic"]).await;
        fs::write(&f, "topic\n").unwrap();
        git_ok(&runner, &repo.path, &["commit", "-am", "topic change"]).await;
        let topic = git_ok(&runner, &repo.path, &["rev-parse", "HEAD"])
            .await
            .trim()
            .to_string();

        git_ok(&runner, &repo.path, &["checkout", "main"]).await;
        fs::write(&f, "main\n").unwrap();
        git_ok(&runner, &repo.path, &["commit", "-am", "main change"]).await;

        // A conflicting pick stops, leaves CHERRY_PICK_HEAD and does not abort.
        let outcome = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&topic),
            CherryPickTarget::Current,
        )
        .await
        .expect("a conflict is a normal paused outcome");
        assert!(outcome.conflicted);
        let git_dir = get_real_git_dir(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), Some(OperationKind::CherryPick));
        assert_eq!(
            unmerged_paths(&runner, &repo.path).await.unwrap(),
            vec!["f.txt".to_string()]
        );

        // Continuing while unresolved reports the conflict, not a silent success.
        let err = continue_operation(&runner, &repo.path).await.unwrap_err();
        assert_eq!(err.code, "Conflict");
        assert!(err.message.contains("f.txt"), "message: {}", err.message);

        // Abort restores the target branch.
        abort_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), None);
        assert_eq!(fs::read_to_string(&f).unwrap(), "main\n");

        // Try again, resolve, and continue to completion.
        let outcome = cherry_pick(
            &runner,
            &repo.path,
            std::slice::from_ref(&topic),
            CherryPickTarget::Current,
        )
        .await
        .unwrap();
        assert!(outcome.conflicted);
        fs::write(&f, "resolved\n").unwrap();
        git_ok(&runner, &repo.path, &["add", "f.txt"]).await;
        continue_operation(&runner, &repo.path).await.unwrap();
        assert_eq!(detect_operation(&git_dir), None);
        let subject = git_ok(&runner, &repo.path, &["log", "-1", "--format=%s"]).await;
        assert_eq!(subject.trim(), "topic change");
        assert_eq!(fs::read_to_string(&f).unwrap(), "resolved\n");
    }
}
