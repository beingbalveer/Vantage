//! Git LFS detection, initialization and error classification.
//!
//! Detection works without git-lfs installed: `.gitattributes` filters and
//! pointer files are plain text. The optional `git lfs` probe and commands
//! degrade gracefully when the extension is unavailable.

use crate::error::AppError;
use crate::git::runner::GitRunner;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;

/// First line of a Git LFS pointer file.
pub const LFS_POINTER_VERSION: &str = "version https://git-lfs.github.com/spec/v1";

/// What Vantage knows about a repository's LFS usage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LfsInfo {
    /// `git lfs` is available on this machine.
    pub available: bool,
    /// The repository tracks files with LFS (attributes or `git lfs ls-files`).
    pub uses_lfs: bool,
    /// `git lfs install --local` has configured the repository filters.
    pub initialized: bool,
    /// Paths returned by `git lfs ls-files -n` when available.
    pub tracked_files: Vec<String>,
}

impl LfsInfo {
    /// True when the repository uses LFS but this machine cannot run it.
    pub fn missing_tool(&self) -> bool {
        self.uses_lfs && !self.available
    }

    /// True when LFS is available and the repository still needs initializing.
    pub fn needs_initialization(&self) -> bool {
        self.uses_lfs && self.available && !self.initialized
    }
}

/// Does a `.gitattributes` body contain an LFS filter rule?
pub fn attributes_use_lfs(text: &str) -> bool {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    text.lines().any(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            return false;
        }
        line.split_whitespace()
            .any(|token| token == "filter=lfs" || token == "diff=lfs")
    })
}

/// Detect LFS tracking from the repository's root `.gitattributes`.
pub fn repo_uses_lfs_attributes(repo_path: &Path) -> bool {
    let attributes = repo_path.join(".gitattributes");
    std::fs::read_to_string(attributes)
        .map(|text| attributes_use_lfs(&text))
        .unwrap_or(false)
}

/// Does this text look like a Git LFS pointer file rather than real content?
pub fn is_lfs_pointer_text(text: &str) -> bool {
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return false;
    };
    first.trim_end_matches('\r').trim() == LFS_POINTER_VERSION
        && text
            .lines()
            .any(|line| line.trim_start().starts_with("oid sha256:"))
}

/// Read at most the pointer-sized prefix of a file and check for LFS pointer
/// syntax. Large or binary files return `false` without being loaded.
pub fn is_lfs_pointer_file(path: &Path) -> bool {
    const POINTER_MAX_BYTES: u64 = 1024;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > POINTER_MAX_BYTES {
        return false;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file
        .take(POINTER_MAX_BYTES)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return false;
    }
    match String::from_utf8(bytes) {
        Ok(text) => is_lfs_pointer_text(&text),
        Err(_) => false,
    }
}

/// Is `git lfs` installed and callable through this runner?
pub async fn lfs_available(runner: &GitRunner) -> bool {
    match runner.run(None, &["lfs", "version"], 5, false).await {
        Ok(output) => output.success(),
        Err(_) => false,
    }
}

