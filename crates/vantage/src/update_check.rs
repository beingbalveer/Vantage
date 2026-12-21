//! Update checks against the project's GitHub Releases feed.
//!
//! Vantage has no HTTP client dependency. Like avatars and external links, it
//! drives `curl`, which is already on the machine, with a short timeout. The
//! JSON feed (`releases/latest`) is preferred; if GitHub's API is unavailable
//! or rate-limited, the public `releases/latest` redirect is followed and the
//! tag is read from its effective URL. Downloading or installing an update is
//! deliberately out of scope: the app links to the release page in the browser.

use std::cmp::Ordering;
use std::fmt;
use std::process::Command;

/// GitHub REST endpoint for the newest published, non-prerelease release.
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/beingbalveer/Vantage/releases/latest";
/// Public page whose redirect points at the newest release tag.
pub const RELEASES_LATEST_URL: &str = "https://github.com/beingbalveer/Vantage/releases/latest";
/// Release list used when the feed omits a usable URL.
pub const RELEASES_PAGE_URL: &str = "https://github.com/beingbalveer/Vantage/releases";
/// Give up on a slow network rather than leaving a check running.
const FETCH_TIMEOUT_SECONDS: &str = "10";

/// A semantic version, with a leading `v` accepted for Git tags.
///
/// Build metadata is ignored for ordering, as SemVer requires. Pre-release
/// identifiers are stored so `0.7.0-rc.1` is older than `0.7.0`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre_release: Vec<String>,
}

impl SemVer {
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let trimmed = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = match trimmed.split_once('+') {
            Some((left, build)) => {
                if !build.split('.').all(valid_identifier) {
                    return None;
                }
                left
            }
            None => trimmed,
        };
        let (core, pre) = without_build
            .split_once('-')
            .map_or((without_build, None), |(core, pre)| (core, Some(pre)));

        let mut parts = core.split('.');
        let major = parse_number(parts.next()?)?;
        let minor = parse_number(parts.next()?)?;
        let patch = parse_number(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }

        let pre_release = match pre {
            Some(pre) => {
                if pre.is_empty() {
                    return None;
                }
                pre.split('.')
                    .map(|identifier| {
                        if !valid_identifier(identifier) {
                            return None;
                        }
                        let numeric = identifier.chars().all(|c| c.is_ascii_digit());
                        if numeric && identifier.len() > 1 && identifier.starts_with('0') {
                            return None;
                        }
                        Some(identifier.to_string())
                    })
                    .collect::<Option<Vec<_>>>()?
            }
            None => Vec::new(),
        };

        Some(Self {
            major,
            minor,
            patch,
            pre_release,
        })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre_release.is_empty()
    }
}

fn valid_identifier(identifier: &str) -> bool {
    !identifier.is_empty()
        && identifier
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn parse_number(part: &str) -> Option<u64> {
    if part.is_empty()
        || !part.chars().all(|c| c.is_ascii_digit())
        || (part.len() > 1 && part.starts_with('0'))
    {
        return None;
    }
    part.parse().ok()
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre_release.is_empty() {
            write!(f, "-{}", self.pre_release.join("."))?;
        }
        Ok(())
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.is_prerelease(), other.is_prerelease()) {
                (false, false) => Ordering::Equal,
                (false, true) => Ordering::Greater,
                (true, false) => Ordering::Less,
                (true, true) => compare_prerelease(&self.pre_release, &other.pre_release),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(left: &[String], right: &[String]) -> Ordering {
    for (a, b) in left.iter().zip(right) {
        let a_numeric = a.chars().all(|c| c.is_ascii_digit());
        let b_numeric = b.chars().all(|c| c.is_ascii_digit());
        let ordering = match (a_numeric, b_numeric) {
            (true, true) => {
                // Numeric identifiers can be arbitrarily long; compare by value.
                let a_value = a.parse::<u64>().ok();
                let b_value = b.parse::<u64>().ok();
                match (a_value, b_value) {
                    (Some(a), Some(b)) => a.cmp(&b),
                    _ => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
                }
            }
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (false, false) => a.cmp(b),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    left.len().cmp(&right.len())
}

/// One release from the GitHub Releases feed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: SemVer,
    pub tag: String,
    pub name: Option<String>,
    pub notes: String,
    pub html_url: String,
}

#[derive(serde::Deserialize)]
struct ReleaseJson {
    tag_name: Option<String>,
    name: Option<String>,
    body: Option<String>,
    html_url: Option<String>,
    draft: Option<bool>,
}

/// Parse a GitHub `releases/latest` response into the fields the UI needs.
pub fn parse_release_json(text: &str) -> Result<ReleaseInfo, String> {
    let raw: ReleaseJson =
        serde_json::from_str(text).map_err(|error| format!("invalid release feed: {error}"))?;
    if raw.draft.unwrap_or(false) {
        return Err("release feed returned a draft".to_string());
    }
    let tag = raw
        .tag_name
        .map(|tag| tag.trim().to_string())
        .filter(|tag| !tag.is_empty())
        .ok_or_else(|| "release feed is missing tag_name".to_string())?;
    let version = SemVer::parse(&tag)
        .ok_or_else(|| format!("release tag {tag:?} is not a semantic version"))?;
    let html_url = raw
        .html_url
        .map(|url| url.trim().to_string())
        .filter(|url| url.starts_with("https://"))
        .unwrap_or_else(|| RELEASES_PAGE_URL.to_string());
    let name = raw
        .name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty());
    let notes = raw.body.unwrap_or_default().trim().to_string();

    Ok(ReleaseInfo {
        version,
        tag,
        name,
        notes,
        html_url,
    })
}

/// Extract a tag from a `.../releases/tag/vX.Y.Z` URL (query and fragment
/// included, since `curl --write-out %{url_effective}` may keep them).
pub fn tag_from_release_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let (_, tag) = path.split_once("/releases/tag/")?;
    let tag = tag.trim_matches('/');
    if tag.is_empty() || tag.contains('/') {
        return None;
    }
    Some(tag.to_string())
}

/// Build a release result from the effective URL of a `releases/latest`
/// redirect. The redirect has no release notes, so those stay empty.
pub fn parse_redirect_feed(effective_url: &str) -> Result<ReleaseInfo, String> {
    let clean_url = effective_url
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .to_string();
    let tag = tag_from_release_url(&clean_url)
        .ok_or_else(|| "release redirect did not land on a tag".to_string())?;
    let version = SemVer::parse(&tag)
        .ok_or_else(|| format!("release tag {tag:?} is not a semantic version"))?;
    let html_url = if clean_url.starts_with("https://") {
        clean_url
    } else {
        RELEASES_PAGE_URL.to_string()
    };
    Ok(ReleaseInfo {
        version,
        tag,
        name: None,
        notes: String::new(),
        html_url,
    })
}

/// What comparing the installed version with the newest release found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate {
        current: SemVer,
        latest: ReleaseInfo,
    },
    Available {
        current: SemVer,
        release: ReleaseInfo,
    },
}

