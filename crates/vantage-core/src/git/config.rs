//! Network overrides applied to Git invocations.
//!
//! Proxy and credential-helper preferences live in Vantage's settings, but
//! every Git call still has to honour them. The runner prefixes these values
//! with `-c` so they apply to clones, fetches, pulls and pushes without
//! rewriting the user's global Git configuration.

use serde::{Deserialize, Serialize};

/// Git configuration overrides passed to every command with `-c`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitConfig {
    /// Sent as both `http.proxy` and `https.proxy`.
    pub proxy: Option<String>,
    /// Sent as the selected `credential.helper` (after clearing inherited
    /// helpers so the choice is deterministic).
    pub credential_helper: Option<String>,
}

impl GitConfig {
    pub fn is_empty(&self) -> bool {
        self.proxy.is_none() && self.credential_helper.is_none()
    }

    /// `-c key=value` arguments for every configured override.
    pub fn git_args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let Some(proxy) = self.proxy.as_deref().and_then(sanitize_proxy) {
            args.push("-c".to_string());
            args.push(format!("http.proxy={proxy}"));
            args.push("-c".to_string());
            args.push(format!("https.proxy={proxy}"));
        }
        if let Some(helper) = self
            .credential_helper
            .as_deref()
            .and_then(sanitize_credential_helper)
        {
            // An empty helper resets helpers inherited from system/global
            // config; the chosen helper then runs alone.
            args.push("-c".to_string());
            args.push("credential.helper=".to_string());
            args.push("-c".to_string());
            args.push(format!("credential.helper={helper}"));
        }
        args
    }
}

/// Trim a proxy value and reject control characters that would corrupt args.
pub fn sanitize_proxy(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Trim a credential helper name and reject control characters.
pub fn sanitize_credential_helper(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(trimmed.to_string())
}

/// Pick a proxy from the process environment, matching the variables Git and
/// curl honour. `HTTPS_PROXY` / `https_proxy` win over HTTP ones.
pub fn detect_proxy_from_env() -> Option<String> {
    proxy_from_env_values(|key| std::env::var(key).ok())
}

/// Pure helper behind [`detect_proxy_from_env`] so precedence can be tested
/// without mutating the process environment.
pub fn proxy_from_env_values<F>(lookup: F) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    const KEYS: [&str; 6] = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ];
    for key in KEYS {
        if let Some(value) = lookup(key) {
            if let Some(proxy) = sanitize_proxy(&value) {
                return Some(proxy);
            }
        }
    }
    None
}

/// Parse `git config --get http.proxy` output into a usable proxy.
pub fn parse_proxy_config_output(output: &str) -> Option<String> {
    output.lines().find_map(sanitize_proxy)
}

/// Detect the system proxy from Git's own configuration, then the environment.
///
/// Used by Settings to offer the detected value; Git itself still reads its
/// config when no override is set.
pub async fn detect_system_proxy(
    runner: &crate::git::runner::GitRunner,
    repo_path: Option<&std::path::Path>,
) -> Option<String> {
    if let Ok(output) = runner
        .run(repo_path, &["config", "--get", "http.proxy"], 5, false)
        .await
    {
        if output.success() {
            if let Some(proxy) = parse_proxy_config_output(&output.stdout_string()) {
                return Some(proxy);
            }
        }
    }
    detect_proxy_from_env()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_config_adds_no_arguments() {
        assert!(GitConfig::default().is_empty());
        assert!(GitConfig::default().git_args().is_empty());
    }

    #[test]
    fn proxy_is_sent_for_http_and_https() {
        let config = GitConfig {
            proxy: Some(" http://proxy.local:8080 ".to_string()),
            credential_helper: None,
        };
        assert_eq!(
            config.git_args(),
            vec![
                "-c",
                "http.proxy=http://proxy.local:8080",
                "-c",
                "https.proxy=http://proxy.local:8080",
            ]
        );
    }

    #[test]
    fn credential_helper_clears_inherited_helpers_first() {
        let config = GitConfig {
            proxy: None,
            credential_helper: Some("manager".to_string()),
        };
        assert_eq!(
            config.git_args(),
            vec![
                "-c",
                "credential.helper=",
                "-c",
                "credential.helper=manager",
            ]
        );
    }

    #[test]
    fn control_characters_are_rejected_in_overrides() {
        assert_eq!(sanitize_proxy("   "), None);
        assert_eq!(sanitize_proxy("http://a\nb"), None);
        assert_eq!(sanitize_proxy("http://a:1"), Some("http://a:1".to_string()));
        assert_eq!(sanitize_credential_helper("man\nager"), None);
        let config = GitConfig {
            proxy: Some("bad\nproxy".to_string()),
            credential_helper: Some(String::new()),
        };
        assert!(config.git_args().is_empty());
    }

    #[test]
    fn env_detection_prefers_https_and_skips_blank_values() {
        let proxy = proxy_from_env_values(|key| match key {
            "HTTP_PROXY" => Some("http://plain:80".to_string()),
            "HTTPS_PROXY" => Some("   ".to_string()),
            "https_proxy" => Some("http://secure:443".to_string()),
            _ => None,
        });
        assert_eq!(proxy.as_deref(), Some("http://secure:443"));
    }

    #[test]
    fn git_config_output_uses_first_non_empty_line() {
        assert_eq!(
            parse_proxy_config_output("\nhttp://from-git:3128\n"),
            Some("http://from-git:3128".to_string())
        );
        assert_eq!(parse_proxy_config_output(""), None);
    }
}
