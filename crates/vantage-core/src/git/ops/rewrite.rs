//! History rewrites: squashing a range of recent local commits and moving a
//! commit one place up or down in the current branch's linear history.
//!
//! Every rewrite takes the repository lock, refuses a dirty tree or an
//! in-progress git operation, refuses merge commits and commits that are
//! already on a remote branch, and writes a `refs/vantage/backup/*` ref before
//! moving HEAD. Recovery can restore that ref like any other rewrite backup.

use std::fs;
use std::path::Path;

use chrono::Utc;

use super::{
    check_pushed, ensure_no_operation_in_progress, get_real_git_dir, read_commit_summary,
    save_backup_record, BackupRecord,
};
use crate::error::AppError;
use crate::git::identity::ensure_commit_identity;
use crate::git::runner::GitRunner;
use crate::state::CommitSummary;

/// Which way a commit moves in the newest-first Commits list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveDirection {
    /// One place newer (toward HEAD).
    Up,
    /// One place older (toward the root).
    Down,
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// Rewrites require a clean working tree so a hard rollback after a failed
/// step can never touch the user's edits.
async fn require_clean_tree(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let status_out = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;
    if !status_out.stdout.is_empty() {
        return Err(AppError::dirty(
            "Working tree has uncommitted changes. Commit or discard them first before rewriting history.",
        ));
    }
    Ok(())
}

async fn head_sha(runner: &GitRunner, repo_path: &Path) -> Result<String, AppError> {
    let out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "HEAD"])
        .await?;
    if !out.success() {
        return Err(AppError::other("There are no commits to rewrite yet."));
    }
    Ok(out.stdout_string().trim().to_string())
}

/// Resolve `rev` to a full commit SHA, rejecting unknown revisions with a
/// message that names what the caller passed.
async fn resolve_commit(
    runner: &GitRunner,
    repo_path: &Path,
    rev: &str,
) -> Result<String, AppError> {
    let spec = format!("{rev}^{{commit}}");
    let out = runner
        .run_read(repo_path, &["rev-parse", "--verify", "--quiet", &spec])
        .await?;
    if !out.success() {
        return Err(AppError::other(format!("Commit '{rev}' was not found.")));
    }
    Ok(out.stdout_string().trim().to_string())
}

/// Parent SHAs of one commit, in order. Empty for a root commit.
async fn commit_parents(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
) -> Result<Vec<String>, AppError> {
    let out = runner
        .run_read(repo_path, &["rev-list", "--parents", "-n", "1", sha])
        .await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()));
    }
    let line = out.stdout_string();
    let mut parts = line.split_whitespace();
    let _self_sha = parts.next();
    Ok(parts.map(str::to_string).collect())
}

/// Refuse commits already reachable from a remote-tracking branch.
async fn require_not_pushed(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
    verb: &str,
) -> Result<(), AppError> {
    if check_pushed(runner, repo_path, sha).await? {
        return Err(AppError::other(format!(
            "Commit {} is already on the remote. {verb} published history is not allowed; revert it instead.",
            short_sha(sha)
        )));
    }
    Ok(())
}

