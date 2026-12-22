use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    pub code: String,
    pub message: String,
    pub stderr: Option<String>,
}

impl AppError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            stderr: None,
        }
    }

    pub fn with_stderr(mut self, stderr: impl Into<String>) -> Self {
        self.stderr = Some(stderr.into());
        self
    }

    pub fn git_missing() -> Self {
        Self::new("GitMissing", "Git executable was not found on PATH.")
    }

    pub fn not_a_repo(path: &str) -> Self {
        Self::new(
            "NotARepo",
            format!("The path '{}' is not a Git repository.", path),
        )
    }

    pub fn path_missing(path: &str) -> Self {
        Self::new(
            "PathMissing",
            format!("The path '{}' does not exist.", path),
        )
    }

    pub fn timeout(msg: impl Into<String>) -> Self {
        Self::new("Timeout", msg)
    }

    pub fn cancelled() -> Self {
        Self::new("Cancelled", "Clone cancelled.")
    }

    pub fn is_cancelled(&self) -> bool {
        self.code == "Cancelled"
    }

    pub fn auth_failed(stderr: Option<String>) -> Self {
        let mut err = Self::new(
            "AuthFailed",
            "Git needs credentials. Run `git fetch` from a terminal once to sign in.",
        );
        err.stderr = stderr;
        err
    }

    pub fn dirty(msg: impl Into<String>) -> Self {
        Self::new("Dirty", msg)
    }

    pub fn conflict(msg: impl Into<String>) -> Self {
        Self::new("Conflict", msg)
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new("NotFound", msg)
    }

    pub fn too_large(msg: impl Into<String>) -> Self {
        Self::new("TooLarge", msg)
    }

    pub fn io(err: std::io::Error) -> Self {
        Self::new("Io", err.to_string())
    }

    pub fn other(msg: impl Into<String>) -> Self {
        Self::new("Other", msg)
    }

    /// A git hook (pre-commit, commit-msg, ...) rejected the operation.
    ///
    /// The hook output is stripped of terminal colour codes and kept in both
    /// `message` and `stderr`, so old callers that only print `message` still
    /// show why the hook failed while the UI can show a dedicated "Hook failed"
    /// presentation.
    pub fn hook_failed(output: impl Into<String>) -> Self {
        let clean = strip_ansi(&output.into()).trim().to_string();
        let text = if clean.is_empty() {
            "A git hook failed.".to_string()
        } else {
            clean
        };
        Self {
            code: "HookFailed".to_string(),
            message: text.clone(),
            stderr: (!text.is_empty()).then_some(text),
        }
    }

    pub fn is_hook_failure(&self) -> bool {
        self.code == "HookFailed"
    }

    pub fn is_dirty(&self) -> bool {
        self.code == "Dirty"
    }

    /// The most useful output to show: git's stderr when present, otherwise
    /// the message itself.
    pub fn output(&self) -> Option<&str> {
        self.stderr
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .or_else(|| {
                let message = self.message.trim();
                (!message.is_empty()).then_some(message)
            })
    }
}

/// Remove ANSI CSI/OSC escape sequences so hook output renders as plain text
/// in labels, dialogs and copied diagnostics.
///
/// Handles colour/style sequences (`ESC [ ... m`), cursor movement, and OSC
/// hyperlinks (`ESC ] ... BEL`/`ST`). Unterminated sequences are dropped up to
/// the end of the string rather than leaking escape bytes into the UI.
pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                // CSI: parameters/intermediates then one final byte 0x40..=0x7e.
                chars.next();
                for next in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                // OSC: terminated by BEL or ST (ESC \).
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\u{07}' {
                        break;
                    }
                    if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some(other) if other == '(' || other == ')' => {
                // Character set selection: ESC ( B
                chars.next();
                chars.next();
            }
            Some(_) => {
                // Two-byte escape; drop the selector as well.
                chars.next();
            }
            None => {}
        }
    }
    out
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}]: {}", self.code, self.message)
    }
}

impl std::error::Error for AppError {}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        AppError::io(e)
    }
}

impl From<serde_json::Error> for AppError {
    fn from(e: serde_json::Error) -> Self {
        AppError::new("Serialization", e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_removes_colors_hyperlinks_and_keeps_text() {
        let raw = "\u{1b}[31merror:\u{1b}[0m hook said \u{1b}[1;33mno\u{1b}[0m\n\u{1b}]8;;https://example.test\u{1b}\\link\u{1b}]8;;\u{1b}\\";
        assert_eq!(strip_ansi(raw), "error: hook said no\nlink");
    }

    #[test]
    fn strip_ansi_drops_unterminated_sequences() {
        assert_eq!(strip_ansi("before\u{1b}[31"), "before");
        assert_eq!(strip_ansi("before\u{1b}]8;;open"), "before");
    }

    #[test]
    fn hook_failed_carries_clean_output_in_stderr_and_message() {
        let error = AppError::hook_failed("\u{1b}[31;1mblocked by lint\u{1b}[0m\n");
        assert!(error.is_hook_failure());
        assert_eq!(error.output(), Some("blocked by lint"));
        assert_eq!(error.stderr.as_deref(), Some("blocked by lint"));
        assert_eq!(error.message, "blocked by lint");
    }

    #[test]
    fn dirty_and_other_errors_are_distinct() {
        assert!(AppError::dirty("dirty").is_dirty());
        assert!(!AppError::other("dirty").is_dirty());
        assert!(!AppError::hook_failed("x").is_dirty());
    }
}
