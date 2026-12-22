//! Submodule detection and updates.
//!
//! `git submodule status` is the source of truth for the entries; `.gitmodules`
//! supplies the remote URL shown in the details pane.

use crate::error::AppError;
use crate::git::runner::GitRunner;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// One line of `git submodule status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleEntry {
    pub path: String,
    pub sha: String,
    /// Checked out (`true`) vs. not initialized (`-` in status, `false`).
    pub initialized: bool,
    /// Checked-out commit differs from the commit recorded by the parent.
    pub modified: bool,
    /// Merge conflict in the submodule.
    pub conflicted: bool,
    pub describe: Option<String>,
    pub url: Option<String>,
}

impl SubmoduleEntry {
    pub fn state_label(&self) -> &'static str {
        if self.conflicted {
            "conflict"
        } else if !self.initialized {
            "not initialized"
        } else if self.modified {
            "modified"
        } else {
            "up to date"
        }
    }
}

/// Parse `git submodule status` output.
///
/// Lines look like ` <sha> <path> (<describe>)`, optionally prefixed with `-`
/// (not initialized), `+` (checked-out commit differs) or `U` (conflict).
pub fn parse_submodule_status(output: &str) -> Vec<SubmoduleEntry> {
    let mut entries = Vec::new();
    for raw in output.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let mut chars = line.chars();
        let marker = chars.next().unwrap_or(' ');
        let (initialized, modified, conflicted) = match marker {
            '-' => (false, false, false),
            '+' => (true, true, false),
            'U' => (true, false, true),
            ' ' => (true, false, false),
            _ => continue,
        };
        let rest = chars.as_str().trim_start();
        let Some((sha, after_sha)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        let after_sha = after_sha.trim_start();
        if sha.is_empty() || after_sha.is_empty() {
            continue;
        }
        let (path, describe) = if after_sha.ends_with(')') {
            if let Some((path, describe)) = after_sha.rsplit_once(" (") {
                (
                    path.trim_end().to_string(),
                    Some(describe.trim_end_matches(')').to_string()),
                )
            } else {
                (after_sha.to_string(), None)
            }
        } else {
            (after_sha.to_string(), None)
        };
        if path.is_empty() {
            continue;
        }
        entries.push(SubmoduleEntry {
            path,
            sha: sha.to_string(),
            initialized,
            modified,
            conflicted,
            describe: describe.filter(|desc| !desc.is_empty()),
            url: None,
        });
    }
    entries
}

/// Parse `.gitmodules` into `(path, url)` pairs.
pub fn parse_gitmodules(text: &str) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut current_path: Option<String> = None;
    let mut current_url: Option<String> = None;

    fn flush(
        entries: &mut Vec<(String, String)>,
        path: &mut Option<String>,
        url: &mut Option<String>,
    ) {
        if let (Some(path), Some(url)) = (path.take(), url.take()) {
            if !path.is_empty() && !url.is_empty() {
                entries.push((path, url));
            }
        }
    }

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') {
            flush(&mut entries, &mut current_path, &mut current_url);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').to_string();
        match key.as_str() {
            "path" => current_path = Some(value),
            "url" => current_url = Some(value),
            _ => {}
        }
    }
    flush(&mut entries, &mut current_path, &mut current_url);
    entries
}

/// Read the submodule paths declared by `.gitmodules`.
pub fn submodule_paths_from_file(repo_path: &Path) -> Vec<String> {
    std::fs::read_to_string(repo_path.join(".gitmodules"))
        .map(|text| {
            parse_gitmodules(&text)
                .into_iter()
                .map(|(path, _)| path)
                .collect()
        })
        .unwrap_or_default()
}

/// True when the repository has a `.gitmodules` file.
pub fn has_submodules(repo_path: &Path) -> bool {
    repo_path.join(".gitmodules").is_file()
}