/// Squash every commit from HEAD back through `oldest_sha` (inclusive) into a
/// single new commit with the given summary/body.
///
/// Requires at least two commits in the range. The range must be linear: merge
/// commits and the initial commit are refused. The range must consist of local
/// commits only. HEAD moves to the squashed commit on success; any failure
/// restores the original HEAD and working tree.
pub async fn squash_commits(
    runner: &GitRunner,
    repo_path: &Path,
    oldest_sha: &str,
    summary: &str,
    body: Option<&str>,
) -> Result<CommitSummary, AppError> {
    let summary = summary.trim();
    if summary.is_empty() {
        return Err(AppError::other("Commit summary cannot be empty"));
    }

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_operation_in_progress(runner, repo_path).await?;
    require_clean_tree(runner, repo_path).await?;
    ensure_commit_identity(runner, repo_path).await?;

    let old_head = head_sha(runner, repo_path).await?;
    let oldest = resolve_commit(runner, repo_path, oldest_sha).await?;
    if oldest == old_head {
        return Err(AppError::other(
            "Select at least one commit newer than the oldest commit in the range to squash.",
        ));
    }

    let ancestor = runner
        .run_read(
            repo_path,
            &["merge-base", "--is-ancestor", &oldest, &old_head],
        )
        .await?;
    if !ancestor.success() {
        return Err(AppError::other(
            "The selected commits are not a continuous range on the current branch.",
        ));
    }

    // Newest-first range excluding `oldest`, then prepend `oldest` so the list
    // is oldest-first and complete.
    let range = format!("{oldest}..{old_head}");
    let list_out = runner
        .run_read(repo_path, &["rev-list", "--reverse", &range])
        .await?;
    if !list_out.success() {
        return Err(AppError::other(list_out.stderr.trim().to_string()));
    }
    let mut range_shas: Vec<String> = list_out
        .stdout_string()
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|sha| !sha.is_empty())
        .collect();
    range_shas.insert(0, oldest.clone());
    let count = range_shas.len();
    if count < 2 {
        return Err(AppError::other(
            "At least two commits are needed to squash.",
        ));
    }

    let oldest_parents = commit_parents(runner, repo_path, &oldest).await?;
    if oldest_parents.is_empty() {
        return Err(AppError::other(
            "The range includes the initial commit; squashing it is not supported.",
        ));
    }
    if oldest_parents.len() > 1 {
        return Err(AppError::other(format!(
            "Cannot squash a range that includes merge commit {}.",
            short_sha(&oldest)
        )));
    }

    let merges = runner
        .run_read(repo_path, &["rev-list", "--min-parents=2", &range])
        .await?;
    if !merges.success() {
        return Err(AppError::other(merges.stderr.trim().to_string()));
    }
    if let Some(merge_sha) = merges
        .stdout_string()
        .lines()
        .find(|l| !l.trim().is_empty())
    {
        return Err(AppError::other(format!(
            "Cannot squash a range that includes merge commit {}.",
            short_sha(merge_sha.trim())
        )));
    }

    for sha in &range_shas {
        require_not_pushed(runner, repo_path, sha, "Squashing").await?;
    }

    // Backup the pre-squash tip before moving anything.
    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}-squash", backup_id);
    let update_res = runner
        .run_write(repo_path, &["update-ref", &backup_ref, &old_head], 20)
        .await?;
    if !update_res.success() {
        return Err(AppError::other(
            "Failed to create backup ref before squashing",
        ));
    }

    let base = &oldest_parents[0];
    let reset_out = runner
        .run_write(repo_path, &["reset", "--soft", base], 30)
        .await?;
    if !reset_out.success() {
        let _ = runner
            .run_write(repo_path, &["update-ref", "-d", &backup_ref], 10)
            .await;
        return Err(AppError::other(reset_out.stderr.trim().to_string()));
    }

    let body = body.map(str::trim).filter(|text| !text.is_empty());
    let mut commit_args = vec!["commit", "-m", summary];
    if let Some(body) = body {
        commit_args.push("-m");
        commit_args.push(body);
    }
    let committed = runner.run_write(repo_path, &commit_args, 60).await;
    match committed {
        Ok(out) if out.success() => {}
        Ok(out) => {
            let _ = runner
                .run_write(repo_path, &["reset", "--hard", &old_head], 30)
                .await;
            let _ = runner
                .run_write(repo_path, &["update-ref", "-d", &backup_ref], 10)
                .await;
            return Err(AppError::other(out.stderr.trim().to_string()));
        }
        Err(error) => {
            let _ = runner
                .run_write(repo_path, &["reset", "--hard", &old_head], 30)
                .await;
            let _ = runner
                .run_write(repo_path, &["update-ref", "-d", &backup_ref], 10)
                .await;
            return Err(error);
        }
    }

    let record = BackupRecord {
        id: format!("{}-squash", backup_id),
        kind: "squash".to_string(),
        head_sha: Some(old_head.clone()),
        stash_sha: None,
        paths: Vec::new(),
        untracked_dir: None,
        created_at: Utc::now().to_rfc3339(),
        description: format!("Squashed {count} commits (was {})", short_sha(&old_head)),
    };
    save_backup_record(runner, repo_path, &record).await?;

    read_commit_summary(runner, repo_path, "HEAD").await
}

