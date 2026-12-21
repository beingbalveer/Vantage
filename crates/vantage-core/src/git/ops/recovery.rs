//! Backup and trash listing, restore, delete and pruning.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use super::{get_real_git_dir, load_backup_record, validate_relative_path, BackupRecord};
use crate::error::AppError;
use crate::git::runner::GitRunner;
use crate::state::{BackupInfo, TrashEntry};

const TRASH_DIRS: [&str; 2] = ["vantage-trash", "relay-trash"];
const BACKUP_DIRS: [&str; 2] = ["vantage-backups", "relay-backups"];
const BACKUP_REF_PREFIXES: [&str; 2] = ["refs/vantage/backup/", "refs/relay/backup/"];

fn valid_backup_id(id: &str) -> bool {
    !id.is_empty()
        && !id.contains(['/', '\\', '\0'])
        && id != "."
        && id != ".."
        && Path::new(id).components().count() == 1
}

fn backup_id_from_ref(backup_ref: &str) -> Option<&str> {
    BACKUP_REF_PREFIXES
        .iter()
        .find_map(|prefix| backup_ref.strip_prefix(prefix))
        .filter(|id| valid_backup_id(id))
}

fn validate_backup_ref(backup_ref: &str) -> Result<(), AppError> {
    if backup_id_from_ref(backup_ref).is_none() {
        return Err(AppError::other("Invalid backup reference"));
    }
    Ok(())
}

