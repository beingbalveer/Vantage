//! Update checks against the project's GitHub Releases feed.
//!
//! Vantage has no HTTP client dependency. Like avatars and external links, it
//! drives `curl`, which is already on the machine, with a short timeout. The
//! release list is scanned for non-draft releases that carry a signed
//! `latest.json` asset (prereleases included) and the highest SemVer newer than
//! the installed app wins. If no release has a manifest, or the API is
//! unavailable, the older `releases/latest` feed and public redirect are tried
//! for compatibility. Installing the verified archive lives in [`crate::updater`].

use std::cmp::Ordering;
use std::fmt;
use std::path::PathBuf;

use crate::updater::{
    fetch_effective_url, fetch_github_text, is_safe_release_page_url, validate_manifest_asset_url,
    UpdateManifest, MANIFEST_ASSET_NAME, UPDATE_PUBLIC_KEY_BASE64,
};

/// GitHub REST endpoint for the newest published, non-prerelease release.
pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/beingbalveer/Vantage/releases/latest";
/// Recent releases, including prereleases, used to find the newest asset that
/// carries a `latest.json` manifest.
pub const RELEASES_LIST_API_URL: &str =
    "https://api.github.com/repos/beingbalveer/Vantage/releases?per_page=20";
/// Public page whose redirect points at the newest release tag.
pub const RELEASES_LATEST_URL: &str = "https://github.com/beingbalveer/Vantage/releases/latest";
/// Release list used when the feed omits a usable URL.
pub const RELEASES_PAGE_URL: &str = "https://github.com/beingbalveer/Vantage/releases";
/// Give up on a slow network rather than leaving a check running.
const FETCH_TIMEOUT_SECONDS: &str = "10";
/// Manifest assets are small, but leave room for a slow connection.
const MANIFEST_TIMEOUT_SECONDS: &str = "20";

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
    /// Signed update manifest, when the release carries a `latest.json` asset
    /// that passed verification. `None` keeps the release-page-only fallback.
    pub update: Option<UpdateManifest>,
}

/// One release plus the download URL of its `latest.json` asset, before the
/// manifest itself has been fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseCandidate {
    pub release: ReleaseInfo,
    pub manifest_url: Option<String>,
}

#[derive(serde::Deserialize)]
struct ReleaseAssetJson {
    name: Option<String>,
    browser_download_url: Option<String>,
}

#[derive(serde::Deserialize)]
struct ReleaseJson {
    tag_name: Option<String>,
    name: Option<String>,
    body: Option<String>,
    html_url: Option<String>,
    draft: Option<bool>,
    #[allow(dead_code)]
    prerelease: Option<bool>,
    assets: Option<Vec<ReleaseAssetJson>>,
}

fn release_from_json(raw: ReleaseJson) -> Result<ReleaseCandidate, String> {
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
        .filter(|url| is_safe_release_page_url(url))
        .unwrap_or_else(|| RELEASES_PAGE_URL.to_string());
    let name = raw
        .name
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty());
    let notes = raw.body.unwrap_or_default().trim().to_string();
    let manifest_url = raw
        .assets
        .as_deref()
        .and_then(|assets| {
            assets
                .iter()
                .find(|asset| asset.name.as_deref().map(str::trim) == Some(MANIFEST_ASSET_NAME))
        })
        .and_then(|asset| asset.browser_download_url.as_deref())
        .map(str::trim)
        .filter(|url| validate_manifest_asset_url(url, &tag).is_ok())
        .map(str::to_string);

    Ok(ReleaseCandidate {
        release: ReleaseInfo {
            version,
            tag,
            name,
            notes,
            html_url,
            update: None,
        },
        manifest_url,
    })
}

/// Parse a GitHub `releases/latest` response into the fields the UI needs.
pub fn parse_release_json(text: &str) -> Result<ReleaseInfo, String> {
    let raw: ReleaseJson =
        serde_json::from_str(text).map_err(|error| format!("invalid release feed: {error}"))?;
    release_from_json(raw).map(|candidate| candidate.release)
}

/// Parse a GitHub `releases?per_page=20` response. Draft releases and entries
/// with unusable tags are skipped; prereleases are kept.
pub fn parse_releases_json(text: &str) -> Result<Vec<ReleaseCandidate>, String> {
    let values: Vec<serde_json::Value> =
        serde_json::from_str(text).map_err(|error| format!("invalid release list: {error}"))?;
    let mut candidates = Vec::new();
    for value in values {
        let Ok(raw) = serde_json::from_value::<ReleaseJson>(value) else {
            continue;
        };
        if raw.draft.unwrap_or(false) {
            continue;
        }
        if let Ok(candidate) = release_from_json(raw) {
            candidates.push(candidate);
        }
    }
    Ok(candidates)
}