/// Quote a path for a POSIX shell command line, so the sequence editor keeps
/// working when the repository lives under a path containing spaces.
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The `GIT_SEQUENCE_EDITOR` script for a reorder.
///
/// It swaps the two todo lines whose abbreviated SHA starts with the first
/// seven characters of `VANTAGE_SWAP_A` / `VANTAGE_SWAP_B`, leaving every other
/// line (picks, comments, execs) in place. A missing line aborts the editor so
/// git never replays a partial plan.
const REORDER_SEQUENCE_EDITOR: &str = r##"#!/bin/sh
set -eu
todo="$1"
awk -v a="$VANTAGE_SWAP_A" -v b="$VANTAGE_SWAP_B" '
  function match_sha(line, sha) {
    split(line, f)
    if (f[1] == "" || substr(f[1], 1, 1) == "#") return 0
    return f[2] != "" && index(f[2], substr(sha, 1, 7)) == 1
  }
  {
    lines[NR] = $0
    if (match_sha($0, a)) na = NR
    if (match_sha($0, b)) nb = NR
  }
  END {
    if (na == 0 || nb == 0) exit 42
    for (i = 1; i <= NR; i++) {
      if (i == na) print lines[nb]
      else if (i == nb) print lines[na]
      else print lines[i]
    }
  }
' "$todo" > "$todo.vantage-tmp"
mv "$todo.vantage-tmp" "$todo"
"##;

/// Put the repository back on its original history after a failed rebase.
async fn restore_after_failed_rebase(runner: &GitRunner, repo_path: &Path, old_head: &str) {
    let _ = runner
        .run_write(repo_path, &["rebase", "--abort"], 30)
        .await;
    if let Ok(head) = head_sha(runner, repo_path).await {
        if head != old_head {
            let _ = runner
                .run_write(repo_path, &["reset", "--hard", old_head], 30)
                .await;
        }
    }
}