/// Resolve `relative` under `root`, rejecting absolute paths, parent traversal,
/// and any existing symlink or non-folder ancestor inside the root. The final
/// component itself may be a symlink: callers remove or move that link rather
/// than following it.
fn safe_path_under(root: &Path, relative: &str) -> Result<PathBuf, AppError> {
    validate_relative_path(relative)?;
    let rel = Path::new(relative);
    let mut current = root.to_path_buf();
    if let Some(parent) = rel.parent() {
        for component in parent.components() {
            let std::path::Component::Normal(part) = component else {
                continue;
            };
            current.push(part);
            match fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(AppError::other(format!(
                        "Cannot restore '{relative}': a parent folder is a symbolic link."
                    )));
                }
                Ok(meta) if !meta.is_dir() => {
                    return Err(AppError::other(format!(
                        "Cannot restore '{relative}': a parent path is not a folder."
                    )));
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    Ok(root.join(rel))
}

pub async fn list_backups(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Vec<BackupInfo>, AppError> {
    let out = runner
        .run_read(
            repo_path,
            &[
                "for-each-ref",
                "--format=%(refname)\x1f%(creatordate:iso-strict)",
                "refs/vantage/backup",
                "refs/relay/backup",
            ],
        )
        .await?;

    let mut backups = Vec::new();
    for line in out.stdout_string().lines() {
        let parts: Vec<&str> = line.split('\x1f').collect();
        if parts.len() >= 2 {
            let r_ref = parts[0].trim().to_string();
            let created_at = parts[1].trim().to_string();

            // A reset backup's dirty state lives on an auxiliary `-dirty` ref;
            // the parent record already restores it, so listing it separately
            // would offer a duplicate backup.
            if r_ref.ends_with("-dirty") {
                continue;
            }

            // Try to read metadata if available
            if let Some(record) = load_backup_record(runner, repo_path, &r_ref).await {
                backups.push(BackupInfo {
                    r#ref: r_ref,
                    created_at: record.created_at,
                    kind: record.kind,
                    description: record.description,
                });
            } else {
                let kind = if r_ref.contains("reset") {
                    "reset"
                } else if r_ref.contains("discard") {
                    "discard"
                } else if r_ref.contains("amend") {
                    "amend"
                } else if r_ref.contains("undo") {
                    "undo"
                } else if r_ref.contains("squash") {
                    "squash"
                } else if r_ref.contains("reorder") {
                    "reorder"
                } else {
                    "backup"
                };

                backups.push(BackupInfo {
                    r#ref: r_ref,
                    created_at,
                    kind: kind.to_string(),
                    description: format!("Backup: {}", kind),
                });
            }
        }
    }

    // Also include any untracked-only discard backups that may only exist as records
    if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
        for dir_name in &BACKUP_DIRS {
            let backups_dir = git_dir.join(dir_name);
            if let Ok(entries) = fs::read_dir(backups_dir) {
                for entry in entries.flatten() {
                    if let Ok(content) = fs::read_to_string(entry.path()) {
                        if let Ok(record) = serde_json::from_str::<BackupRecord>(&content) {
                            let expected_ref = format!("refs/vantage/backup/{}", record.id);
                            let legacy_ref = format!("refs/relay/backup/{}", record.id);
                            if !backups
                                .iter()
                                .any(|b| b.r#ref == expected_ref || b.r#ref == legacy_ref)
                            {
                                backups.push(BackupInfo {
                                    r#ref: expected_ref,
                                    created_at: record.created_at,
                                    kind: record.kind,
                                    description: record.description,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    backups.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(backups)
}

fn trash_dir_for(git_dir: &Path, id: &str) -> Option<PathBuf> {
    for dir_name in TRASH_DIRS {
        let dir = git_dir.join(dir_name).join(id);
        if fs::symlink_metadata(&dir)
            .map(|meta| meta.is_dir())
            .unwrap_or(false)
        {
            return Some(dir);
        }
    }
    None
}

fn valid_trash_id(id: &str) -> bool {
    valid_backup_id(id)
}

fn read_manifest(trash_dir: &Path) -> Vec<String> {
    fs::read_to_string(trash_dir.join("manifest.json"))
        .ok()
        .and_then(|content| serde_json::from_str::<Vec<String>>(&content).ok())
        .unwrap_or_default()
}

fn write_manifest(trash_dir: &Path, paths: &[String]) -> Result<(), AppError> {
    if paths.is_empty() {
        let _ = fs::remove_file(trash_dir.join("manifest.json"));
    } else {
        let json = serde_json::to_string_pretty(paths)?;
        fs::write(trash_dir.join("manifest.json"), json).map_err(AppError::io)?;
    }
    Ok(())
}

fn trash_timestamp(id: &str) -> Option<DateTime<Utc>> {
    let ts = id.split('_').next()?.parse::<i64>().ok()?;
    let millis = if ts > 1_000_000_000_000 {
        ts
    } else {
        ts.saturating_mul(1000)
    };
    DateTime::from_timestamp_millis(millis)
}

async fn cleanup_untracked_only_record(runner: &GitRunner, repo_path: &Path, trash_id: &str) {
    let Some(record) = load_backup_record(runner, repo_path, trash_id).await else {
        return;
    };
    if record.untracked_dir.as_deref() != Some(trash_id) || record.stash_sha.is_some() {
        return;
    }
    for prefix in BACKUP_REF_PREFIXES {
        let backup_ref = format!("{prefix}{}", record.id);
        let _ = runner
            .run_write(repo_path, &["update-ref", "-d", &backup_ref], 10)
            .await;
    }
    if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
        for dir in BACKUP_DIRS {
            let _ = fs::remove_file(git_dir.join(dir).join(format!("{}.json", record.id)));
        }
    }
}

fn remove_trash_entry_file(trash_dir: &Path, path: &str) -> Result<(), AppError> {
    let src = safe_path_under(&trash_dir.join("files"), path)?;
    let meta = fs::symlink_metadata(&src)
        .map_err(|_| AppError::other(format!("'{path}' is no longer in the trash folder.")))?;
    if meta.is_dir() {
        return Err(AppError::other(format!(
            "Cannot delete '{path}': it is not a file."
        )));
    }
    fs::remove_file(&src).map_err(AppError::io)?;
    // Remove now-empty parent folders inside the trash, deepest first.
    if let Some(parent) = src.parent() {
        let files_root = trash_dir.join("files");
        let mut dir = parent.to_path_buf();
        while dir.starts_with(&files_root) && dir != files_root {
            if fs::remove_dir(&dir).is_err() {
                break;
            }
            match dir.parent() {
                Some(next) => dir = next.to_path_buf(),
                None => break,
            }
        }
    }
    let remaining: Vec<String> = read_manifest(trash_dir)
        .into_iter()
        .filter(|entry| entry != path)
        .collect();
    write_manifest(trash_dir, &remaining)?;
    if remaining.is_empty() {
        let _ = fs::remove_dir_all(trash_dir);
    }
    Ok(())
}

pub async fn list_trash(runner: &GitRunner, repo_path: &Path) -> Result<Vec<TrashEntry>, AppError> {
    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let mut entries = Vec::new();
    let mut seen_ids = std::collections::HashSet::new();

    for dir_name in TRASH_DIRS {
        let root = git_dir.join(dir_name);
        let Ok(read_dir) = fs::read_dir(&root) else {
            continue;
        };
        for dir_entry in read_dir.flatten() {
            let trash_dir = dir_entry.path();
            if !trash_dir.is_dir() {
                continue;
            }
            let Some(id) = trash_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
            else {
                continue;
            };
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let created_at = trash_timestamp(&id)
                .map(|dt| dt.to_rfc3339())
                .or_else(|| {
                    fs::metadata(&trash_dir)
                        .ok()
                        .and_then(|meta| meta.modified().ok())
                        .map(|modified| DateTime::<Utc>::from(modified).to_rfc3339())
                })
                .unwrap_or_default();

            for path in read_manifest(&trash_dir) {
                if validate_relative_path(&path).is_err() {
                    continue;
                }
                let Ok(src) = safe_path_under(&trash_dir.join("files"), &path) else {
                    continue;
                };
                let Ok(meta) = fs::symlink_metadata(&src) else {
                    continue;
                };
                if meta.is_dir() {
                    continue;
                }
                entries.push(TrashEntry {
                    id: id.clone(),
                    original_path: path.clone(),
                    created_at: created_at.clone(),
                    size_bytes: meta.len(),
                    destination_exists: fs::symlink_metadata(repo_path.join(&path)).is_ok(),
                });
            }
        }
    }

    entries.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.original_path.cmp(&b.original_path))
    });
    Ok(entries)
}

pub async fn restore_trash(
    runner: &GitRunner,
    repo_path: &Path,
    trash_id: &str,
    original_path: &str,
    overwrite: bool,
) -> Result<(), AppError> {
    if !valid_trash_id(trash_id) {
        return Err(AppError::other("Invalid trash entry"));
    }
    validate_relative_path(original_path)?;

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let trash_dir = trash_dir_for(&git_dir, trash_id)
        .ok_or_else(|| AppError::other("That trash entry no longer exists."))?;
    let src = safe_path_under(&trash_dir.join("files"), original_path)?;
    let meta = fs::symlink_metadata(&src).map_err(|_| {
        AppError::other(format!(
            "'{original_path}' is no longer in the trash folder."
        ))
    })?;
    if meta.is_dir() {
        return Err(AppError::other(format!(
            "Cannot restore '{original_path}': it is not a file."
        )));
    }
    let dest = safe_path_under(repo_path, original_path)?;
    if let Ok(meta) = fs::symlink_metadata(&dest) {
        if !overwrite {
            return Err(AppError::other(format!(
                "'{original_path}' already exists in the working tree. Confirm overwrite to restore it."
            )));
        }
        if meta.is_dir() {
            return Err(AppError::other(format!(
                "Cannot restore '{original_path}': a folder already exists at that path."
            )));
        }
        fs::remove_file(&dest).map_err(AppError::io)?;
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(AppError::io)?;
    }
    fs::rename(&src, &dest)
        .or_else(|_| {
            fs::copy(&src, &dest)
                .map(|_| ())
                .and_then(|_| fs::remove_file(&src))
        })
        .map_err(AppError::io)?;

    let remaining: Vec<String> = read_manifest(&trash_dir)
        .into_iter()
        .filter(|entry| entry != original_path)
        .collect();
    write_manifest(&trash_dir, &remaining)?;
    if remaining.is_empty() {
        let _ = fs::remove_dir_all(&trash_dir);
        cleanup_untracked_only_record(runner, repo_path, trash_id).await;
    }
    Ok(())
}

pub async fn delete_trash(
    runner: &GitRunner,
    repo_path: &Path,
    trash_id: &str,
    original_path: &str,
) -> Result<(), AppError> {
    if !valid_trash_id(trash_id) {
        return Err(AppError::other("Invalid trash entry"));
    }
    validate_relative_path(original_path)?;

    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let git_dir = get_real_git_dir(runner, repo_path).await?;
    let trash_dir = trash_dir_for(&git_dir, trash_id)
        .ok_or_else(|| AppError::other("That trash entry no longer exists."))?;
    remove_trash_entry_file(&trash_dir, original_path)?;
    if !trash_dir.exists() {
        cleanup_untracked_only_record(runner, repo_path, trash_id).await;
    }
    Ok(())
}

pub async fn delete_backup(
    runner: &GitRunner,
    repo_path: &Path,
    backup_ref: &str,
) -> Result<(), AppError> {
    validate_backup_ref(backup_ref)?;
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let record = load_backup_record(runner, repo_path, backup_ref).await;
    remove_backup_files(runner, repo_path, backup_ref, record.as_ref()).await
}

async fn remove_backup_files(
    runner: &GitRunner,
    repo_path: &Path,
    backup_ref: &str,
    record: Option<&BackupRecord>,
) -> Result<(), AppError> {
    let deleted = runner
        .run_write(repo_path, &["update-ref", "-d", backup_ref], 10)
        .await?;
    if !deleted.success() {
        return Err(AppError::other(deleted.stderr));
    }
    let dirty_ref = format!("{backup_ref}-dirty");
    let _ = runner
        .run_write(repo_path, &["update-ref", "-d", &dirty_ref], 10)
        .await;

    if let Some(record) = record {
        if let Ok(git_dir) = get_real_git_dir(runner, repo_path).await {
            for dir in BACKUP_DIRS {
                let _ = fs::remove_file(git_dir.join(dir).join(format!("{}.json", record.id)));
            }
            if let Some(trash_id) = &record.untracked_dir {
                if valid_trash_id(trash_id) {
                    for dir in TRASH_DIRS {
                        let _ = fs::remove_dir_all(git_dir.join(dir).join(trash_id));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Refuse a history-moving restore that would overwrite uncommitted work.
///
/// Reset and amend backups restore the whole working tree, so they require a
/// clean tree. An undo backup is taken while the undone changes are staged, so
/// its working tree is expected to match the backup commit exactly; anything
/// else means the user edited after the undo and the restore would lose it.
async fn ensure_history_restore_safe(
    runner: &GitRunner,
    repo_path: &Path,
    kind: &str,
    head_sha: Option<&str>,
) -> Result<(), AppError> {
    let dirty = || {
        AppError::dirty(
            "Working tree has uncommitted changes. Commit, stash, or discard them before restoring this backup.",
        )
    };
    let status = runner
        .run_read(
            repo_path,
            &["status", "--porcelain=v2", "-z", "--untracked-files=all"],
        )
        .await?;

    if kind == "undo" {
        if let Some(head) = head_sha {
            let has_untracked = status
                .stdout
                .split(|&b| b == 0)
                .any(|part| part.starts_with(b"? "));
            if has_untracked {
                return Err(dirty());
            }
            let diff = runner
                .run_read(repo_path, &["diff", "--quiet", head])
                .await?;
            if !diff.success() {
                return Err(dirty());
            }
            return Ok(());
        }
    }

    if !status.stdout.is_empty() {
        return Err(dirty());
    }
    Ok(())
}

pub async fn restore_backup(
    runner: &GitRunner,
    repo_path: &Path,
    backup_ref: &str,
) -> Result<(), AppError> {
    validate_backup_ref(backup_ref)?;
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let maybe_record = load_backup_record(runner, repo_path, backup_ref).await;

    if let Some(record) = maybe_record {
        if record.kind == "reset" {
            ensure_history_restore_safe(runner, repo_path, "reset", record.head_sha.as_deref())
                .await?;
            // Restore HEAD commit (R07)
            if let Some(ref head) = record.head_sha {
                let out = runner
                    .run_write(repo_path, &["reset", "--hard", head], 30)
                    .await?;
                if !out.success() {
                    return Err(AppError::other(out.stderr));
                }
            }

            // Restore dirty state using stash apply --index so no stash merge commit is added to history!
            if let Some(ref stash) = record.stash_sha {
                let out = runner
                    .run_write(repo_path, &["stash", "apply", "--index", stash], 30)
                    .await?;
                if !out.success() {
                    // Try fallback without --index if index merge conflicted
                    let _ = runner
                        .run_write(repo_path, &["stash", "apply", stash], 30)
                        .await;
                }
            }
        } else if record.kind == "amend"
            || record.kind == "undo"
            || record.kind == "squash"
            || record.kind == "reorder"
        {
            ensure_history_restore_safe(
                runner,
                repo_path,
                &record.kind,
                record.head_sha.as_deref(),
            )
            .await?;
            // Put HEAD back on the pre-rewrite commit. The squashed/reordered
            // commits' changes are contained in the pre-rewrite commit, so a
            // hard reset restores the exact prior state.
            if let Some(ref head) = record.head_sha {
                let out = runner
                    .run_write(repo_path, &["reset", "--hard", head], 30)
                    .await?;
                if !out.success() {
                    return Err(AppError::other(out.stderr));
                }
            }
        } else if record.kind == "discard" {
            // Restore ONLY the specific tracked files that were discarded (R08).
            // Older records could list untracked paths alongside tracked ones;
            // only paths present in the stash commit can be checked out.
            if let Some(ref stash) = record.stash_sha {
                if !record.paths.is_empty() {
                    let tree = runner
                        .run_read(repo_path, &["ls-tree", "-r", "--name-only", "-z", stash])
                        .await?;
                    let stash_paths: std::collections::HashSet<String> = tree
                        .stdout
                        .split(|&b| b == 0)
                        .filter(|p| !p.is_empty())
                        .map(|p| String::from_utf8_lossy(p).to_string())
                        .collect();
                    let mut checkout_args = vec!["checkout", stash.as_str(), "--"];
                    for p in &record.paths {
                        if stash_paths.contains(p) {
                            validate_relative_path(p)?;
                            checkout_args.push(p.as_str());
                        }
                    }
                    if checkout_args.len() > 3 {
                        let out = runner
                            .run_write_literal(repo_path, &checkout_args, 30)
                            .await?;
                        if !out.success() {
                            return Err(AppError::other(out.stderr));
                        }
                    }
                }
            }

            // Restore untracked files from trash (R09). A partial discard can
            // leave part of the file behind, so the trashed copy replaces it.
            if let Some(ref trash_id) = record.untracked_dir {
                let git_dir = get_real_git_dir(runner, repo_path).await?;
                let mut trash_dir = git_dir.join("vantage-trash").join(trash_id);
                if !trash_dir.exists() {
                    let legacy_trash = git_dir.join("relay-trash").join(trash_id);
                    if legacy_trash.exists() {
                        trash_dir = legacy_trash;
                    }
                }
                let manifest_file = trash_dir.join("manifest.json");
                if manifest_file.exists() {
                    if let Ok(manifest_content) = fs::read_to_string(&manifest_file) {
                        if let Ok(untracked_paths) =
                            serde_json::from_str::<Vec<String>>(&manifest_content)
                        {
                            let trash_files_dir = trash_dir.join("files");
                            for u in untracked_paths {
                                let src = safe_path_under(&trash_files_dir, &u)?;
                                let dest = safe_path_under(repo_path, &u)?;
                                let Ok(meta) = fs::symlink_metadata(&src) else {
                                    continue;
                                };
                                if meta.is_dir() {
                                    continue;
                                }
                                if let Some(parent) = dest.parent() {
                                    let _ = fs::create_dir_all(parent);
                                }
                                let _ = fs::rename(&src, &dest).or_else(|_| {
                                    fs::copy(&src, &dest).and_then(|_| fs::remove_file(&src))
                                });
                            }
                        }
                    }
                }
            }
        }
        return Ok(());
    }

    // Fallback for raw refs without metadata records
    if backup_ref.ends_with("-dirty") {
        let out = runner
            .run_write(repo_path, &["stash", "apply", "--index", backup_ref], 30)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    } else if backup_ref.contains("reset")
        || backup_ref.contains("amend")
        || backup_ref.contains("undo")
        || backup_ref.contains("squash")
        || backup_ref.contains("reorder")
    {
        ensure_history_restore_safe(runner, repo_path, "reset", None).await?;
        let out = runner
            .run_write(repo_path, &["reset", "--hard", backup_ref], 30)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    } else if backup_ref.contains("discard") {
        let out = runner
            .run_write(repo_path, &["stash", "apply", backup_ref], 30)
            .await?;
        if !out.success() {
            return Err(AppError::other(out.stderr));
        }
    }
    Ok(())
}

fn backup_ref_timestamp(r_ref: &str) -> Option<i64> {
    let ts_str = r_ref
        .strip_prefix("refs/vantage/backup/")
        .or_else(|| r_ref.strip_prefix("refs/relay/backup/"))?;
    let ts_part = ts_str.split(['_', '-']).next()?;
    let ts = ts_part.parse::<i64>().ok()?;
    Some(if ts > 1_000_000_000_000 {
        ts / 1000
    } else {
        ts
    })
}

pub async fn prune_old_backups(runner: &GitRunner, repo_path: &Path) -> usize {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;
    let thirty_days_ago = Utc::now().timestamp() - (30 * 24 * 3600);
    let Ok(backups) = list_backups(runner, repo_path).await else {
        return 0;
    };
    let mut removed = 0;
    for b in backups {
        let record = load_backup_record(runner, repo_path, &b.r#ref).await;
        let is_old = match &record {
            Some(record) => DateTime::parse_from_rfc3339(&record.created_at)
                .map(|created| created.timestamp() < thirty_days_ago)
                .unwrap_or(false),
            None => backup_ref_timestamp(&b.r#ref)
                .map(|timestamp| timestamp < thirty_days_ago)
                .unwrap_or(false),
        };
        if is_old
            && remove_backup_files(runner, repo_path, &b.r#ref, record.as_ref())
                .await
                .is_ok()
        {
            removed += 1;
        }
    }
    removed
}