/// Pick the highest-SemVer non-draft release that has a `latest.json` asset.
/// Prereleases are eligible; releases without a manifest are skipped.
pub fn newest_manifest_candidate(candidates: &[ReleaseCandidate]) -> Option<&ReleaseCandidate> {
    candidates
        .iter()
        .filter(|candidate| candidate.manifest_url.is_some())
        .max_by(|left, right| left.release.version.cmp(&right.release.version))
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
    if !is_safe_release_page_url(&clean_url) {
        return Err("release redirect did not land on a Vantage release page".to_string());
    }
    let tag = tag_from_release_url(&clean_url)
        .ok_or_else(|| "release redirect did not land on a tag".to_string())?;
    let version = SemVer::parse(&tag)
        .ok_or_else(|| format!("release tag {tag:?} is not a semantic version"))?;
    Ok(ReleaseInfo {
        version,
        tag,
        name: None,
        notes: String::new(),
        html_url: clean_url,
        update: None,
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

/// State of the most recent update check and any in-app install, rendered in
/// Settings → About, the update dialog and the header icon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        latest_version: String,
    },
    Available(ReleaseInfo),
    Downloading(ReleaseInfo),
    Verifying(ReleaseInfo),
    Installing(ReleaseInfo),
    ReadyToRestart {
        release: ReleaseInfo,
        app_path: PathBuf,
    },
    InstallFailed {
        release: ReleaseInfo,
        error: String,
    },
    Failed(String),
}

impl UpdateState {
    /// The release an available or in-progress/failed install belongs to.
    pub fn release(&self) -> Option<&ReleaseInfo> {
        match self {
            Self::Available(release)
            | Self::Downloading(release)
            | Self::Verifying(release)
            | Self::Installing(release)
            | Self::ReadyToRestart { release, .. }
            | Self::InstallFailed { release, .. } => Some(release),
            Self::Idle | Self::Checking | Self::UpToDate { .. } | Self::Failed(_) => None,
        }
    }

    /// Hover/accessible label for the header's update icon. `None` hides it.
    pub fn update_tooltip(&self) -> Option<String> {
        match self {
            Self::Available(release) => Some(format!("Update available: v{}", release.version)),
            Self::Downloading(release) => Some(format!("Downloading update v{}…", release.version)),
            Self::Verifying(release) => Some(format!("Verifying update v{}…", release.version)),
            Self::Installing(release) => Some(format!("Installing update v{}…", release.version)),
            Self::ReadyToRestart { release, .. } => Some(format!(
                "Update v{} ready — restart to finish",
                release.version
            )),
            Self::InstallFailed { release, .. } => Some(format!(
                "Update v{} failed — click to retry",
                release.version
            )),
            Self::Idle | Self::Checking | Self::UpToDate { .. } | Self::Failed(_) => None,
        }
    }

    /// Whether a background install step is running, so a new check must not
    /// overwrite the progress state.
    pub fn is_installing(&self) -> bool {
        matches!(
            self,
            Self::Downloading(_) | Self::Verifying(_) | Self::Installing(_)
        )
    }
}

/// Fetch the newest release and compare it with `current_version`.
///
/// The release list is queried first so prereleases with a `latest.json`
/// manifest can be offered with in-app installation. Falls back to the older
/// `releases/latest` feed and public redirect when the list has no manifest
/// release or is unreachable.
pub fn check_for_update(current_version: &str) -> Result<UpdateOutcome, String> {
    let list_error = match curl_releases_json() {
        Ok(body) => match parse_releases_json(&body) {
            Ok(candidates) => match resolve_candidates(
                current_version,
                &candidates,
                UPDATE_PUBLIC_KEY_BASE64,
                curl_manifest_text,
            ) {
                Ok(Some(outcome)) => return Ok(outcome),
                Ok(None) => None,
                Err(error) => return Err(error),
            },
            Err(error) => Some(error),
        },
        Err(error) => Some(error),
    };
    match fetch_latest_release() {
        Ok(release) => UpdateOutcome::evaluate(current_version, release),
        Err(fallback_error) => Err(match list_error {
            Some(list_error) => format!("{list_error}; {fallback_error}"),
            None => fallback_error,
        }),
    }
}

fn resolve_candidates(
    current_version: &str,
    candidates: &[ReleaseCandidate],
    public_key_base64: &str,
    mut fetch_manifest: impl FnMut(&str) -> Result<String, String>,
) -> Result<Option<UpdateOutcome>, String> {
    let current = SemVer::parse(current_version)
        .ok_or_else(|| format!("current version {current_version:?} is not a semantic version"))?;
    let Some(candidate) = newest_manifest_candidate(candidates) else {
        return Ok(None);
    };
    if candidate.release.version <= current {
        return Ok(Some(UpdateOutcome::UpToDate {
            current,
            latest: candidate.release.clone(),
        }));
    }
    let manifest_url = candidate
        .manifest_url
        .as_deref()
        .ok_or_else(|| "selected release is missing its update manifest".to_string())?;
    validate_manifest_asset_url(manifest_url, &candidate.release.tag)?;
    let body = fetch_manifest(manifest_url)?;
    let manifest = UpdateManifest::parse(&body)?;
    crate::updater::verify_manifest_signature(&manifest, public_key_base64)?;
    if manifest.version != candidate.release.version {
        return Err(format!(
            "update manifest version {} does not match release {}",
            manifest.version, candidate.release.version
        ));
    }
    let mut release = candidate.release.clone();
    release.update = Some(manifest);
    Ok(Some(UpdateOutcome::Available { current, release }))
}

/// Resolve a release-list response into an update outcome without touching the
/// network. The manifest fetcher is injected so tests can exercise manifest
/// parsing and verification with a throwaway key.
#[cfg(test)]
pub fn resolve_update_from_release_list_with_key(
    current_version: &str,
    releases_json: &str,
    public_key_base64: &str,
    fetch_manifest: impl FnMut(&str) -> Result<String, String>,
) -> Result<Option<UpdateOutcome>, String> {
    let candidates = parse_releases_json(releases_json)?;
    resolve_candidates(
        current_version,
        &candidates,
        public_key_base64,
        fetch_manifest,
    )
}

/// Query the release list, then fall back to `releases/latest` and the public
/// release redirect.
pub fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    match curl_release_json() {
        Ok(body) => parse_release_json(&body),
        Err(api_error) => match curl_latest_redirect() {
            Ok(url) => parse_redirect_feed(&url),
            Err(redirect_error) => Err(format!("{api_error}; {redirect_error}")),
        },
    }
}