/// Parse `git lfs ls-files -n` output into repository-relative paths.
pub fn parse_ls_files_names(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

async fn tracked_lfs_files(runner: &GitRunner, repo_path: &Path, available: bool) -> Vec<String> {
    if !available {
        return Vec::new();
    }
    match runner.run_read(repo_path, &["lfs", "ls-files", "-n"]).await {
        Ok(output) if output.success() => parse_ls_files_names(&output.stdout_string()),
        _ => Vec::new(),
    }
}

/// True when local LFS filters are configured in `.git/config`.
pub async fn lfs_initialized(runner: &GitRunner, repo_path: &Path) -> bool {
    match runner
        .run_read(
            repo_path,
            &["config", "--local", "--get", "filter.lfs.clean"],
        )
        .await
    {
        Ok(output) if output.success() => output.stdout_string().contains("git-lfs"),
        _ => false,
    }
}

/// Full LFS status for one repository.
pub async fn lfs_status(runner: &GitRunner, repo_path: &Path) -> LfsInfo {
    let available = lfs_available(runner).await;
    let tracked_files = tracked_lfs_files(runner, repo_path, available).await;
    let uses_lfs = repo_uses_lfs_attributes(repo_path) || !tracked_files.is_empty();
    let initialized = if uses_lfs {
        lfs_initialized(runner, repo_path).await
    } else {
        false
    };
    LfsInfo {
        available,
        uses_lfs,
        initialized,
        tracked_files,
    }
}

fn lfs_command_failed(action: &str, stderr: &str) -> AppError {
    let stderr = stderr.trim().to_string();
    let lower = stderr.to_lowercase();
    if lower.contains("is not a git command")
        || lower.contains("no such file")
        || lower.contains("command not found")
    {
        return AppError::new(
            "LfsMissing",
            "Git LFS is not installed. Install git-lfs, then try again.",
        )
        .with_stderr(stderr);
    }
    let first = stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("Git LFS failed");
    AppError::new("LfsError", format!("Could not {action}: {first}")).with_stderr(stderr)
}

/// Configure LFS filters for this repository only (`git lfs install --local`).
pub async fn install_local(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let out = runner
        .run_write(repo_path, &["lfs", "install", "--local"], 30)
        .await?;
    if !out.success() {
        return Err(lfs_command_failed("initialize Git LFS", &out.stderr));
    }
    Ok(())
}

/// Download the repository's LFS objects (`git lfs pull`).
pub async fn pull(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    let out = runner.run_write(repo_path, &["lfs", "pull"], 300).await?;
    if !out.success() {
        if let Some(error) = classify_lfs_error(&out.stderr) {
            return Err(error);
        }
        return Err(lfs_command_failed("pull Git LFS files", &out.stderr));
    }
    Ok(())
}

/// Initialize LFS locally, then pull its objects.
pub async fn initialize(runner: &GitRunner, repo_path: &Path) -> Result<(), AppError> {
    install_local(runner, repo_path).await?;
    pull(runner, repo_path).await
}

/// Turn Git/Git LFS large-file and pointer failures into an actionable error.
pub fn classify_lfs_error(stderr: &str) -> Option<AppError> {
    let lower = stderr.to_lowercase();
    let too_large = lower.contains("this exceeds github's file size limit")
        || lower.contains("gh001")
        || (lower.contains("exceeds") && lower.contains("file size limit"))
        || lower.contains("exceeds the 100.00 mb");
    if too_large {
        return Some(
            AppError::new(
                "LfsRequired",
                "Push rejected: a file is larger than the remote's size limit. Track it with \
                 Git LFS (`git lfs track <file>`), commit the .gitattributes change, and push \
                 again.",
            )
            .with_stderr(stderr),
        );
    }

    let missing = lower.contains("git-lfs: command not found")
        || lower.contains("git: 'lfs' is not a git command")
        || (lower.contains("git-lfs") && lower.contains("not found"));
    if missing {
        return Some(
            AppError::new(
                "LfsMissing",
                "Git LFS is not installed. Install git-lfs, then retry the operation.",
            )
            .with_stderr(stderr),
        );
    }

    let lfs_failure = lower.contains("git-lfs")
        || lower.contains("git lfs")
        || (lower.contains("lfs")
            && (lower.contains("batch response")
                || lower.contains("pointer")
                || lower.contains("smudge")
                || lower.contains("filter-process")));
    if lfs_failure {
        let first = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("Git LFS reported an error");
        return Some(
            AppError::new(
                "LfsError",
                format!(
                    "Git LFS error: {first}. Initialize Git LFS for this repository \
                     (`git lfs install --local` and `git lfs pull`), then retry."
                ),
            )
            .with_stderr(stderr),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::runner::fake_git_program;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("vantage_lfs_{}_{}", name, uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn attributes_filters_detect_lfs_rules_only_outside_comments() {
        assert!(attributes_use_lfs(
            "*.psd filter=lfs diff=lfs merge=lfs -text\n"
        ));
        assert!(attributes_use_lfs(
            "# comment\n*.bin   filter=lfs  diff=lfs\n"
        ));
        assert!(!attributes_use_lfs("*.rs text eol=lf\n"));
        assert!(!attributes_use_lfs("# *.bin filter=lfs\n"));
        assert!(attributes_use_lfs(
            "\u{feff}*.zip filter=lfs diff=lfs merge=lfs -text"
        ));
    }

    #[test]
    fn lfs_pointer_detection_requires_version_and_oid() {
        let pointer = "version https://git-lfs.github.com/spec/v1\n\
                       oid sha256:0123456789abcdef\n\
                       size 12345\n";
        assert!(is_lfs_pointer_text(pointer));
        assert!(!is_lfs_pointer_text(
            "version https://git-lfs.github.com/spec/v1\n"
        ));
        assert!(!is_lfs_pointer_text("regular text file\n"));
        assert!(!is_lfs_pointer_text(""));
    }

    #[test]
    fn pointer_file_detection_reads_small_files_only() {
        let dir = temp_dir("pointer");
        let pointer = dir.join("image.psd");
        std::fs::write(
            &pointer,
            "version https://git-lfs.github.com/spec/v1\noid sha256:abcd\nsize 5\n",
        )
        .unwrap();
        assert!(is_lfs_pointer_file(&pointer));

        let big = dir.join("big.bin");
        std::fs::write(&big, "x".repeat(4096)).unwrap();
        assert!(!is_lfs_pointer_file(&big));
        assert!(!is_lfs_pointer_file(&dir.join("missing")));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ls_files_names_ignore_blank_lines() {
        assert_eq!(
            parse_ls_files_names("assets/a.psd\n\nassets/b.bin\n"),
            vec!["assets/a.psd".to_string(), "assets/b.bin".to_string()]
        );
    }

    #[test]
    fn large_file_push_errors_are_turned_into_lfs_hints() {
        let error = classify_lfs_error(
            "remote: error: GH001: Large files detected.\n\
             remote: error: File big.zip is 120.00 MB; this exceeds GitHub's file size limit of 100.00 MB",
        )
        .expect("large file error");
        assert_eq!(error.code, "LfsRequired");
        assert!(error.message.contains("Git LFS"));
        assert!(error.stderr.as_deref().unwrap().contains("GH001"));

        let missing = classify_lfs_error("git: 'lfs' is not a git command. See 'git --help'.")
            .expect("missing lfs");
        assert_eq!(missing.code, "LfsMissing");

        let pointer = classify_lfs_error("fatal: could not smudge git-lfs pointer")
            .expect("lfs pointer error");
        assert_eq!(pointer.code, "LfsError");

        assert!(classify_lfs_error("fatal: repository not found").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn status_works_without_git_lfs_installed() {
        let dir = temp_dir("missing");
        std::fs::write(dir.join(".gitattributes"), "*.psd filter=lfs\n").unwrap();
        let program = fake_git_program(
            &dir,
            "case \"$*\" in\n  *'lfs version'*|*'lfs install'*) echo \"git: 'lfs' is not a git command\" >&2; exit 1 ;;\n  *'lfs ls-files'*) exit 1 ;;\n  *'config --local --get filter.lfs.clean'*) exit 1 ;;\n  *) exit 0 ;;\nesac",
        );
        let runner = GitRunner::with_program(program);
        let info = lfs_status(&runner, &dir).await;
        assert!(!info.available);
        assert!(info.uses_lfs);
        assert!(info.missing_tool());
        assert!(info.tracked_files.is_empty());

        let install = install_local(&runner, &dir)
            .await
            .expect_err("install must report missing git-lfs clearly");
        assert_eq!(install.code, "LfsMissing");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_and_pull_invoke_git_lfs_commands() {
        let dir = temp_dir("commands");
        std::fs::write(dir.join(".gitattributes"), "*.psd filter=lfs\n").unwrap();
        let log = dir.join("args.log");
        let body = format!(
            "echo \"$*\" >> '{}'\ncase \"$*\" in\n  *'lfs version'*) echo 'git-lfs/3.5.0'; exit 0 ;;\n  *'lfs ls-files -n'*) echo 'assets/a.psd'; exit 0 ;;\n  *'config --local --get filter.lfs.clean'*) echo 'git-lfs clean -- %f'; exit 0 ;;\n  *) exit 0 ;;\nesac",
            log.display()
        );
        let program = fake_git_program(&dir, &body);
        let runner = GitRunner::with_program(program);

        let info = lfs_status(&runner, &dir).await;
        assert!(info.available);
        assert!(info.uses_lfs);
        assert!(info.initialized);
        assert_eq!(info.tracked_files, vec!["assets/a.psd".to_string()]);

        initialize(&runner, &dir).await.expect("initialize lfs");
        let logged = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(logged.contains("lfs install --local"), "{logged}");
        assert!(logged.contains("lfs pull"), "{logged}");

        let _ = std::fs::remove_dir_all(dir);
    }
}