/// Move one commit one place up (newer) or down (older) in the current
/// branch's linear history by swapping it with its adjacent commit.
///
/// Only commits on the current branch's first-parent chain, and only when
/// neither commit is a merge, are supported. Both commits must be local. The
/// swap runs through a non-interactive `git rebase -i` sequence editor; a
/// conflict aborts the rebase and restores the original history.
pub async fn move_commit(
    runner: &GitRunner,
    repo_path: &Path,
    sha: &str,
    direction: MoveDirection,
) -> Result<CommitSummary, AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    ensure_no_operation_in_progress(runner, repo_path).await?;
    require_clean_tree(runner, repo_path).await?;
    ensure_commit_identity(runner, repo_path).await?;

    let old_head = head_sha(runner, repo_path).await?;
    let commit = resolve_commit(runner, repo_path, sha).await?;

    // First-parent history, newest first. The position in this list is the
    // position in the Commits tab.
    let chain_out = runner
        .run_read(repo_path, &["rev-list", "--first-parent", &old_head])
        .await?;
    if !chain_out.success() {
        return Err(AppError::other(chain_out.stderr.trim().to_string()));
    }
    let chain: Vec<String> = chain_out
        .stdout_string()
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    let Some(index) = chain.iter().position(|item| item == &commit) else {
        return Err(AppError::other(
            "Only commits on the current branch's first-parent history can be reordered.",
        ));
    };

    let parents = commit_parents(runner, repo_path, &commit).await?;
    if parents.len() > 1 {
        return Err(AppError::other(format!(
            "Cannot reorder merge commit {}.",
            short_sha(&commit)
        )));
    }

    // `older` and `newer` are the adjacent pair that swap; `base` is the
    // parent of `older`, i.e. where the interactive rebase starts.
    let (older, newer, base) = match direction {
        MoveDirection::Up => {
            if index == 0 {
                return Err(AppError::other(
                    "The newest commit is already at the top and cannot move up.",
                ));
            }
            if parents.is_empty() {
                return Err(AppError::other("The initial commit cannot be moved up."));
            }
            let child = chain[index - 1].clone();
            let child_parents = commit_parents(runner, repo_path, &child).await?;
            if child_parents.len() != 1 {
                return Err(AppError::other(format!(
                    "Cannot move a commit across merge commit {}.",
                    short_sha(&child)
                )));
            }
            (commit.clone(), child, parents[0].clone())
        }
        MoveDirection::Down => {
            if parents.is_empty() {
                return Err(AppError::other("The initial commit cannot be moved down."));
            }
            if index + 1 >= chain.len() {
                return Err(AppError::other("The oldest commit cannot move down."));
            }
            let parent = chain[index + 1].clone();
            let parent_parents = commit_parents(runner, repo_path, &parent).await?;
            if parent_parents.is_empty() {
                return Err(AppError::other(
                    "A commit cannot be moved below the initial commit.",
                ));
            }
            if parent_parents.len() != 1 {
                return Err(AppError::other(format!(
                    "Cannot move a commit across merge commit {}.",
                    short_sha(&parent)
                )));
            }
            (parent, commit.clone(), parent_parents[0].clone())
        }
    };

    require_not_pushed(runner, repo_path, &older, "Reordering").await?;
    require_not_pushed(runner, repo_path, &newer, "Reordering").await?;

    // The interactive rebase replays every commit from `base` to HEAD, not
    // just the swapped pair. Default rebase flattens merge commits in that
    // range, so refuse any merge above the pair instead of dropping it.
    let range = format!("{base}..{old_head}");
    let merges = runner
        .run_read(repo_path, &["rev-list", "--min-parents=2", &range])
        .await?;
    if !merges.success() {
        return Err(AppError::other(merges.stderr.trim().to_string()));
    }
    if let Some(merge_sha) = merges
        .stdout_string()
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
    {
        return Err(AppError::other(format!(
            "Cannot reorder commits while merge commit {} is in the rewritten history.",
            short_sha(merge_sha)
        )));
    }

    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let script_path = git_dir.join(format!(
        "vantage-reorder-{}.sh",
        uuid::Uuid::new_v4().simple()
    ));
    fs::write(&script_path, REORDER_SEQUENCE_EDITOR)?;

    let backup_id = format!(
        "{}_{}",
        Utc::now().timestamp_millis(),
        uuid::Uuid::new_v4().simple()
    );
    let backup_ref = format!("refs/vantage/backup/{}-reorder", backup_id);
    let update_res = runner
        .run_write(repo_path, &["update-ref", &backup_ref, &old_head], 20)
        .await?;
    if !update_res.success() {
        let _ = fs::remove_file(&script_path);
        return Err(AppError::other(
            "Failed to create backup ref before reordering",
        ));
    }

    let sequence_editor = format!("sh {}", shell_quote(&script_path.to_string_lossy()));
    let envs = [
        ("GIT_SEQUENCE_EDITOR", sequence_editor.as_str()),
        ("GIT_EDITOR", "true"),
        ("VANTAGE_SWAP_A", older.as_str()),
        ("VANTAGE_SWAP_B", newer.as_str()),
    ];
    let rebase = runner
        .run_env(
            Some(repo_path),
            &[
                "-c",
                "rebase.autoSquash=false",
                "-c",
                "rebase.updateRefs=false",
                "rebase",
                "-i",
                &base,
            ],
            120,
            true,
            &envs,
        )
        .await;
    let _ = fs::remove_file(&script_path);

    match rebase {
        Ok(out) if out.success() => {}
        Ok(out) => {
            restore_after_failed_rebase(runner, repo_path, &old_head).await;
            let _ = runner
                .run_write(repo_path, &["update-ref", "-d", &backup_ref], 10)
                .await;
            let stderr = out.stderr.trim().to_string();
            if stderr.contains("CONFLICT") || stderr.contains("could not apply") {
                return Err(AppError::conflict(format!(
                    "Moving {} would conflict with its neighboring commit; the original history was restored.",
                    short_sha(&commit)
                )));
            }
            return Err(AppError::other(format!(
                "Could not reorder commits: {stderr}"
            )));
        }
        Err(error) => {
            restore_after_failed_rebase(runner, repo_path, &old_head).await;
            let _ = runner
                .run_write(repo_path, &["update-ref", "-d", &backup_ref], 10)
                .await;
            return Err(error);
        }
    }

    let verb = match direction {
        MoveDirection::Up => "Moved commit up",
        MoveDirection::Down => "Moved commit down",
    };
    let record = BackupRecord {
        id: format!("{}-reorder", backup_id),
        kind: "reorder".to_string(),
        head_sha: Some(old_head),
        stash_sha: None,
        paths: Vec::new(),
        untracked_dir: None,
        created_at: Utc::now().to_rfc3339(),
        description: format!("{verb}: {}", short_sha(&commit)),
    };
    save_backup_record(runner, repo_path, &record).await?;

    read_commit_summary(runner, repo_path, "HEAD").await
}