fn curl_releases_json() -> Result<String, String> {
    fetch_github_text(
        RELEASES_LIST_API_URL,
        FETCH_TIMEOUT_SECONDS,
        "application/vnd.github+json",
    )
    .map_err(|error| format!("release list: {error}"))
}

fn curl_manifest_text(url: &str) -> Result<String, String> {
    fetch_github_text(url, MANIFEST_TIMEOUT_SECONDS, "application/octet-stream")
        .map_err(|error| format!("update manifest: {error}"))
}

fn curl_release_json() -> Result<String, String> {
    fetch_github_text(
        RELEASES_API_URL,
        FETCH_TIMEOUT_SECONDS,
        "application/vnd.github+json",
    )
    .map_err(|error| format!("release feed: {error}"))
}

fn curl_latest_redirect() -> Result<String, String> {
    fetch_effective_url(RELEASES_LATEST_URL, FETCH_TIMEOUT_SECONDS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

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
            update: None,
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

    fn release_list_json(entries: &[serde_json::Value]) -> String {
        serde_json::Value::Array(entries.to_vec()).to_string()
    }

    fn release_entry(
        version: &str,
        draft: bool,
        prerelease: bool,
        assets: &[&str],
    ) -> serde_json::Value {
        let tag = format!("v{version}");
        serde_json::json!({
            "tag_name": tag,
            "name": format!("Vantage {version}"),
            "body": format!("Notes for {version}"),
            "html_url": format!("https://github.com/beingbalveer/Vantage/releases/tag/{tag}"),
            "draft": draft,
            "prerelease": prerelease,
            "assets": assets.iter().map(|name| serde_json::json!({
                "name": name,
                "browser_download_url": format!("https://github.com/beingbalveer/Vantage/releases/download/{tag}/{name}"),
            })).collect::<Vec<_>>(),
        })
    }

    #[test]
    fn release_list_parses_assets_and_skips_drafts() {
        let body = release_list_json(&[
            release_entry("0.8.0", true, false, &["latest.json"]),
            release_entry(
                "0.7.1",
                false,
                true,
                &["Vantage_0.7.1_universal.app.zip", "latest.json"],
            ),
            release_entry("0.7.0", false, false, &["Vantage_0.7.0_universal.app.zip"]),
            serde_json::json!({ "tag_name": "nightly" }),
            serde_json::json!({ "tag_name": "v0.9.0", "draft": false, "assets": [] }),
        ]);
        let candidates = parse_releases_json(&body).expect("release list parses");
        assert_eq!(
            candidates.len(),
            3,
            "draft, invalid tag and malformed entries are skipped"
        );
        assert_eq!(candidates[0].release.version.to_string(), "0.7.1");
        assert!(candidates[0].manifest_url.is_some());
        assert!(candidates[0].release.update.is_none());
        assert_eq!(candidates[1].release.version.to_string(), "0.7.0");
        assert!(candidates[1].manifest_url.is_none());
        assert_eq!(candidates[2].release.version.to_string(), "0.9.0");
        assert!(candidates[2].manifest_url.is_none());
        assert!(parse_releases_json("not json").is_err());
    }

    #[test]
    fn newest_manifest_candidate_allows_prereleases_and_ignores_missing_manifests() {
        let body = release_list_json(&[
            release_entry("0.8.0", false, false, &["Vantage_0.8.0_universal.app.zip"]),
            release_entry("0.8.0-rc.1", false, true, &["latest.json"]),
            release_entry("0.7.5", false, false, &["latest.json"]),
            release_entry("0.9.0", true, false, &["latest.json"]),
        ]);
        let candidates = parse_releases_json(&body).expect("release list parses");
        let newest = newest_manifest_candidate(&candidates).expect("a manifest release");
        assert_eq!(newest.release.version.to_string(), "0.8.0-rc.1");
        assert!(newest
            .manifest_url
            .as_deref()
            .unwrap()
            .ends_with("/latest.json"));

        let no_manifests = release_list_json(&[release_entry(
            "0.8.0",
            false,
            false,
            &["Vantage_0.8.0_universal.app.zip"],
        )]);
        let candidates = parse_releases_json(&no_manifests).unwrap();
        assert!(newest_manifest_candidate(&candidates).is_none());
    }

    fn signed_manifest_json(version: &str, signing_key: &ed25519_dalek::SigningKey) -> String {
        let download_url = format!(
            "https://github.com/beingbalveer/Vantage/releases/download/v{version}/Vantage_{version}_universal.app.zip"
        );
        let sha256 = "a".repeat(64);
        let payload = crate::updater::manifest_payload(version, &download_url, &sha256);
        use ed25519_dalek::Signer as _;
        let signature = signing_key.sign(payload.as_bytes());
        serde_json::json!({
            "version": version,
            "pub_date": "2026-12-23T00:00:00Z",
            "download_url": download_url,
            "sha256": sha256,
            "signature": base64::engine::general_purpose::STANDARD.encode(signature.to_bytes()),
        })
        .to_string()
    }

    fn test_signing_key() -> (ed25519_dalek::SigningKey, String) {
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&[9u8; 32]);
        let public_key = base64::engine::general_purpose::STANDARD
            .encode(signing_key.verifying_key().to_bytes());
        (signing_key, public_key)
    }

    #[test]
    fn release_list_resolution_verifies_the_manifest_and_prefers_the_highest_version() {
        let (signing_key, public_key) = test_signing_key();
        let manifest = signed_manifest_json("0.8.0-rc.1", &signing_key);
        let body = release_list_json(&[
            release_entry("0.7.5", false, false, &["latest.json"]),
            release_entry("0.8.0-rc.1", false, true, &["latest.json"]),
            release_entry("0.8.0", false, false, &["Vantage_0.8.0_universal.app.zip"]),
        ]);
        let mut fetched = None;
        let outcome =
            resolve_update_from_release_list_with_key("0.7.0", &body, &public_key, |url| {
                fetched = Some(url.to_string());
                Ok(manifest.clone())
            })
            .expect("resolution succeeds")
            .expect("an update is available");
        assert!(fetched.unwrap().ends_with("/v0.8.0-rc.1/latest.json"));
        match outcome {
            UpdateOutcome::Available { release, .. } => {
                assert_eq!(release.version.to_string(), "0.8.0-rc.1");
                assert_eq!(
                    release
                        .update
                        .as_ref()
                        .map(|update| update.version.to_string()),
                    Some("0.8.0-rc.1".to_string())
                );
            }
            other => panic!("expected Available, got {other:?}"),
        }
    }

    #[test]
    fn release_list_resolution_reports_up_to_date_and_rejects_bad_manifests() {
        let (signing_key, public_key) = test_signing_key();
        let manifest = signed_manifest_json("0.7.1", &signing_key);
        let body = release_list_json(&[release_entry("0.7.1", false, false, &["latest.json"])]);

        let up_to_date =
            resolve_update_from_release_list_with_key("0.7.1", &body, &public_key, |_| {
                panic!("manifest must not be fetched when already up to date")
            })
            .expect("resolution succeeds")
            .expect("up to date outcome");
        assert!(matches!(up_to_date, UpdateOutcome::UpToDate { .. }));

        let mismatched_release =
            release_list_json(&[release_entry("0.7.2", false, false, &["latest.json"])]);
        let error = resolve_update_from_release_list_with_key(
            "0.7.0",
            &mismatched_release,
            &public_key,
            |_| Ok(manifest.clone()),
        )
        .expect_err("manifest version must match the release tag");
        assert!(error.contains("does not match release"), "{error}");

        let wrong_key = base64::engine::general_purpose::STANDARD.encode(
            ed25519_dalek::SigningKey::from_bytes(&[11u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let error = resolve_update_from_release_list_with_key("0.7.0", &body, &wrong_key, |_| {
            Ok(manifest.clone())
        })
        .expect_err("wrong key must fail");
        assert!(error.contains("signature"), "{error}");
    }

    #[test]
    fn resolution_without_manifest_releases_returns_none_for_compat_fallback() {
        let body = release_list_json(&[release_entry(
            "0.9.0",
            false,
            false,
            &["Vantage_0.9.0_universal.app.zip"],
        )]);
        let outcome = resolve_update_from_release_list_with_key(
            "0.7.0",
            &body,
            UPDATE_PUBLIC_KEY_BASE64,
            |_| panic!("no manifest URL to fetch"),
        )
        .expect("resolution succeeds");
        assert!(outcome.is_none());
    }

    #[test]
    fn release_assets_with_non_github_urls_are_ignored_and_bad_pages_fall_back() {
        let body = release_list_json(&[
            serde_json::json!({
                "tag_name": "v0.8.0",
                "html_url": "https://evil.example/beingbalveer/Vantage/releases/tag/v0.8.0",
                "draft": false,
                "assets": [{
                    "name": "latest.json",
                    "browser_download_url": "https://evil.example/beingbalveer/Vantage/releases/download/v0.8.0/latest.json",
                }],
            }),
            serde_json::json!({
                "tag_name": "v0.7.9",
                "html_url": "https://github.com/attacker/Vantage/releases/tag/v0.7.9",
                "draft": false,
                "assets": [{
                    "name": "latest.json",
                    "browser_download_url": "https://github.com/attacker/Vantage/releases/download/v0.7.9/latest.json",
                }],
            }),
        ]);
        let candidates = parse_releases_json(&body).expect("release list parses");
        assert_eq!(candidates.len(), 2);
        assert!(candidates[0].manifest_url.is_none());
        assert_eq!(candidates[0].release.html_url, RELEASES_PAGE_URL);
        assert!(candidates[1].manifest_url.is_none());
        assert_eq!(candidates[1].release.html_url, RELEASES_PAGE_URL);
        assert!(newest_manifest_candidate(&candidates).is_none());

        assert!(parse_redirect_feed(
            "https://evil.example/beingbalveer/Vantage/releases/tag/v0.8.0"
        )
        .is_err());
    }

    #[test]
    fn update_state_exposes_release_and_tooltip_for_install_states() {
        let release = ReleaseInfo {
            version: SemVer::parse("0.8.0").unwrap(),
            tag: "v0.8.0".to_string(),
            name: None,
            notes: String::new(),
            html_url: RELEASES_PAGE_URL.to_string(),
            update: None,
        };
        let available = UpdateState::Available(release.clone());
        assert_eq!(
            available.update_tooltip().as_deref(),
            Some("Update available: v0.8.0")
        );
        assert!(available.release().is_some());
        assert!(!available.is_installing());

        let downloading = UpdateState::Downloading(release.clone());
        assert!(downloading.is_installing());
        assert!(downloading
            .update_tooltip()
            .unwrap()
            .contains("Downloading"));
        let ready = UpdateState::ReadyToRestart {
            release: release.clone(),
            app_path: PathBuf::from("/Applications/Vantage.app"),
        };
        assert!(ready.update_tooltip().unwrap().contains("restart"));
        assert!(ready.release().is_some());
        assert!(UpdateState::Idle.update_tooltip().is_none());
        assert!(UpdateState::Failed("offline".into()).release().is_none());
    }
}