/// Does `path` fall inside one of the submodule mount points?
pub fn is_submodule_path(paths: &[String], path: &str) -> bool {
    paths.iter().any(|submodule| {
        path == submodule
            || path
                .strip_prefix(submodule.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Run `git submodule status` and attach URLs from `.gitmodules`.
pub async fn list_submodules(
    runner: &GitRunner,
    repo_path: &Path,
) -> Result<Vec<SubmoduleEntry>, AppError> {
    let out = runner.run_read(repo_path, &["submodule", "status"]).await?;
    if !out.success() {
        return Err(AppError::other(out.stderr.trim().to_string()).with_stderr(out.stderr.clone()));
    }
    let urls: HashMap<String, String> = std::fs::read_to_string(repo_path.join(".gitmodules"))
        .map(|text| parse_gitmodules(&text).into_iter().collect())
        .unwrap_or_default();
    let mut entries = parse_submodule_status(&out.stdout_string());
    for entry in &mut entries {
        entry.url = urls.get(&entry.path).cloned();
    }
    Ok(entries)
}

/// Initialize and update every submodule recursively.
pub async fn update_submodules(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let repo_lock = runner.get_repo_lock(repo_path).await;
    let _repo_guard = repo_lock.lock().await;

    let out = runner
        .run_write(
            repo_path,
            &["submodule", "update", "--init", "--recursive"],
            300,
        )
        .await?;
    if !out.success() {
        if let Some(error) = crate::git::lfs::classify_lfs_error(&out.stderr) {
            return Err(error);
        }
        let stderr = out.stderr.trim().to_string();
        return Err(AppError::new(
            "SubmoduleUpdate",
            if stderr.is_empty() {
                "Could not update submodules.".to_string()
            } else {
                format!("Could not update submodules: {stderr}")
            },
        )
        .with_stderr(out.stderr));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::runner::fake_git_program;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("vantage_sub_{}_{}", name, uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn parses_every_status_marker_and_describe_suffix() {
        let output = " abc1234567890abcdef1234567890abcdef123456 libs/a (v1.2.0)\n\
                      -def4567890abcdef1234567890abcdef12345678 libs/b\n\
                      +1234567890abcdef1234567890abcdef12345678 vendor/c (heads/main)\n\
                      U9999999999999999999999999999999999999999 libs/d\n";
        let entries = parse_submodule_status(output);
        assert_eq!(entries.len(), 4);

        assert_eq!(entries[0].path, "libs/a");
        assert!(entries[0].initialized);
        assert!(!entries[0].modified);
        assert_eq!(entries[0].describe.as_deref(), Some("v1.2.0"));
        assert_eq!(entries[0].state_label(), "up to date");

        assert_eq!(entries[1].path, "libs/b");
        assert!(!entries[1].initialized);
        assert_eq!(entries[1].sha, "def4567890abcdef1234567890abcdef12345678");
        assert_eq!(entries[1].state_label(), "not initialized");

        assert!(entries[2].modified);
        assert_eq!(entries[2].path, "vendor/c");
        assert_eq!(entries[2].describe.as_deref(), Some("heads/main"));

        assert!(entries[3].conflicted);
        assert_eq!(entries[3].state_label(), "conflict");
    }

    #[test]
    fn handles_paths_with_spaces_and_blank_output() {
        let entries = parse_submodule_status(" abc libs/my module (v1)\n\n");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "libs/my module");
        assert_eq!(entries[0].describe.as_deref(), Some("v1"));
        assert!(parse_submodule_status("   \n").is_empty());
    }

    #[test]
    fn parses_gitmodules_paths_and_urls() {
        let text = "# comment\n\
                    [submodule \"a\"]\n\
                    \tpath = libs/a\n\
                    \turl = https://example.com/a.git\n\
                    [submodule \"b\"]\n\
                    path = vendor/b\n\
                    url = git@example.com:b.git\n";
        assert_eq!(
            parse_gitmodules(text),
            vec![
                (
                    "libs/a".to_string(),
                    "https://example.com/a.git".to_string()
                ),
                ("vendor/b".to_string(), "git@example.com:b.git".to_string()),
            ]
        );
    }

    #[test]
    fn detects_paths_inside_a_submodule_mount() {
        let paths = vec!["libs/a".to_string()];
        assert!(is_submodule_path(&paths, "libs/a"));
        assert!(is_submodule_path(&paths, "libs/a/src/file.rs"));
        assert!(!is_submodule_path(&paths, "libs/ab"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn lists_submodules_and_attaches_urls() {
        let dir = temp_dir("list");
        std::fs::write(
            dir.join(".gitmodules"),
            "[submodule \"a\"]\n\tpath = libs/a\n\turl = https://example.com/a.git\n",
        )
        .unwrap();
        let program = fake_git_program(
            &dir,
            "case \"$*\" in\n  *'submodule status'*) echo ' abc123 libs/a (v1)'; exit 0 ;;\n  *) exit 0 ;;\nesac",
        );
        let runner = GitRunner::with_program(program);
        let entries = list_submodules(&runner, &dir).await.expect("list");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].url.as_deref(), Some("https://example.com/a.git"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn update_runs_init_recursive_and_reports_failures() {
        let dir = temp_dir("update");
        let log = dir.join("args.log");
        let body = format!("echo \"$*\" >> '{}'\nexit 0", log.display());
        let program = fake_git_program(&dir, &body);
        let runner = GitRunner::with_program(program);
        update_submodules(&runner, &dir).await.expect("update");
        let logged = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            logged.contains("submodule update --init --recursive"),
            "{logged}"
        );

        let failing = fake_git_program(&dir, "echo 'fatal: clone failed' >&2\nexit 1");
        let runner = GitRunner::with_program(failing);
        let error = update_submodules(&runner, &dir)
            .await
            .expect_err("failure must surface");
        assert_eq!(error.code, "SubmoduleUpdate");
        assert!(error.message.contains("clone failed"));

        let _ = std::fs::remove_dir_all(dir);
    }
}