impl UpdateOutcome {
    pub fn evaluate(current_version: &str, release: ReleaseInfo) -> Result<Self, String> {
        let current = SemVer::parse(current_version).ok_or_else(|| {
            format!("current version {current_version:?} is not a semantic version")
        })?;
        if release.version > current {
            Ok(Self::Available { current, release })
        } else {
            Ok(Self::UpToDate {
                current,
                latest: release,
            })
        }
    }
}

/// State of the most recent update check, rendered in Settings → About.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        latest_version: String,
    },
    Available(ReleaseInfo),
    Failed(String),
}

/// Fetch the newest release and compare it with `current_version`.
pub fn check_for_update(current_version: &str) -> Result<UpdateOutcome, String> {
    let release = fetch_latest_release()?;
    UpdateOutcome::evaluate(current_version, release)
}

/// Query the API feed first, then fall back to the public release redirect.
pub fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    match curl_release_json() {
        Ok(body) => parse_release_json(&body),
        Err(api_error) => match curl_latest_redirect() {
            Ok(url) => parse_redirect_feed(&url),
            Err(redirect_error) => Err(format!("{api_error}; {redirect_error}")),
        },
    }
}

fn curl_release_json() -> Result<String, String> {
    let output = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--location",
            "--fail",
            "--max-time",
            FETCH_TIMEOUT_SECONDS,
            "--header",
            "Accept: application/vnd.github+json",
            "--header",
            "User-Agent: Vantage",
            RELEASES_API_URL,
        ])
        .output()
        .map_err(|error| format!("curl is unavailable: {error}"))?;
    if !output.status.success() {
        return Err(curl_failure(&output));
    }
    String::from_utf8(output.stdout).map_err(|_| "release feed was not UTF-8".to_string())
}

fn curl_latest_redirect() -> Result<String, String> {
    let output = Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--location",
            "--fail",
            "--max-time",
            FETCH_TIMEOUT_SECONDS,
            "--output",
            "/dev/null",
            "--write-out",
            "%{url_effective}",
            RELEASES_LATEST_URL,
        ])
        .output()
        .map_err(|error| format!("curl is unavailable: {error}"))?;
    if !output.status.success() {
        return Err(curl_failure(&output));
    }
    String::from_utf8(output.stdout)
        .map(|url| url.trim().to_string())
        .map_err(|_| "release redirect URL was not UTF-8".to_string())
}

