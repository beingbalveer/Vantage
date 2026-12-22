//! Login-shell environment overlay for Git hooks.
//!
//! Git runs hooks itself, as child processes of the `git` command Vantage
//! spawns. GUI apps on macOS do not inherit the user's interactive shell
//! environment, so tools installed by Homebrew, mise, nvm, etc. can be missing
//! inside hooks. This module loads the exported variables from a login shell
//! once and hands them to Git processes as an overlay.
//!
//! Limitations: only exported environment variables are captured. Shell
//! functions, aliases and prompt setup are not available to hooks, and
//! loading runs the user's shell startup files once per session.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Environment variables that should never be copied from a login shell:
/// they are per-invocation or would confuse child shells.
const IGNORED_KEYS: &[&str] = &["_", "PWD", "OLDPWD", "SHLVL"];

/// Pick the shell to query: an explicit setting wins, then `$SHELL`, then a
/// sensible platform default.
pub fn resolve_shell(explicit: Option<&str>) -> String {
    explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            std::env::var("SHELL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".to_string()
            } else {
                "/bin/sh".to_string()
            }
        })
}

/// Parse `env -0` output (`NAME=value\0...`) into sorted key/value pairs.
///
/// Malformed entries (missing `=`, empty key, control characters in the key)
/// are skipped instead of failing the whole overlay.
pub fn parse_env_output(output: &str) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    for entry in output.split('\0') {
        if entry.is_empty() {
            continue;
        }
        let Some((key, value)) = entry.split_once('=') else {
            continue;
        };
        if key.is_empty()
            || key
                .chars()
                .any(|c| c.is_control() || c == '=' || c.is_whitespace())
            || IGNORED_KEYS.contains(&key)
        {
            continue;
        }
        vars.push((key.to_string(), value.to_string()));
    }
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    vars
}

/// Load exported environment variables from `shell -ilc 'env -0'`.
///
/// The child runs with stdin closed and its output is drained on helper
/// threads, so a chatty shell profile cannot deadlock the pipe buffer. On
/// timeout the shell is killed and an error is returned; callers should fall
/// back to the inherited environment.
pub fn load_login_shell_env(
    shell: &str,
    timeout: Duration,
) -> Result<Vec<(String, String)>, String> {
    let shell = shell.trim();
    if shell.is_empty() {
        return Err("No shell configured.".to_string());
    }

    let mut command = Command::new(shell);
    command
        .args(["-ilc", "env -0"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("Could not start shell '{shell}': {error}"))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Shell stdout was unavailable.".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Shell stderr was unavailable.".to_string())?;

    let stdout_reader = std::thread::spawn(move || read_all(stdout));
    let stderr_reader = std::thread::spawn(move || read_all(stderr));

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    // Detach the reader threads instead of joining them: a
                    // grandchild that inherited the pipes (for example a
                    // background process started by the shell profile) would
                    // keep them open and block the join past the timeout.
                    drop(stdout_reader);
                    drop(stderr_reader);
                    return Err(format!(
                        "Shell '{shell}' did not finish within {}s.",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Could not wait for shell '{shell}': {error}"));
            }
        }
    };

    let stdout_bytes = stdout_reader.join().unwrap_or_default();
    let stderr_bytes = stderr_reader.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes);
    let stderr = String::from_utf8_lossy(&stderr_bytes);

    let vars = parse_env_output(&stdout);
    if !status.success() && vars.is_empty() {
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!("Shell '{shell}' exited with {status} without printing an environment.")
        } else {
            format!("Shell '{shell}' failed: {detail}")
        });
    }
    if vars.is_empty() {
        return Err(format!(
            "Shell '{shell}' did not print any environment variables."
        ));
    }
    Ok(vars)
}

fn read_all(mut pipe: impl Read) -> Vec<u8> {
    let mut bytes = Vec::new();
    let _ = pipe.read_to_end(&mut bytes);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nul_separated_entries_and_sorts() {
        let raw = "ZED=last\0ALPHA=first\0PATH=/usr/bin:/bin\0";
        let vars = parse_env_output(raw);
        assert_eq!(
            vars,
            vec![
                ("ALPHA".to_string(), "first".to_string()),
                ("PATH".to_string(), "/usr/bin:/bin".to_string()),
                ("ZED".to_string(), "last".to_string()),
            ]
        );
    }

    #[test]
    fn values_may_contain_equals_and_spaces() {
        let raw = "TOKEN=a=b=c\0GREETING=hello world\0";
        let vars = parse_env_output(raw);
        assert_eq!(
            vars,
            vec![
                ("GREETING".to_string(), "hello world".to_string()),
                ("TOKEN".to_string(), "a=b=c".to_string()),
            ]
        );
    }

    #[test]
    fn skips_malformed_entries_and_invocation_variables() {
        let raw = "NO_EQUALS\0=empty-key\0BAD KEY=value\0PWD=/tmp\0SHLVL=3\0GOOD=1\0";
        let vars = parse_env_output(raw);
        assert_eq!(vars, vec![("GOOD".to_string(), "1".to_string())]);
    }

    #[test]
    fn explicit_shell_wins_and_blank_falls_back() {
        assert_eq!(resolve_shell(Some("/bin/bash")), "/bin/bash");
        assert_eq!(resolve_shell(Some("   ")), resolve_shell(None));
    }

    #[cfg(unix)]
    #[test]
    fn loads_variables_from_a_shell() {
        let vars = load_login_shell_env("/bin/sh", Duration::from_secs(5))
            .expect("sh should be able to print its environment");
        assert!(
            vars.iter().any(|(key, _)| key == "PATH"),
            "expected PATH in the loaded overlay"
        );
    }

    #[cfg(unix)]
    #[test]
    fn missing_shell_is_an_error_not_a_panic() {
        let result = load_login_shell_env(
            "/nonexistent/vantage-test-shell",
            Duration::from_millis(200),
        );
        assert!(result.is_err());
    }

    #[cfg(unix)]
    #[test]
    fn timeout_returns_even_when_a_grandchild_keeps_the_pipes_open() {
        use std::os::unix::fs::PermissionsExt;

        let script = std::env::temp_dir().join(format!(
            "vantage-slow-shell-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&script, "#!/bin/sh\nsleep 3 &\nwait\n").unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let started = Instant::now();
        let result = load_login_shell_env(script.to_str().unwrap(), Duration::from_millis(150));
        let elapsed = started.elapsed();
        let _ = std::fs::remove_file(&script);

        assert!(result.is_err(), "a hanging shell must time out");
        assert!(
            elapsed < Duration::from_millis(1500),
            "timeout must not wait for grandchildren holding the pipes: {elapsed:?}"
        );
    }
}