fn curl_failure(output: &std::process::Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if !stderr.is_empty() {
        return stderr.to_string();
    }
    match output.status.code() {
        Some(code) => format!("curl exited with status {code}"),
        None => "curl was terminated".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RELEASE: &str = r###"{
        "tag_name": "v0.7.0",
        "name": "Vantage 0.7.0",
        "body": "## Features\n\n- Check for updates from Settings\n- Release notes in the update dialog",
        "html_url": "https://github.com/beingbalveer/Vantage/releases/tag/v0.7.0",
        "draft": false,
        "prerelease": false
    }"###;

    #[test]
    fn semver_orders_core_versions_and_accepts_a_tag_prefix() {
        let parse = |value| SemVer::parse(value).expect("valid semver");
        assert!(parse("v0.7.0") > parse("0.6.0"));
        assert!(parse("0.10.0") > parse("0.9.9"));
        assert!(parse("1.0.0") > parse("0.99.99"));
        assert_eq!(parse("v1.2.3"), parse("1.2.3"));
        assert_eq!(parse("1.2.3+build.9"), parse("1.2.3"));
        assert_eq!(parse("1.2.3-rc.1+build.9"), parse("1.2.3-rc.1"));
        assert_eq!(parse("1.2.3+001"), parse("1.2.3"));
    }

    #[test]
    fn semver_rejects_malformed_versions() {
        for invalid in [
            "",
            "v",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1..2",
            "01.2.3",
            "1.02.3",
            "1.2.3-",
            "1.2.3-01",
            "1.2.3-alpha.01",
            "1.2.3+",
            "1.2.3+bad!",
            "1.2.3+a..b",
            "1.2.3+a+b",
        ] {
            assert!(
                SemVer::parse(invalid).is_none(),
                "{invalid:?} must not parse as semver"
            );
        }
    }

    #[test]
    fn prerelease_is_older_than_the_matching_release() {
        let parse = |value| SemVer::parse(value).expect("valid semver");
        assert!(parse("0.7.0-rc.1") < parse("0.7.0"));
        assert!(parse("0.7.0-alpha") < parse("0.7.0-beta"));
        assert!(parse("0.7.0-alpha.2") < parse("0.7.0-alpha.10"));
        assert!(parse("0.6.0") < parse("0.7.0-rc.1"));
    }

    #[test]
    fn release_json_parses_version_notes_and_url() {
        let release = parse_release_json(SAMPLE_RELEASE).expect("sample release parses");
        assert_eq!(release.version, SemVer::parse("0.7.0").unwrap());
        assert_eq!(release.tag, "v0.7.0");
        assert_eq!(release.name.as_deref(), Some("Vantage 0.7.0"));
        assert!(release.notes.contains("Release notes in the update dialog"));
        assert_eq!(
            release.html_url,
            "https://github.com/beingbalveer/Vantage/releases/tag/v0.7.0"
        );
    }

    #[test]
    fn release_json_tolerates_missing_optional_fields() {
        let release = parse_release_json(r#"{"tag_name":"0.8.0"}"#).expect("minimal feed");
        assert_eq!(release.version.to_string(), "0.8.0");
        assert!(release.name.is_none());
        assert!(release.notes.is_empty());
        assert_eq!(release.html_url, RELEASES_PAGE_URL);
    }

    #[test]
    fn release_json_rejects_drafts_and_bad_tags() {
        assert!(parse_release_json(r#"{"tag_name":"v0.7.0","draft":true}"#).is_err());
        assert!(parse_release_json(r#"{"tag_name":"nightly"}"#).is_err());
        assert!(parse_release_json(r#"{"body":"no tag"}"#).is_err());
        assert!(parse_release_json("not json").is_err());
    }

    #[test]
    fn release_redirect_url_names_the_tag() {
        assert_eq!(
            tag_from_release_url("https://github.com/beingbalveer/Vantage/releases/tag/v0.7.0")
                .as_deref(),
            Some("v0.7.0")
        );
        assert_eq!(
            tag_from_release_url(
                "https://github.com/beingbalveer/Vantage/releases/tag/v0.7.0?utm=1#notes"
            )
            .as_deref(),
            Some("v0.7.0")
        );
        assert_eq!(
            tag_from_release_url("https://github.com/beingbalveer/Vantage/releases/latest"),
            None
        );
    }

    #[test]
    fn redirect_feed_builds_a_release_without_notes() {
        let release =
            parse_redirect_feed("https://github.com/beingbalveer/Vantage/releases/tag/v0.7.0")
                .expect("redirect parses");
        assert_eq!(release.tag, "v0.7.0");
        assert_eq!(release.version.to_string(), "0.7.0");
        assert!(release.notes.is_empty());
        assert_eq!(
            release.html_url,
            "https://github.com/beingbalveer/Vantage/releases/tag/v0.7.0"
        );
        assert!(parse_redirect_feed("https://github.com/beingbalveer/Vantage/releases").is_err());
    }

    #[test]
    fn newer_release_is_available_and_equal_or_older_is_up_to_date() {
        let release = |version: &str| ReleaseInfo {
            version: SemVer::parse(version).unwrap(),
            tag: format!("v{version}"),
            name: None,
            notes: String::new(),
            html_url: RELEASES_PAGE_URL.to_string(),
        };

        let available = UpdateOutcome::evaluate("0.6.0", release("0.7.0")).unwrap();
        assert!(matches!(available, UpdateOutcome::Available { .. }));

        assert!(matches!(
            UpdateOutcome::evaluate("0.7.0", release("0.7.0")).unwrap(),
            UpdateOutcome::UpToDate { .. }
        ));
        assert!(matches!(
            UpdateOutcome::evaluate("0.8.0", release("0.7.0")).unwrap(),
            UpdateOutcome::UpToDate { .. }
        ));
        assert!(UpdateOutcome::evaluate("nightly", release("0.7.0")).is_err());
    }
}
