//! Native macOS in-app updates: manifest verification, download, staging and
//! in-place installation.
//!
//! The release workflow publishes a `latest.json` asset next to the universal
//! app zip. Its Ed25519 signature covers `${version}\n${download_url}\n${sha256}`;
//! the archive is checked against that hash before it is unpacked. Installation
//! extracts into a private staging folder beside the running `.app`, validates
//! the archive (no traversal or symlinks), the bundle identifier and version,
//! verifies the code signature, then swaps the old bundle for the new one with
//! a rollback on failure.
//!
//! Network and macOS bundle commands shell out to `curl`, `ditto`, `codesign`
//! and `open` with explicit argument vectors (never a shell), HTTPS-only
//! curl arguments, and no credentials. Parsing, hashing, verification and
//! staging helpers compile and are tested on every platform; the install
//! itself refuses to run away from macOS.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, DirBuilder};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt as _;

use base64::Engine as _;
use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use url::Url;

use crate::update_check::SemVer;

/// Raw Ed25519 public key (32 bytes, base64) embedded in the app. The matching
/// private key signs `latest.json` in the release workflow. No other secret is
/// stored in the app.
pub const UPDATE_PUBLIC_KEY_BASE64: &str = "9vDtZSD0YMmJ/GsLkwiTLduZRLKOscaeCp1i9lvVMQ8=";
/// Bundle identifier the extracted app must declare before it replaces the
/// running copy.
pub const EXPECTED_BUNDLE_ID: &str = "io.github.beingbalveer.vantage";
/// Asset name that carries the signed update manifest in a GitHub Release.
pub const MANIFEST_ASSET_NAME: &str = "latest.json";
/// Repository path on github.com that owns Vantage releases.
pub const RELEASE_REPOSITORY_PATH: &str = "/beingbalveer/Vantage";
/// Maximum accepted URL length; keeps option parsing and error messages sane.
const MAX_URL_LENGTH: usize = 2048;
/// Maximum number of entries accepted in an update archive.
const MAX_ARCHIVE_ENTRIES: usize = 100_000;
/// Maximum central-directory size read into memory.
const MAX_CENTRAL_DIRECTORY_BYTES: u64 = 32 * 1024 * 1024;
/// Upper bound on declared uncompressed archive contents (zip-bomb guard).
const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// Upper bound on the downloaded archive itself.
const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;

const DOWNLOAD_CONNECT_TIMEOUT_SECONDS: &str = "15";
const DOWNLOAD_MAX_TIME_SECONDS: &str = "600";
const CURL_MAX_REDIRECTS: &str = "5";

const STAGE_PREFIX: &str = ".vantage-update-stage-";
const BACKUP_PREFIX: &str = ".vantage-update-backup-";

static ARTIFACT_COUNTER: AtomicU64 = AtomicU64::new(0);

/// The signed `latest.json` manifest attached to a GitHub Release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateManifest {
    /// Release version without a leading `v`.
    pub version: SemVer,
    /// RFC 3339 UTC publication timestamp.
    pub pub_date: String,
    /// HTTPS URL of the `Vantage_<version>_universal.app.zip` asset.
    pub download_url: String,
    /// Lowercase hex SHA-256 of the app zip.
    pub sha256: String,
    /// Base64 Ed25519 signature over [`manifest_payload`].
    pub signature: String,
}

impl fmt::Display for UpdateManifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.version)
    }
}

#[derive(serde::Deserialize)]
struct RawManifest {
    version: String,
    pub_date: String,
    download_url: String,
    sha256: String,
    signature: String,
}

impl UpdateManifest {
    /// Parse and structurally validate a `latest.json` document.
    ///
    /// Cryptographic verification is separate ([`Self::verify_signature`]) so
    /// callers can report a bad manifest shape differently from a forged one.
    pub fn parse(json: &str) -> Result<Self, String> {
        let raw: RawManifest = serde_json::from_str(json)
            .map_err(|error| format!("invalid update manifest: {error}"))?;

        let version_text = raw.version.trim();
        if version_text.starts_with(['v', 'V']) {
            return Err("update manifest version must not start with 'v'".to_string());
        }
        let version = SemVer::parse(version_text).ok_or_else(|| {
            format!("update manifest version {version_text:?} is not a semantic version")
        })?;
        if version.to_string() != version_text {
            return Err(format!(
                "update manifest version {version_text:?} is not a canonical semantic version"
            ));
        }

        let pub_date = raw.pub_date.trim().to_string();
        if pub_date.is_empty() {
            return Err("update manifest is missing pub_date".to_string());
        }
        let parsed_date = chrono::DateTime::parse_from_rfc3339(&pub_date)
            .map_err(|_| "update manifest pub_date must be an RFC 3339 timestamp".to_string())?;
        if parsed_date.offset().local_minus_utc() != 0 {
            return Err("update manifest pub_date must be UTC".to_string());
        }

        let download_url = raw.download_url.trim().to_string();
        validate_download_url(&download_url, &version)?;

        let sha256 = raw.sha256.trim().to_string();
        if sha256.len() != 64
            || !sha256.chars().all(|c| c.is_ascii_hexdigit())
            || sha256.chars().any(|c| c.is_ascii_uppercase())
        {
            return Err("update manifest sha256 must be 64 lowercase hex characters".to_string());
        }

        let signature = raw.signature.trim().to_string();
        decode_fixed::<64>(&signature, "update manifest signature")?;

        Ok(Self {
            version,
            pub_date,
            download_url,
            sha256,
            signature,
        })
    }

    /// The exact bytes signed by the release key.
    pub fn payload(&self) -> String {
        manifest_payload(&self.version.to_string(), &self.download_url, &self.sha256)
    }

    /// Verify the manifest against the public key embedded in the app.
    pub fn verify_signature(&self) -> Result<(), String> {
        verify_manifest_signature(self, UPDATE_PUBLIC_KEY_BASE64)
    }
}

/// Build the signature payload `${version}\n${download_url}\n${sha256}` with no
/// trailing newline.
pub fn manifest_payload(version: &str, download_url: &str, sha256: &str) -> String {
    format!("{version}\n{download_url}\n{sha256}")
}

/// Verify `manifest.signature` against an Ed25519 public key (base64, 32 bytes).
///
/// `verify_strict` rejects weak/small-order keys and signatures and performs
/// the curve arithmetic in constant time.
pub fn verify_manifest_signature(
    manifest: &UpdateManifest,
    public_key_base64: &str,
) -> Result<(), String> {
    let key_bytes: [u8; 32] = decode_fixed(public_key_base64, "update public key")?;
    let verifying_key = VerifyingKey::from_bytes(&key_bytes)
        .map_err(|_| "update public key is not a valid Ed25519 key".to_string())?;
    let signature_bytes: [u8; 64] = decode_fixed(&manifest.signature, "update signature")?;
    let signature = Signature::from_bytes(&signature_bytes);
    verifying_key
        .verify_strict(manifest.payload().as_bytes(), &signature)
        .map_err(|_| "update signature verification failed".to_string())
}

fn decode_fixed<const N: usize>(value: &str, what: &str) -> Result<[u8; N], String> {
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(value.trim())
        .map_err(|_| format!("{what} is not valid base64"))?;
    let length = decoded.len();
    decoded
        .try_into()
        .map_err(|_| format!("{what} must decode to {N} bytes (got {length})"))
}

/// Lowercase hex SHA-256 of an in-memory buffer.
#[cfg(test)]
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    to_lower_hex(&hasher.finalize())
}

/// Lowercase hex SHA-256 of a file, streamed so large app archives do not sit
/// in memory.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    ensure_regular_file(path, "file to hash")?;
    let mut file = fs::File::open(path)
        .map_err(|error| format!("could not open {} for hashing: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("could not read {} for hashing: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(to_lower_hex(&hasher.finalize()))
}

fn to_lower_hex(bytes: &[u8]) -> String {
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(output, "{byte:02x}");
    }
    output
}

// ---- URL and argument validation -----------------------------------------

fn parse_https_url(url: &str) -> Result<Url, String> {
    if url.is_empty() {
        return Err("URL is empty".to_string());
    }
    if url.len() > MAX_URL_LENGTH {
        return Err("URL is too long".to_string());
    }
    if url.starts_with('-') {
        return Err("URL must not start with '-'".to_string());
    }
    if url
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("URL contains whitespace or control characters".to_string());
    }
    if url.contains('\\') {
        return Err("URL must not contain backslashes".to_string());
    }
    // The URL parser normalizes `..` and `.` segments away, which could hide a
    // traversal attempt from later path checks, so reject them in the raw text.
    if url
        .split(['?', '#'])
        .next()
        .unwrap_or_default()
        .split('/')
        .any(|segment| {
            let decoded = segment.to_ascii_lowercase().replace("%2e", ".");
            decoded == ".." || decoded == "."
        })
    {
        return Err("URL must not contain dot segments".to_string());
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err("URL is missing its https:// scheme".to_string());
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err("URL must use https://".to_string());
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return Err("URL is missing a host".to_string());
    }
    if authority.contains('@') {
        return Err("URL must not contain user information".to_string());
    }
    if authority.contains(':') {
        return Err("URL must not specify a port".to_string());
    }
    let parsed = Url::parse(url).map_err(|error| format!("URL is invalid: {error}"))?;
    if parsed.scheme() != "https" {
        return Err("URL must use https://".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL must not contain user information".to_string());
    }
    if parsed.port().is_some() {
        return Err("URL must not specify a port".to_string());
    }
    Ok(parsed)
}

fn is_githubusercontent_host(host: &str) -> bool {
    host == "githubusercontent.com" || host.ends_with(".githubusercontent.com")
}

fn validate_safe_segments(path: &str) -> Result<(), String> {
    let trimmed = path.strip_prefix('/').unwrap_or(path);
    if trimmed.is_empty() {
        return Err("URL path is empty".to_string());
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.starts_with('-') {
            return Err("URL path contains an unsafe segment".to_string());
        }
    }
    Ok(())
}

/// Validate that a release's `latest.json` asset URL points at the expected
/// GitHub asset for `tag`, not an arbitrary or credential-bearing URL.
pub fn validate_manifest_asset_url(url: &str, tag: &str) -> Result<(), String> {
    if tag.is_empty()
        || tag.starts_with('-')
        || tag.contains('/')
        || tag.contains('\\')
        || tag.contains("..")
        || tag
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(format!("release tag {tag:?} is not safe for an asset URL"));
    }
    let parsed = parse_https_url(url)?;
    if parsed.fragment().is_some() {
        return Err("update manifest URL must not contain a fragment".to_string());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "update manifest URL is missing a host".to_string())?;
    if host == "github.com" {
        if parsed.query().is_some() {
            return Err("GitHub release asset URLs must not contain a query".to_string());
        }
        let expected =
            format!("{RELEASE_REPOSITORY_PATH}/releases/download/{tag}/{MANIFEST_ASSET_NAME}");
        if parsed.path() != expected {
            return Err(format!(
                "update manifest URL must point at {expected}, got {}",
                parsed.path()
            ));
        }
        return Ok(());
    }
    if is_githubusercontent_host(host) {
        let segments: Vec<&str> = parsed
            .path()
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.is_empty() || segments.last() != Some(&MANIFEST_ASSET_NAME) {
            return Err("update manifest URL must name latest.json".to_string());
        }
        return Ok(());
    }
    Err(format!(
        "update manifest URL host {host:?} is not an allowed GitHub host"
    ))
}

/// Validate that a manifest's `download_url` is the canonical HTTPS release
/// asset URL for `version`: github.com exact repository/tag/asset path, or an
/// allowed GitHubusercontent object URL with the exact asset filename.
pub fn validate_download_url(url: &str, version: &SemVer) -> Result<(), String> {
    let asset_name = format!("Vantage_{version}_universal.app.zip");
    let parsed = parse_https_url(url)?;
    if parsed.fragment().is_some() {
        return Err("update download URL must not contain a fragment".to_string());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "update download URL is missing a host".to_string())?;
    if host == "github.com" {
        if parsed.query().is_some() {
            return Err("GitHub release download URLs must not contain a query".to_string());
        }
        let expected =
            format!("{RELEASE_REPOSITORY_PATH}/releases/download/v{version}/{asset_name}");
        if parsed.path() != expected {
            return Err(format!(
                "update download URL must point at {expected}, got {}",
                parsed.path()
            ));
        }
        return Ok(());
    }
    if is_githubusercontent_host(host) {
        validate_safe_segments(parsed.path())?;
        let segments: Vec<&str> = parsed
            .path()
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if segments.last() != Some(&asset_name.as_str()) {
            return Err(format!(
                "update download URL must name {asset_name}, got {}",
                parsed.path()
            ));
        }
        return Ok(());
    }
    Err(format!(
        "update download URL host {host:?} is not an allowed GitHub host"
    ))
}

/// Validate a URL used for read-only metadata fetches. Only GitHub API,
/// github.com and githubusercontent hosts are accepted; no userinfo, port or
/// non-HTTPS scheme.
pub fn validate_fetch_url(url: &str) -> Result<(), String> {
    let parsed = parse_https_url(url)?;
    let host = parsed
        .host_str()
        .ok_or_else(|| "URL is missing a host".to_string())?;
    if host == "api.github.com" {
        let path = parsed.path();
        if path != "/repos/beingbalveer/Vantage/releases/latest"
            && path != "/repos/beingbalveer/Vantage/releases"
        {
            return Err("GitHub API URL is outside the Vantage releases endpoint".to_string());
        }
        if let Some(query) = parsed.query() {
            if query != "per_page=20" {
                return Err("GitHub API URL has an unexpected query".to_string());
            }
        }
        return Ok(());
    }
    if host == "github.com" {
        if !parsed.path().starts_with(RELEASE_REPOSITORY_PATH) {
            return Err("github.com URL is outside the Vantage repository".to_string());
        }
        return Ok(());
    }
    if is_githubusercontent_host(host) {
        validate_safe_segments(parsed.path())?;
        return Ok(());
    }
    Err(format!("URL host {host:?} is not an allowed GitHub host"))
}

/// Whether a release `html_url` is safe to open in the browser: an HTTPS page
/// in the Vantage repository on github.com.
pub fn is_safe_release_page_url(url: &str) -> bool {
    let Ok(parsed) = parse_https_url(url) else {
        return false;
    };
    if parsed.fragment().is_some() {
        return false;
    }
    if parsed.host_str() != Some("github.com") {
        return false;
    }
    let path = parsed.path();
    path == RELEASE_REPOSITORY_PATH || path.starts_with(&format!("{RELEASE_REPOSITORY_PATH}/"))
}

fn validate_tool_argument_path(path: &Path, what: &str) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| format!("{what} path is not valid UTF-8"))?
        .to_string();
    if text.is_empty() {
        return Err(format!("{what} path is empty"));
    }
    if text.starts_with('-') {
        return Err(format!("{what} path must not start with '-'"));
    }
    if text
        .chars()
        .any(|character| character.is_control() || character == '\0')
    {
        return Err(format!("{what} path contains control characters"));
    }
    if !path.is_absolute() {
        return Err(format!("{what} path must be absolute"));
    }
    Ok(text)
}

fn validate_header_value(value: &str, what: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 256
        || value
            .chars()
            .any(|character| character.is_control() || character == '\r' || character == '\n')
    {
        return Err(format!("{what} header value is invalid"));
    }
    Ok(())
}

fn validate_timeout_seconds(timeout: &str) -> Result<(), String> {
    if timeout.is_empty()
        || timeout.len() > 6
        || !timeout.chars().all(|character| character.is_ascii_digit())
    {
        return Err("curl timeout must be a positive integer".to_string());
    }
    Ok(())
}

fn safe_curl_base_args(url: &str, timeout_seconds: &str) -> Result<Vec<String>, String> {
    validate_fetch_url(url)?;
    validate_timeout_seconds(timeout_seconds)?;
    Ok(vec![
        // Ignore ~/.curlrc so user config cannot inject headers or tokens.
        "--disable".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--location".to_string(),
        "--fail".to_string(),
        // Refuse plaintext HTTP and any redirect to a non-HTTPS URL.
        "--proto".to_string(),
        "=https".to_string(),
        "--proto-redir".to_string(),
        "=https".to_string(),
        "--max-redirs".to_string(),
        CURL_MAX_REDIRECTS.to_string(),
        "--max-time".to_string(),
        timeout_seconds.to_string(),
        "--header".to_string(),
        "User-Agent: Vantage".to_string(),
    ])
}

/// Build `curl` arguments for a read-only GitHub text fetch. The URL is
/// validated and added as a single argument; no shell or credentials are used.
pub fn curl_text_args(
    url: &str,
    timeout_seconds: &str,
    accept: &str,
) -> Result<Vec<String>, String> {
    validate_header_value(accept, "Accept")?;
    let mut args = safe_curl_base_args(url, timeout_seconds)?;
    args.push("--header".to_string());
    args.push(format!("Accept: {accept}"));
    args.push(url.to_string());
    Ok(args)
}

/// Build `curl` arguments that print the final effective URL of a redirect.
pub fn curl_redirect_args(url: &str, timeout_seconds: &str) -> Result<Vec<String>, String> {
    let mut args = safe_curl_base_args(url, timeout_seconds)?;
    args.push("--output".to_string());
    args.push("/dev/null".to_string());
    args.push("--write-out".to_string());
    args.push("%{url_effective}".to_string());
    args.push(url.to_string());
    Ok(args)
}

/// `curl` arguments that download `url` to `destination` with retries and a
/// bounded runtime. The manifest URL must already have passed
/// [`validate_download_url`]; this also rejects unsafe/insecure URL arguments.
pub fn curl_download_args(url: &str, destination: &Path) -> Result<Vec<String>, String> {
    validate_fetch_url(url)?;
    let destination = validate_tool_argument_path(destination, "download destination")?;
    Ok(vec![
        "--disable".to_string(),
        "--silent".to_string(),
        "--show-error".to_string(),
        "--location".to_string(),
        "--fail".to_string(),
        "--proto".to_string(),
        "=https".to_string(),
        "--proto-redir".to_string(),
        "=https".to_string(),
        "--max-redirs".to_string(),
        CURL_MAX_REDIRECTS.to_string(),
        "--retry".to_string(),
        "3".to_string(),
        "--retry-delay".to_string(),
        "2".to_string(),
        "--connect-timeout".to_string(),
        DOWNLOAD_CONNECT_TIMEOUT_SECONDS.to_string(),
        "--max-time".to_string(),
        DOWNLOAD_MAX_TIME_SECONDS.to_string(),
        "--header".to_string(),
        "Accept: application/octet-stream".to_string(),
        "--header".to_string(),
        "User-Agent: Vantage".to_string(),
        "--output".to_string(),
        destination,
        url.to_string(),
    ])
}

fn run_curl_capture(args: &[String]) -> Result<Vec<u8>, String> {
    let output = Command::new("curl")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("curl is unavailable: {error}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if !detail.is_empty() {
        Err(detail.to_string())
    } else {
        match output.status.code() {
            Some(code) => Err(format!("curl exited with status {code}")),
            None => Err("curl was terminated".to_string()),
        }
    }
}

/// Fetch a small read-only GitHub text response (release list or manifest)
/// with validated HTTPS-only curl arguments and no credentials.
pub fn fetch_github_text(url: &str, timeout_seconds: &str, accept: &str) -> Result<String, String> {
    let args = curl_text_args(url, timeout_seconds, accept)?;
    let bytes = run_curl_capture(&args)?;
    String::from_utf8(bytes).map_err(|_| "GitHub response was not UTF-8".to_string())
}

/// Follow a GitHub release redirect and return its effective URL, restricted
/// to HTTPS by curl and validated again by the caller.
pub fn fetch_effective_url(url: &str, timeout_seconds: &str) -> Result<String, String> {
    let args = curl_redirect_args(url, timeout_seconds)?;
    let bytes = run_curl_capture(&args)?;
    String::from_utf8(bytes)
        .map(|value| value.trim().to_string())
        .map_err(|_| "release redirect URL was not UTF-8".to_string())
}

/// `ditto` arguments that unpack a zip archive into a folder.
pub fn ditto_extract_args(archive: &Path, destination: &Path) -> Result<Vec<String>, String> {
    let archive = validate_tool_argument_path(archive, "archive")?;
    let destination = validate_tool_argument_path(destination, "extraction destination")?;
    Ok(vec![
        "-x".to_string(),
        "-k".to_string(),
        archive,
        destination,
    ])
}

/// `codesign` arguments that verify a bundle's signature deeply and strictly.
pub fn codesign_verify_args(app: &Path) -> Result<Vec<String>, String> {
    let app = validate_tool_argument_path(app, "app bundle")?;
    Ok(vec![
        "--verify".to_string(),
        "--deep".to_string(),
        "--strict".to_string(),
        app,
    ])
}

/// `open` arguments that launch a fresh instance of the installed bundle.
#[cfg(any(target_os = "macos", test))]
pub fn open_relaunch_args(app: &Path) -> Result<Vec<String>, String> {
    let app = validate_tool_argument_path(app, "app bundle")?;
    Ok(vec!["-n".to_string(), app])
}

// ---- verification ---------------------------------------------------------

/// Verify the manifest signature and that `archive_path` matches its SHA-256.
///
/// Order is deliberate: signature first, then hash, then extraction. A tampered
/// manifest therefore fails before the downloaded bytes are touched.
pub fn verify_download_with_key(
    manifest: &UpdateManifest,
    archive_path: &Path,
    public_key_base64: &str,
) -> Result<(), String> {
    verify_manifest_signature(manifest, public_key_base64)?;
    let actual = sha256_file(archive_path)?;
    if actual != manifest.sha256 {
        return Err(format!(
            "downloaded update failed SHA-256 verification (expected {}, got {actual})",
            manifest.sha256
        ));
    }
    Ok(())
}

// ---- bundle discovery and validation -------------------------------------

fn ensure_regular_file(path: &Path, what: &str) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("could not inspect {what} at {}: {error}", path.display()))?;
    if metadata.file_type().is_symlink() || !metadata.file_type().is_file() {
        return Err(format!(
            "{what} at {} must be a regular file (not a symlink)",
            path.display()
        ));
    }
    Ok(metadata)
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_dir() && !metadata.file_type().is_symlink())
        .unwrap_or(false)
}

/// Find the enclosing `.app` bundle for an executable path.
///
/// Refuses translocated bundles (opened straight from Downloads or a mounted
/// image) because their path is read-only and replaced on every launch.
#[cfg(any(target_os = "macos", test))]
pub fn app_bundle_path_from_executable(executable: &Path) -> Result<PathBuf, String> {
    if executable.to_string_lossy().contains("AppTranslocation") {
        return Err(
            "Vantage is running from a translocated copy (often opened from Downloads). \
             Move Vantage to /Applications, open it from there, and try updating again."
                .to_string(),
        );
    }
    executable
        .ancestors()
        .find(|path| path.extension().is_some_and(|extension| extension == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            "Vantage is not running from a .app bundle, so it cannot update itself. \
             Download the update from the release page instead."
                .to_string()
        })
}

/// Locate the running app bundle, refusing platforms and locations where an
/// in-place swap is unsafe.
pub fn current_app_bundle() -> Result<PathBuf, String> {
    #[cfg(not(target_os = "macos"))]
    {
        Err(
            "In-app updates are only supported on macOS. Use the release page to download Vantage."
                .to_string(),
        )
    }
    #[cfg(target_os = "macos")]
    {
        let executable = std::env::current_exe()
            .map_err(|error| format!("could not locate the running Vantage executable: {error}"))?;
        if executable.to_string_lossy().contains("AppTranslocation") {
            return Err(
                "Vantage is running from a translocated copy (often opened from Downloads). \
                 Move Vantage to /Applications, open it from there, and try updating again."
                    .to_string(),
            );
        }
        let executable = executable.canonicalize().map_err(|error| {
            format!("could not resolve the running Vantage executable path: {error}")
        })?;
        let app = app_bundle_path_from_executable(&executable)?;
        if !is_real_directory(&app) {
            return Err(format!(
                "{} does not look like a Vantage.app bundle.",
                app.display()
            ));
        }
        if !app.join("Contents/Info.plist").is_file() {
            return Err(format!(
                "{} does not look like a complete Vantage.app bundle (missing Contents/Info.plist).",
                app.display()
            ));
        }
        Ok(app)
    }
}

/// Read a `<key>…</key><string>…</string>` value from a plist XML document.
pub fn plist_value(plist: &str, key: &str) -> Option<String> {
    let key_tag = format!("<key>{key}</key>");
    let rest = plist.split_once(&key_tag)?.1;
    let rest = rest.split_once("<string>")?.1;
    let value = rest.split_once("</string>")?.0;
    Some(value.trim().to_string())
}

/// Validate that an extracted bundle under `extraction_root` is Vantage and
/// has the manifest version. The bundle must be a real directory directly
/// under the canonical extraction root, with a regular `Contents/Info.plist`.
pub fn validate_bundle_metadata(
    extraction_root: &Path,
    app: &Path,
    expected_version: &SemVer,
) -> Result<(), String> {
    let root = extraction_root.canonicalize().map_err(|error| {
        format!(
            "could not resolve extraction root {}: {error}",
            extraction_root.display()
        )
    })?;
    if !is_real_directory(app) {
        return Err(format!(
            "update bundle at {} is not a real directory",
            app.display()
        ));
    }
    let canonical_app = app
        .canonicalize()
        .map_err(|error| format!("could not resolve update bundle {}: {error}", app.display()))?;
    if !canonical_app.starts_with(&root) || app.parent() != Some(extraction_root) {
        return Err(format!(
            "update bundle {} escapes the extraction directory",
            app.display()
        ));
    }
    let plist_path = app.join("Contents/Info.plist");
    let canonical_plist = plist_path.canonicalize().map_err(|_| {
        format!(
            "update bundle is missing a readable Contents/Info.plist ({}): not found",
            plist_path.display()
        )
    })?;
    if !canonical_plist.starts_with(&root) {
        return Err("update bundle Info.plist escapes the extraction directory".to_string());
    }
    ensure_regular_file(&plist_path, "bundle Info.plist")?;
    let plist = fs::read_to_string(&plist_path).map_err(|error| {
        format!(
            "update bundle is missing a readable Contents/Info.plist ({}): {error}",
            plist_path.display()
        )
    })?;
    let bundle_id = plist_value(&plist, "CFBundleIdentifier")
        .ok_or_else(|| "update bundle is missing CFBundleIdentifier".to_string())?;
    if bundle_id != EXPECTED_BUNDLE_ID {
        return Err(format!(
            "update bundle has unexpected identifier {bundle_id:?} (expected {EXPECTED_BUNDLE_ID:?})"
        ));
    }
    let version_text = plist_value(&plist, "CFBundleShortVersionString")
        .ok_or_else(|| "update bundle is missing CFBundleShortVersionString".to_string())?;
    let version = SemVer::parse(&version_text)
        .ok_or_else(|| format!("update bundle has invalid version {version_text:?}"))?;
    if version != *expected_version || version.to_string() != version_text {
        return Err(format!(
            "update bundle is version {version}, but the manifest is for {expected_version}"
        ));
    }
    Ok(())
}

/// Validate that `path` can be written by creating a private probe directory
/// and removes it again.
pub fn preflight_install() -> Result<PathBuf, String> {
    let app = current_app_bundle()?;
    if !is_real_directory(&app) {
        return Err(format!(
            "{} is not a replaceable app bundle.",
            app.display()
        ));
    }
    let parent = app.parent().ok_or_else(|| {
        format!(
            "{} has no parent folder to stage an update in.",
            app.display()
        )
    })?;
    let probe = create_unique_dir(parent, ".vantage-update-probe")?;
    let _ = fs::remove_dir(&probe);
    Ok(app)
}

// ---- archive and extracted tree validation -------------------------------

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn find_eocd(tail: &[u8]) -> Option<usize> {
    if tail.len() < 22 {
        return None;
    }
    for index in (0..=tail.len() - 22).rev() {
        if read_u32(tail, index) == Some(0x0605_4b50) {
            let comment_length = read_u16(tail, index + 20)? as usize;
            if index + 22 + comment_length == tail.len() {
                return Some(index);
            }
        }
    }
    None
}

fn validate_zip_entry_name(name: &str) -> Result<bool, String> {
    if name.is_empty() || name.len() > 4096 {
        return Err("update archive contains an invalid entry name".to_string());
    }
    if name.starts_with('/') || name.contains('\\') || name.contains(':') {
        return Err(format!(
            "update archive entry {name:?} is not a safe relative path"
        ));
    }
    if name
        .chars()
        .any(|character| character.is_control() || character == '\0')
    {
        return Err("update archive entry contains control characters".to_string());
    }
    let trimmed = name.strip_suffix('/').unwrap_or(name);
    let mut components = trimmed.split('/');
    let first = components
        .next()
        .ok_or_else(|| "update archive contains an empty entry name".to_string())?;
    if first != "Vantage.app" && first != "__MACOSX" {
        return Err(format!(
            "update archive entry {name:?} is outside Vantage.app"
        ));
    }
    for component in components {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.starts_with('-')
        {
            return Err(format!(
                "update archive entry {name:?} contains an unsafe path segment"
            ));
        }
    }
    Ok(first == "Vantage.app")
}

/// Inspect a zip archive's central directory before extraction: reject
/// traversal paths, symlinks, special files, duplicate names, oversized
/// contents and anything outside the expected `Vantage.app` root. This keeps
/// `ditto` from ever seeing an archive designed to escape the staging folder.
pub fn validate_zip_archive(archive_path: &Path) -> Result<(), String> {
    let metadata = ensure_regular_file(archive_path, "update archive")?;
    let file_len = metadata.len();
    if file_len < 22 {
        return Err("downloaded update is not a valid zip archive".to_string());
    }
    let mut file = fs::File::open(archive_path)
        .map_err(|error| format!("could not open update archive: {error}"))?;
    let tail_len = file_len.min(65_557);
    let mut tail = vec![0u8; tail_len as usize];
    file.seek(SeekFrom::Start(file_len - tail_len))
        .map_err(|error| format!("could not read update archive: {error}"))?;
    file.read_exact(&mut tail)
        .map_err(|error| format!("could not read update archive: {error}"))?;
    let eocd_index = find_eocd(&tail)
        .ok_or_else(|| "downloaded update is not a valid zip archive".to_string())?;
    let eocd = &tail[eocd_index..];
    let disk_number = read_u16(eocd, 4).unwrap_or(0);
    let cd_disk = read_u16(eocd, 6).unwrap_or(0);
    let entries_on_disk = read_u16(eocd, 8).unwrap_or(0);
    let total_entries = read_u16(eocd, 10).unwrap_or(0);
    if disk_number != 0 || cd_disk != 0 || entries_on_disk != total_entries {
        return Err("multi-volume zip archives are not supported".to_string());
    }
    if total_entries == u16::MAX {
        return Err("zip64 update archives are not supported".to_string());
    }
    let entries = total_entries as usize;
    if entries == 0 {
        return Err("update archive is empty".to_string());
    }
    if entries > MAX_ARCHIVE_ENTRIES {
        return Err("update archive contains too many entries".to_string());
    }
    let cd_size = read_u32(eocd, 12).unwrap_or(u32::MAX) as u64;
    let cd_offset = read_u32(eocd, 16).unwrap_or(u32::MAX) as u64;
    if cd_size == u32::MAX as u64 || cd_offset == u32::MAX as u64 {
        return Err("zip64 update archives are not supported".to_string());
    }
    if cd_size > MAX_CENTRAL_DIRECTORY_BYTES {
        return Err("update archive central directory is too large".to_string());
    }
    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > file_len)
    {
        return Err("update archive central directory is out of bounds".to_string());
    }
    let mut central = vec![0u8; cd_size as usize];
    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|error| format!("could not read update archive: {error}"))?;
    file.read_exact(&mut central)
        .map_err(|error| format!("could not read update archive: {error}"))?;

    let mut position = 0usize;
    let mut total_uncompressed: u64 = 0;
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut has_app_entries = false;
    for _ in 0..entries {
        if position + 46 > central.len() || read_u32(&central, position) != Some(0x0201_4b50) {
            return Err("update archive central directory is malformed".to_string());
        }
        let flags = read_u16(&central, position + 8)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?;
        if flags & 0x0001 != 0 {
            return Err("encrypted update archives are not supported".to_string());
        }
        let compression = read_u16(&central, position + 10)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?;
        if compression != 0 && compression != 8 {
            return Err("update archive uses an unsupported compression method".to_string());
        }
        let uncompressed = read_u32(&central, position + 24)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?
            as u64;
        let name_len = read_u16(&central, position + 28)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?
            as usize;
        let extra_len = read_u16(&central, position + 30)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?
            as usize;
        let comment_len = read_u16(&central, position + 32)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?
            as usize;
        let external_attrs = read_u32(&central, position + 38)
            .ok_or_else(|| "update archive central directory is truncated".to_string())?;
        let next = position
            .checked_add(46)
            .and_then(|value| value.checked_add(name_len))
            .and_then(|value| value.checked_add(extra_len))
            .and_then(|value| value.checked_add(comment_len))
            .ok_or_else(|| "update archive central directory is malformed".to_string())?;
        if next > central.len() {
            return Err("update archive central directory is truncated".to_string());
        }
        let name_bytes = &central[position + 46..position + 46 + name_len];
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| "update archive entry name is not valid UTF-8".to_string())?;
        if validate_zip_entry_name(name)? {
            has_app_entries = true;
        }
        let unix_mode = (external_attrs >> 16) & 0xFFFF;
        let file_type = unix_mode & 0o170000;
        if file_type == 0o120000 {
            return Err(format!("update archive contains a symbolic link: {name:?}"));
        }
        if file_type != 0 && file_type != 0o100000 && file_type != 0o040000 {
            return Err(format!(
                "update archive contains an unsupported special file: {name:?}"
            ));
        }
        if !seen_names.insert(name.to_ascii_lowercase()) {
            return Err(format!(
                "update archive contains a duplicate entry: {name:?}"
            ));
        }
        total_uncompressed = total_uncompressed.saturating_add(uncompressed);
        if total_uncompressed > MAX_ARCHIVE_UNCOMPRESSED_BYTES {
            return Err("update archive expands to more than the allowed size".to_string());
        }
        position = next;
    }
    if position != central.len() {
        return Err("update archive central directory has trailing data".to_string());
    }
    if !has_app_entries {
        return Err("update archive does not contain Vantage.app".to_string());
    }
    Ok(())
}

/// Recursively verify that an extraction contains no symlinks or special
/// files and that every canonical path stays inside the extraction root.
pub fn validate_extracted_tree(root: &Path) -> Result<(), String> {
    if !is_real_directory(root) {
        return Err("extraction destination is not a real directory".to_string());
    }
    let canonical_root = root
        .canonicalize()
        .map_err(|error| format!("could not resolve extraction destination: {error}"))?;
    walk_extracted(&canonical_root, 0)
}

fn walk_extracted(directory: &Path, depth: u32) -> Result<(), String> {
    if depth > 64 {
        return Err("update archive directory nesting is too deep".to_string());
    }
    let entries = fs::read_dir(directory).map_err(|error| {
        format!(
            "could not inspect extracted update at {}: {error}",
            directory.display()
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("could not read extracted update: {error}"))?;
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| {
            format!(
                "could not inspect extracted entry {}: {error}",
                path.display()
            )
        })?;
        if metadata.file_type().is_symlink() {
            return Err(format!(
                "update archive contained a symbolic link: {}",
                path.display()
            ));
        }
        let canonical = path.canonicalize().map_err(|error| {
            format!(
                "could not resolve extracted entry {}: {error}",
                path.display()
            )
        })?;
        if !canonical.starts_with(directory) {
            return Err(format!(
                "extracted entry {} escapes the extraction directory",
                path.display()
            ));
        }
        if metadata.file_type().is_dir() {
            walk_extracted(&canonical, depth + 1)?;
        } else if !metadata.file_type().is_file() {
            return Err(format!(
                "extracted update contains an unsupported special file: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

// ---- download / verify / stage / swap ------------------------------------

/// Run a macOS command with captured output, turning failures into a concise
/// message that includes the tool's stderr.
///
/// Uses `Command` with an explicit argument vector; no shell is ever invoked.
pub fn run_system_command(program: &str, args: &[String]) -> Result<(), String> {
    if !matches!(program, "curl" | "ditto" | "codesign" | "open") {
        return Err(format!("refusing to run unexpected tool {program:?}"));
    }
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run {program}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = stderr.trim();
    if detail.is_empty() {
        Err(format!("{program} failed ({})", output.status))
    } else {
        Err(format!("{program} failed: {detail}"))
    }
}

/// Injectable command executor so staging and validation logic can be tested
/// without running `ditto`/`codesign` (and on non-macOS CI).
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<(), String>;
}

/// Executes real commands on the host.
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn run(&self, program: &str, args: &[String]) -> Result<(), String> {
        run_system_command(program, args)
    }
}

fn unique_suffix() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let count = ARTIFACT_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{count}", std::process::id())
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(path)
}

fn create_unique_dir(parent: &Path, prefix: &str) -> Result<PathBuf, String> {
    for _ in 0..16 {
        let path = parent.join(format!("{prefix}{}", unique_suffix()));
        match create_private_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "could not write to {} ({error}). Move Vantage to a folder you can write \
                     to, such as /Applications, or download the update from the release page.",
                    parent.display()
                ));
            }
        }
    }
    Err(format!(
        "could not create a unique staging folder in {}",
        parent.display()
    ))
}

fn unique_child_path(parent: &Path, prefix: &str) -> PathBuf {
    for _ in 0..16 {
        let path = parent.join(format!("{prefix}{}", unique_suffix()));
        // symlink_metadata so a dangling symlink also counts as occupied.
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
    }
    parent.join(format!("{prefix}{}", unique_suffix()))
}

fn remove_path_no_follow(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.file_type().is_symlink() || metadata.file_type().is_file() {
        let _ = fs::remove_file(path);
    } else if metadata.file_type().is_dir() {
        let _ = fs::remove_dir_all(path);
    }
}

/// Temporary download workspace that removes itself when dropped.
struct DownloadWorkspace {
    path: PathBuf,
}

impl DownloadWorkspace {
    fn create() -> Result<Self, String> {
        let base = std::env::temp_dir();
        for _ in 0..16 {
            let path = base.join(format!("vantage-update-{}", unique_suffix()));
            match create_private_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!(
                        "could not create a temporary folder for the update: {error}"
                    ));
                }
            }
        }
        Err("could not create a unique temporary folder for the update".to_string())
    }
}

impl Drop for DownloadWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// A downloaded archive kept alive until verification and extraction finish.
pub struct DownloadedUpdate {
    _workspace: DownloadWorkspace,
    archive_path: PathBuf,
}

impl DownloadedUpdate {
    /// Path to the downloaded app zip inside the temporary workspace.
    pub fn archive_path(&self) -> &Path {
        &self.archive_path
    }
}

/// Download the app zip named by `manifest` into a private temporary folder.
pub fn download_update(manifest: &UpdateManifest) -> Result<DownloadedUpdate, String> {
    // Verify the signed manifest before touching the network, and only fetch
    // from the canonical GitHub release asset URL.
    manifest.verify_signature()?;
    validate_download_url(&manifest.download_url, &manifest.version)?;
    let workspace = DownloadWorkspace::create()?;
    let archive_path = workspace.path.join("Vantage-update.zip");
    let args = curl_download_args(&manifest.download_url, &archive_path)?;
    run_system_command("curl", &args)
        .map_err(|error| format!("could not download the update: {error}"))?;
    let metadata = ensure_regular_file(&archive_path, "downloaded update archive")
        .map_err(|error| format!("the downloaded update archive is missing: {error}"))?;
    if metadata.len() == 0 {
        return Err("the downloaded update archive is empty".to_string());
    }
    if metadata.len() > MAX_ARCHIVE_BYTES {
        return Err("the downloaded update archive is unexpectedly large".to_string());
    }
    Ok(DownloadedUpdate {
        _workspace: workspace,
        archive_path,
    })
}

/// A verified, validated bundle extracted beside the current app and ready to
/// swap in. Dropping it cleans up the staging folder.
pub struct PreparedUpdate {
    current_app: PathBuf,
    staged_app: PathBuf,
    stage_dir: PathBuf,
}

impl PreparedUpdate {
    /// The validated new bundle waiting in the staging folder.
    #[cfg(test)]
    pub fn staged_app(&self) -> &Path {
        &self.staged_app
    }
}

impl Drop for PreparedUpdate {
    fn drop(&mut self) {
        remove_path_no_follow(&self.stage_dir);
    }
}

/// Verify, extract, validate and stage a downloaded archive.
///
/// The staging folder is a fresh private directory next to `current_app`, so
/// the later swap is a same-volume rename rather than a cross-volume copy.
pub fn install_archive_with_key(
    manifest: &UpdateManifest,
    archive_path: &Path,
    current_app: &Path,
    public_key_base64: &str,
    runner: &dyn CommandRunner,
) -> Result<PreparedUpdate, String> {
    // Strict order: signature, then SHA-256, then archive/tree validation.
    verify_download_with_key(manifest, archive_path, public_key_base64)?;
    if !is_real_directory(current_app) {
        return Err(format!(
            "the current Vantage bundle was not found at {}",
            current_app.display()
        ));
    }
    let parent = current_app.parent().ok_or_else(|| {
        format!(
            "{} has no parent folder to stage an update in.",
            current_app.display()
        )
    })?;
    let canonical_parent = parent.canonicalize().map_err(|error| {
        format!(
            "could not resolve the app's folder {}: {error}",
            parent.display()
        )
    })?;
    let canonical_app = current_app.canonicalize().map_err(|error| {
        format!(
            "could not resolve the current app bundle {}: {error}",
            current_app.display()
        )
    })?;
    if canonical_app.parent() != Some(canonical_parent.as_path()) {
        return Err("the current app bundle is not in its expected folder".to_string());
    }
    let stage_dir = create_unique_dir(parent, STAGE_PREFIX)?;
    let staged = (|| -> Result<PreparedUpdate, String> {
        validate_zip_archive(archive_path)?;
        runner.run("ditto", &ditto_extract_args(archive_path, &stage_dir)?)?;
        validate_extracted_tree(&stage_dir)?;
        let extracted_app = find_extracted_app(&stage_dir)?;
        validate_bundle_metadata(&stage_dir, &extracted_app, &manifest.version)?;
        runner.run("codesign", &codesign_verify_args(&extracted_app)?)?;
        Ok(PreparedUpdate {
            current_app: current_app.to_path_buf(),
            staged_app: extracted_app,
            stage_dir: stage_dir.clone(),
        })
    })();
    if staged.is_err() {
        remove_path_no_follow(&stage_dir);
    }
    staged
}

/// [`install_archive_with_key`] using the public key embedded in the app.
pub fn install_archive(
    manifest: &UpdateManifest,
    archive_path: &Path,
    current_app: &Path,
    runner: &dyn CommandRunner,
) -> Result<PreparedUpdate, String> {
    install_archive_with_key(
        manifest,
        archive_path,
        current_app,
        UPDATE_PUBLIC_KEY_BASE64,
        runner,
    )
}

fn find_extracted_app(stage_dir: &Path) -> Result<PathBuf, String> {
    let mut apps = Vec::new();
    let entries = fs::read_dir(stage_dir).map_err(|error| {
        format!(
            "could not inspect the extracted update at {}: {error}",
            stage_dir.display()
        )
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_app_name = path.extension().is_some_and(|extension| extension == "app");
        if is_app_name && is_real_directory(&path) {
            apps.push(path);
        }
    }
    match apps.len() {
        0 => Err("the downloaded archive did not contain a Vantage.app bundle".to_string()),
        1 => Ok(apps.remove(0)),
        _ => Err("the downloaded archive contained more than one .app bundle".to_string()),
    }
}

/// Result of moving the staged bundle into place.
#[derive(Debug)]
pub struct SwapOutcome {
    /// The app bundle path now holding the new version.
    pub app_path: PathBuf,
    /// Previous bundle moved aside; delete it after verifying the swap.
    pub backup_path: Option<PathBuf>,
}

/// Atomically swap the staged bundle into the running app's location.
///
/// The old bundle is renamed to a unique hidden sibling first. If moving the
/// new bundle in fails, the rename is reversed so the current app remains in
/// place; if even the rollback fails, the backup path is named in the error.
pub fn swap_staged_app(staged_app: &Path, current_app: &Path) -> Result<SwapOutcome, String> {
    swap_staged_app_with(staged_app, current_app, &mut |from, to| {
        fs::rename(from, to)
    })
}

fn swap_staged_app_with(
    staged_app: &Path,
    current_app: &Path,
    rename: &mut dyn FnMut(&Path, &Path) -> io::Result<()>,
) -> Result<SwapOutcome, String> {
    if !is_real_directory(staged_app) {
        return Err(format!(
            "the staged update bundle is missing at {}",
            staged_app.display()
        ));
    }
    if !is_real_directory(current_app) {
        return Err(format!(
            "the current Vantage bundle is missing at {}",
            current_app.display()
        ));
    }
    let parent = current_app.parent().ok_or_else(|| {
        format!(
            "{} has no parent folder to install into.",
            current_app.display()
        )
    })?;
    let canonical_parent = parent.canonicalize().map_err(|error| {
        format!(
            "could not resolve the app's folder {}: {error}",
            parent.display()
        )
    })?;
    let canonical_current = current_app.canonicalize().map_err(|error| {
        format!(
            "could not resolve the current app bundle {}: {error}",
            current_app.display()
        )
    })?;
    let canonical_staged = staged_app.canonicalize().map_err(|error| {
        format!(
            "could not resolve the staged update bundle {}: {error}",
            staged_app.display()
        )
    })?;
    if canonical_current.parent() != Some(canonical_parent.as_path()) {
        return Err("the current app bundle is not in its expected folder".to_string());
    }
    if !canonical_staged.starts_with(&canonical_parent) {
        return Err("the staged bundle is not on the same volume as the running app".to_string());
    }
    let backup = unique_child_path(parent, BACKUP_PREFIX);
    rename(current_app, &backup).map_err(|error| {
        format!(
            "could not move the current Vantage.app aside at {} ({error}). Close any other \
             copy or move Vantage to a folder you can write to.",
            current_app.display()
        )
    })?;
    if let Err(move_error) = rename(staged_app, current_app) {
        return match rename(&backup, current_app) {
            Ok(()) => Err(format!(
                "could not install the new Vantage.app ({move_error}). The previous version \
                 was restored."
            )),
            Err(rollback_error) => Err(format!(
                "could not install the new Vantage.app ({move_error}). Restoring the previous \
                 version also failed ({rollback_error}); it is preserved at {}.",
                backup.display()
            )),
        };
    }
    Ok(SwapOutcome {
        app_path: current_app.to_path_buf(),
        backup_path: Some(backup),
    })
}

/// Finish installing a validated and staged update by swapping it into place
/// and deleting the backup (or leaving it for the next launch's cleanup).
pub fn install_prepared(prepared: PreparedUpdate) -> Result<InstalledUpdate, String> {
    let outcome = swap_staged_app(&prepared.staged_app, &prepared.current_app)?;
    if let Some(backup) = &outcome.backup_path {
        remove_path_no_follow(backup);
    }
    Ok(InstalledUpdate {
        app_path: outcome.app_path,
    })
}

/// The app bundle now holding the new version.
pub struct InstalledUpdate {
    pub app_path: PathBuf,
}

/// Remove leftover staging/backup folders next to the running app from an
/// interrupted update.
pub fn cleanup_stale_update_artifacts() {
    let Ok(app) = current_app_bundle() else {
        return;
    };
    let Some(parent) = app.parent() else {
        return;
    };
    cleanup_stale_in(parent);
}

/// Remove leftover staging/backup folders in `parent`. Best effort: a folder
/// being used by another process simply stays until the next launch. Symlinks
/// are unlinked without being followed.
pub fn cleanup_stale_in(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(STAGE_PREFIX) || name.starts_with(BACKUP_PREFIX) {
            remove_path_no_follow(&entry.path());
        }
    }
}

/// Launch the freshly installed bundle as a new instance.
pub fn relaunch_app(app_path: &Path) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app_path;
        Err("Relaunching Vantage after an update is only supported on macOS.".to_string())
    }
    #[cfg(target_os = "macos")]
    {
        if !is_real_directory(app_path) {
            return Err(format!(
                "the updated app bundle is missing at {}",
                app_path.display()
            ));
        }
        let args = open_relaunch_args(app_path)?;
        run_system_command("open", &args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    use base64::engine::general_purpose::STANDARD as B64;
    use ed25519_dalek::{Signer as _, SigningKey};

    const TEST_SEED: [u8; 32] = [7u8; 32];

    fn test_keypair() -> (SigningKey, String) {
        let signing_key = SigningKey::from_bytes(&TEST_SEED);
        let public_key = B64.encode(signing_key.verifying_key().to_bytes());
        (signing_key, public_key)
    }

    fn manifest_for(version: &str, archive_bytes: &[u8], key: &SigningKey) -> UpdateManifest {
        let download_url = format!(
            "https://github.com/beingbalveer/Vantage/releases/download/v{version}/Vantage_{version}_universal.app.zip"
        );
        let sha256 = sha256_bytes(archive_bytes);
        let payload = manifest_payload(version, &download_url, &sha256);
        let signature = B64.encode(key.sign(payload.as_bytes()).to_bytes());
        UpdateManifest {
            version: SemVer::parse(version).unwrap(),
            pub_date: "2026-12-23T00:00:00Z".to_string(),
            download_url,
            sha256,
            signature,
        }
    }

    fn manifest_json(manifest: &UpdateManifest) -> String {
        serde_json::json!({
            "version": manifest.version.to_string(),
            "pub_date": manifest.pub_date,
            "download_url": manifest.download_url,
            "sha256": manifest.sha256,
            "signature": manifest.signature,
            "extra_field": "ignored",
        })
        .to_string()
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "vantage_updater_{name}_{}_{}",
            std::process::id(),
            unique_suffix()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_bundle(app: &Path, bundle_id: &str, version: &str) {
        let contents = app.join("Contents");
        fs::create_dir_all(&contents).unwrap();
        fs::write(
            contents.join("Info.plist"),
            format!(
                "<plist><dict>\
                 <key>CFBundleIdentifier</key><string>{bundle_id}</string>\
                 <key>CFBundleShortVersionString</key><string>{version}</string>\
                 </dict></plist>"
            ),
        )
        .unwrap();
        fs::write(contents.join("marker"), version).unwrap();
    }

    /// Build a small stored-zip archive for tests. `mode` is the Unix file
    /// mode placed in the central directory's external attributes.
    fn stored_zip(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
        let mut output = Vec::new();
        let mut central = Vec::new();
        for (name, data, mode) in entries {
            let local_offset = output.len() as u32;
            output.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            output.extend_from_slice(&20u16.to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(&0u32.to_le_bytes());
            output.extend_from_slice(&(data.len() as u32).to_le_bytes());
            output.extend_from_slice(&(data.len() as u32).to_le_bytes());
            output.extend_from_slice(&(name.len() as u16).to_le_bytes());
            output.extend_from_slice(&0u16.to_le_bytes());
            output.extend_from_slice(name.as_bytes());
            output.extend_from_slice(data);

            central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            central.extend_from_slice(&0x031Eu16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(name.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&(mode << 16).to_le_bytes());
            central.extend_from_slice(&local_offset.to_le_bytes());
            central.extend_from_slice(name.as_bytes());
        }
        let cd_offset = output.len() as u32;
        output.extend_from_slice(&central);
        output.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        output.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        output.extend_from_slice(&(central.len() as u32).to_le_bytes());
        output.extend_from_slice(&cd_offset.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
        output
    }

    fn valid_zip() -> Vec<u8> {
        stored_zip(&[
            ("Vantage.app/", &[], 0o040755),
            ("Vantage.app/Contents/", &[], 0o040755),
            ("Vantage.app/Contents/Info.plist", b"<plist/>", 0o100644),
        ])
    }

    #[test]
    fn manifest_parses_and_round_trips_through_json() {
        let (key, _) = test_keypair();
        let manifest = manifest_for("0.8.0", b"archive", &key);
        let parsed = UpdateManifest::parse(&manifest_json(&manifest)).expect("valid manifest");
        assert_eq!(parsed, manifest);
        assert_eq!(parsed.to_string(), "0.8.0");
        assert_eq!(
            parsed.payload(),
            format!("0.8.0\n{}\n{}", manifest.download_url, manifest.sha256)
        );
        assert_eq!(
            manifest_payload("0.8.0", "https://example.com/a.zip", "abc"),
            "0.8.0\nhttps://example.com/a.zip\nabc"
        );
    }

    #[test]
    fn manifest_rejects_malformed_fields() {
        let (key, _) = test_keypair();
        let base = manifest_for("0.8.0", b"archive", &key);
        let base_json = serde_json::to_value(serde_json::json!({
            "version": base.version.to_string(),
            "pub_date": base.pub_date,
            "download_url": base.download_url,
            "sha256": base.sha256,
            "signature": base.signature,
        }))
        .unwrap();

        let mutate = |key: &str, new_value: serde_json::Value| {
            let mut value = base_json.clone();
            value[key] = new_value;
            value.to_string()
        };

        for (label, json) in [
            ("missing field", r#"{"version":"0.8.0"}"#.to_string()),
            ("not json", "not json".to_string()),
            ("leading v", mutate("version", serde_json::json!("v0.8.0"))),
            ("bad semver", mutate("version", serde_json::json!("nightly"))),
            (
                "build metadata",
                mutate("version", serde_json::json!("0.8.0+build")),
            ),
            ("empty date", mutate("pub_date", serde_json::json!("  "))),
            (
                "bad date",
                mutate("pub_date", serde_json::json!("yesterday")),
            ),
            (
                "non-utc date",
                mutate("pub_date", serde_json::json!("2026-12-23T00:00:00+02:00")),
            ),
            (
                "insecure url",
                mutate(
                    "download_url",
                    serde_json::json!("http://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
                ),
            ),
            (
                "evil host",
                mutate(
                    "download_url",
                    serde_json::json!("https://evil.example/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
                ),
            ),
            (
                "wrong asset",
                mutate(
                    "download_url",
                    serde_json::json!("https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/other.zip"),
                ),
            ),
            (
                "leading dash url",
                mutate(
                    "download_url",
                    serde_json::json!("-o https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
                ),
            ),
            ("short hash", mutate("sha256", serde_json::json!("abc"))),
            (
                "uppercase hash",
                mutate("sha256", serde_json::json!("A".repeat(64))),
            ),
            (
                "non-hex hash",
                mutate("sha256", serde_json::json!("z".repeat(64))),
            ),
            (
                "bad base64",
                mutate("signature", serde_json::json!("not base64!")),
            ),
            (
                "short signature",
                mutate("signature", serde_json::json!(B64.encode([0u8; 12]))),
            ),
        ] {
            assert!(
                UpdateManifest::parse(&json).is_err(),
                "{label} must be rejected"
            );
        }
    }

    #[test]
    fn manifest_signature_verifies_and_rejects_tampering() {
        let (key, public_key) = test_keypair();
        let manifest = manifest_for("0.8.0", b"archive", &key);
        verify_manifest_signature(&manifest, &public_key).expect("valid signature");

        let mut changed_url = manifest.clone();
        changed_url.download_url =
            "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/other.zip".into();
        assert!(verify_manifest_signature(&changed_url, &public_key).is_err());

        let mut changed_hash = manifest.clone();
        changed_hash.sha256 = "b".repeat(64);
        assert!(verify_manifest_signature(&changed_hash, &public_key).is_err());

        let mut changed_version = manifest.clone();
        changed_version.version = SemVer::parse("0.8.1").unwrap();
        assert!(verify_manifest_signature(&changed_version, &public_key).is_err());

        let mut changed_signature = manifest.clone();
        changed_signature.signature = B64.encode([0u8; 64]);
        assert!(verify_manifest_signature(&changed_signature, &public_key).is_err());

        let other_key = SigningKey::from_bytes(&[11u8; 32]);
        let other_public = B64.encode(other_key.verifying_key().to_bytes());
        assert!(verify_manifest_signature(&manifest, &other_public).is_err());

        assert!(verify_manifest_signature(&manifest, "not base64").is_err());

        // The embedded release key is a valid Ed25519 point and does not verify
        // a manifest signed by the throwaway test key.
        let embedded: [u8; 32] = decode_fixed(UPDATE_PUBLIC_KEY_BASE64, "key").unwrap();
        assert!(VerifyingKey::from_bytes(&embedded).is_ok());
        assert!(manifest.verify_signature().is_err());
    }

    #[test]
    fn sha256_matches_known_vector_and_streams_files_identically() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let dir = temp_dir("sha");
        let path = dir.join("data.bin");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(sha256_file(&path).unwrap(), sha256_bytes(b"abc"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn download_urls_are_restricted_to_canonical_github_release_assets() {
        let version = SemVer::parse("0.8.0").unwrap();
        let canonical = "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip";
        validate_download_url(canonical, &version).expect("canonical release URL");

        let object = "https://objects.githubusercontent.com/github-production-release-asset-2e65be/1/2/Vantage_0.8.0_universal.app.zip?X-Amz-Signature=abc";
        validate_download_url(object, &version).expect("GitHub object URL");

        for (label, url) in [
            ("http", "http://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("other host", "https://github.com.evil.example/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("suffix host", "https://evilgithubusercontent.com/Vantage_0.8.0_universal.app.zip"),
            ("other repo", "https://github.com/attacker/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("other version path", "https://github.com/beingbalveer/Vantage/releases/download/v0.7.0/Vantage_0.8.0_universal.app.zip"),
            ("wrong filename", "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.dmg"),
            ("query on github", "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip?token=1"),
            ("userinfo", "https://user:pass@github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("port", "https://github.com:443/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("leading dash", "-https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("whitespace", " https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip"),
            ("control", "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip\n"),
            ("backslash", "https://github.com\\@evil.example/Vantage_0.8.0_universal.app.zip"),
            ("traversal", "https://objects.githubusercontent.com/../Vantage_0.8.0_universal.app.zip"),
            ("wrong object name", "https://objects.githubusercontent.com/github-production-release-asset/1/2/evil.zip"),
        ] {
            assert!(
                validate_download_url(url, &version).is_err(),
                "{label} must be rejected"
            );
        }
    }

    #[test]
    fn manifest_asset_urls_are_restricted_to_expected_assets() {
        let tag = "v0.8.0";
        validate_manifest_asset_url(
            "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/latest.json",
            tag,
        )
        .expect("canonical manifest asset");
        validate_manifest_asset_url(
            "https://objects.githubusercontent.com/github-production-release-asset/1/latest.json?x=1",
            tag,
        )
        .expect("GitHub object manifest asset");

        for (label, url, tag) in [
            (
                "evil host",
                "https://evil.example/beingbalveer/Vantage/releases/download/v0.8.0/latest.json",
                "v0.8.0",
            ),
            (
                "other asset",
                "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/other.json",
                "v0.8.0",
            ),
            (
                "other tag",
                "https://github.com/beingbalveer/Vantage/releases/download/v0.7.0/latest.json",
                "v0.8.0",
            ),
            (
                "query",
                "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/latest.json?x=1",
                "v0.8.0",
            ),
            (
                "insecure",
                "http://github.com/beingbalveer/Vantage/releases/download/v0.8.0/latest.json",
                "v0.8.0",
            ),
            (
                "unsafe tag",
                "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/latest.json",
                "../v0.8.0",
            ),
            (
                "leading dash url",
                "-https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/latest.json",
                "v0.8.0",
            ),
        ] {
            assert!(
                validate_manifest_asset_url(url, tag).is_err(),
                "{label} must be rejected"
            );
        }
    }

    #[test]
    fn curl_and_tool_command_builders_reject_argument_injection() {
        let archive = Path::new("/tmp/Vantage-update.zip");
        let destination = Path::new("/Applications/.vantage-update-stage-1");
        let app = Path::new("/Applications/Vantage.app");
        let url = "https://github.com/beingbalveer/Vantage/releases/download/v0.8.0/Vantage_0.8.0_universal.app.zip";

        let curl = curl_download_args(url, archive).unwrap();
        assert_eq!(curl.first().map(String::as_str), Some("--disable"));
        assert!(curl.windows(2).any(|pair| pair == ["--proto", "=https"]));
        assert!(curl
            .windows(2)
            .any(|pair| pair == ["--proto-redir", "=https"]));
        assert!(curl
            .windows(2)
            .any(|pair| pair == ["--output", "/tmp/Vantage-update.zip"]));
        assert!(curl.windows(2).any(|pair| pair == ["--max-time", "600"]));
        assert!(curl.windows(2).any(|pair| pair == ["--retry", "3"]));
        assert!(curl
            .windows(2)
            .any(|pair| pair == ["--header", "User-Agent: Vantage"]));
        let joined = curl.join(" ").to_ascii_lowercase();
        assert!(!joined.contains("authorization"), "{joined}");
        assert!(!joined.contains("token"), "{joined}");

        let text = curl_text_args(
            "https://api.github.com/repos/beingbalveer/Vantage/releases?per_page=20",
            "10",
            "application/vnd.github+json",
        )
        .unwrap();
        assert_eq!(text.first().map(String::as_str), Some("--disable"));
        assert!(text.windows(2).any(|pair| pair == ["--proto", "=https"]));
        let redirect = curl_redirect_args(
            "https://github.com/beingbalveer/Vantage/releases/latest",
            "10",
        )
        .unwrap();
        assert!(redirect
            .windows(2)
            .any(|pair| pair == ["--output", "/dev/null"]));

        assert!(curl_download_args("--config /tmp/evil", archive).is_err());
        assert!(curl_download_args("https://evil.example/x.zip", archive).is_err());
        assert!(curl_download_args(url, Path::new("-o/tmp/evil")).is_err());
        assert!(curl_text_args("https://evil.example/feed", "10", "application/json").is_err());
        assert!(curl_text_args("https://api.github.com/other", "10", "application/json").is_err());
        assert!(curl_text_args("--url", "10", "application/json").is_err());
        assert!(curl_text_args(
            "https://api.github.com/repos/beingbalveer/Vantage/releases",
            "10",
            "application/json\r\nAuthorization: secret"
        )
        .is_err());
        assert!(run_system_command("sh", &["-c".to_string(), "echo pwned".to_string()]).is_err());

        assert_eq!(
            ditto_extract_args(archive, destination).unwrap(),
            vec![
                "-x",
                "-k",
                "/tmp/Vantage-update.zip",
                "/Applications/.vantage-update-stage-1"
            ]
        );
        assert_eq!(
            codesign_verify_args(app).unwrap(),
            vec![
                "--verify",
                "--deep",
                "--strict",
                "/Applications/Vantage.app"
            ]
        );
        assert_eq!(
            open_relaunch_args(app).unwrap(),
            vec!["-n", "/Applications/Vantage.app"]
        );
        assert!(ditto_extract_args(Path::new("-x"), destination).is_err());
        assert!(codesign_verify_args(Path::new("--all")).is_err());
        assert!(open_relaunch_args(Path::new("-a")).is_err());
    }

    #[test]
    fn executable_path_resolves_to_the_enclosing_app_bundle() {
        let bundled = app_bundle_path_from_executable(Path::new(
            "/Applications/Vantage.app/Contents/MacOS/vantage",
        ))
        .unwrap();
        assert_eq!(bundled, PathBuf::from("/Applications/Vantage.app"));

        let missing = app_bundle_path_from_executable(Path::new("/usr/local/bin/vantage"))
            .expect_err("an unbundled binary has no .app");
        assert!(missing.contains(".app"), "{missing}");

        let translocated = app_bundle_path_from_executable(Path::new(
            "/private/var/folders/ab/T/AppTranslocation/1234/d/Vantage.app/Contents/MacOS/vantage",
        ))
        .expect_err("translocated apps cannot be replaced in place");
        assert!(translocated.contains("translocated"), "{translocated}");
    }

    #[test]
    fn plist_reading_and_bundle_metadata_validation() {
        let dir = temp_dir("plist");
        let app = dir.join("Vantage.app");
        write_bundle(&app, EXPECTED_BUNDLE_ID, "0.8.0");
        let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
        assert_eq!(
            plist_value(&plist, "CFBundleIdentifier").as_deref(),
            Some(EXPECTED_BUNDLE_ID)
        );
        assert_eq!(plist_value(&plist, "Missing"), None);

        let expected = SemVer::parse("0.8.0").unwrap();
        validate_bundle_metadata(&dir, &app, &expected).expect("matching bundle");

        let wrong_version = dir.join("Old.app");
        write_bundle(&wrong_version, EXPECTED_BUNDLE_ID, "0.7.0");
        let error = validate_bundle_metadata(&dir, &wrong_version, &expected).unwrap_err();
        assert!(error.contains("version 0.7.0"), "{error}");

        let wrong_id = dir.join("Other.app");
        write_bundle(&wrong_id, "com.example.other", "0.8.0");
        let error = validate_bundle_metadata(&dir, &wrong_id, &expected).unwrap_err();
        assert!(error.contains("unexpected identifier"), "{error}");

        let missing = dir.join("Missing.app");
        assert!(validate_bundle_metadata(&dir, &missing, &expected).is_err());

        let escaping = dir.join("nested").join("Escape.app");
        write_bundle(&escaping, EXPECTED_BUNDLE_ID, "0.8.0");
        assert!(validate_bundle_metadata(&dir, &escaping, &expected).is_err());

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn zip_validation_rejects_traversal_symlinks_and_unexpected_layout() {
        let dir = temp_dir("zip");
        let write = |name: &str, bytes: Vec<u8>| {
            let path = dir.join(name);
            fs::write(&path, bytes).unwrap();
            path
        };

        let good = write("good.zip", valid_zip());
        validate_zip_archive(&good).expect("valid archive");

        let cases: Vec<(&str, Vec<u8>)> = vec![
            (
                "parent traversal",
                stored_zip(&[("../evil", b"x", 0o100644)]),
            ),
            (
                "nested traversal",
                stored_zip(&[
                    ("Vantage.app/Contents/Info.plist", b"x", 0o100644),
                    ("Vantage.app/../../evil", b"x", 0o100644),
                ]),
            ),
            (
                "absolute path",
                stored_zip(&[("/tmp/evil", b"x", 0o100644)]),
            ),
            (
                "backslash",
                stored_zip(&[("Vantage.app\\..\\evil", b"x", 0o100644)]),
            ),
            (
                "symlink",
                stored_zip(&[
                    ("Vantage.app/Contents/Info.plist", b"x", 0o100644),
                    ("Vantage.app/link", b"/etc/passwd", 0o120777),
                ]),
            ),
            ("fifo", stored_zip(&[("Vantage.app/fifo", b"", 0o010644)])),
            (
                "outside app",
                stored_zip(&[("Other.app/Contents/Info.plist", b"x", 0o100644)]),
            ),
            (
                "duplicate case-insensitive",
                stored_zip(&[
                    ("Vantage.app/Contents/Info.plist", b"x", 0o100644),
                    ("Vantage.app/contents/info.plist", b"y", 0o100644),
                ]),
            ),
            ("empty archive", stored_zip(&[])),
        ];
        for (index, (label, bytes)) in cases.into_iter().enumerate() {
            let path = write(&format!("bad-{index}.zip"), bytes);
            assert!(
                validate_zip_archive(&path).is_err(),
                "{label} must be rejected"
            );
        }

        let not_zip = write("not.zip", b"definitely not a zip".to_vec());
        assert!(validate_zip_archive(&not_zip).is_err());

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn extracted_tree_validation_rejects_symlinks_and_escapes() {
        let dir = temp_dir("tree");
        let root = dir.join("stage");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(root.join("Vantage.app/Contents")).unwrap();
        fs::write(root.join("Vantage.app/Contents/Info.plist"), "x").unwrap();
        validate_extracted_tree(&root).expect("clean tree");

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("outside"), root.join("Vantage.app/Contents/link"))
                .unwrap();
            let error = validate_extracted_tree(&root).unwrap_err();
            assert!(error.contains("symbolic link"), "{error}");
        }

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn private_staging_directories_use_mode_0700() {
        let dir = temp_dir("perms");
        let stage = create_unique_dir(&dir, STAGE_PREFIX).expect("staging dir");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&stage).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "staging folder must be private");
        }
        let workspace = DownloadWorkspace::create().expect("download workspace");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&workspace.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "download folder must be private");
        }
        drop(workspace);
        fs::remove_dir_all(&dir).ok();
    }

    struct FakeRunner {
        calls: RefCell<Vec<String>>,
        bundle_id: String,
        bundle_version: String,
        create_bundle: bool,
        create_symlink: bool,
        fail_codesign: bool,
    }

    impl FakeRunner {
        fn new(version: &str) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                bundle_id: EXPECTED_BUNDLE_ID.to_string(),
                bundle_version: version.to_string(),
                create_bundle: true,
                create_symlink: false,
                fail_codesign: false,
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.borrow().clone()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, program: &str, args: &[String]) -> Result<(), String> {
            self.calls
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            match program {
                "ditto" => {
                    if self.create_bundle {
                        let destination = PathBuf::from(args.last().expect("destination"));
                        let app = destination.join("Vantage.app");
                        write_bundle(&app, &self.bundle_id, &self.bundle_version);
                        if self.create_symlink {
                            #[cfg(unix)]
                            std::os::unix::fs::symlink("/etc/passwd", app.join("Contents/escape"))
                                .map_err(|error| format!("could not make symlink: {error}"))?;
                        }
                    }
                    Ok(())
                }
                "codesign" => {
                    if self.fail_codesign {
                        Err("codesign failed: code object is not signed at all".to_string())
                    } else {
                        Ok(())
                    }
                }
                _ => Ok(()),
            }
        }
    }

    #[test]
    fn archive_installation_stages_and_validates_the_bundle() {
        let dir = temp_dir("stage_ok");
        let current_app = dir.join("Vantage.app");
        write_bundle(&current_app, EXPECTED_BUNDLE_ID, "0.7.0");
        let archive_bytes = valid_zip();
        let archive = dir.join("update.zip");
        fs::write(&archive, &archive_bytes).unwrap();
        let (key, public_key) = test_keypair();
        let manifest = manifest_for("0.8.0", &archive_bytes, &key);
        let runner = FakeRunner::new("0.8.0");

        let prepared =
            install_archive_with_key(&manifest, &archive, &current_app, &public_key, &runner)
                .expect("archive validates and stages");
        let stage_dir = prepared.stage_dir.clone();
        assert_eq!(prepared.staged_app(), stage_dir.join("Vantage.app"));
        assert_eq!(stage_dir.parent(), Some(dir.as_path()));
        assert!(prepared.staged_app().is_dir());
        let calls = runner.calls();
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].starts_with("ditto -x -k "), "{calls:?}");
        assert!(
            calls[1].starts_with("codesign --verify --deep --strict "),
            "{calls:?}"
        );
        drop(prepared);
        assert!(
            !stage_dir.exists(),
            "dropping the prepared update cleans its stage folder"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn archive_installation_rejects_bad_hash_signature_bundle_layout_and_codesign() {
        let dir = temp_dir("stage_errors");
        let current_app = dir.join("Vantage.app");
        write_bundle(&current_app, EXPECTED_BUNDLE_ID, "0.7.0");
        let archive_bytes = valid_zip();
        let archive = dir.join("update.zip");
        fs::write(&archive, &archive_bytes).unwrap();
        let (key, public_key) = test_keypair();
        let manifest = manifest_for("0.8.0", &archive_bytes, &key);

        let mut bad_hash = manifest.clone();
        bad_hash.sha256 = sha256_bytes(b"different-bytes");
        // Re-sign so the signature is valid and the hash check is what fails.
        let bad_hash_payload = manifest_payload(
            &bad_hash.version.to_string(),
            &bad_hash.download_url,
            &bad_hash.sha256,
        );
        bad_hash.signature = B64.encode(key.sign(bad_hash_payload.as_bytes()).to_bytes());
        let runner = FakeRunner::new("0.8.0");
        let error =
            install_archive_with_key(&bad_hash, &archive, &current_app, &public_key, &runner)
                .err()
                .expect("hash mismatch must fail");
        assert!(error.contains("SHA-256"), "{error}");
        assert!(
            runner.calls().is_empty(),
            "nothing runs before verification"
        );

        let wrong_key = B64.encode(
            SigningKey::from_bytes(&[11u8; 32])
                .verifying_key()
                .to_bytes(),
        );
        let runner = FakeRunner::new("0.8.0");
        let error =
            install_archive_with_key(&manifest, &archive, &current_app, &wrong_key, &runner)
                .err()
                .expect("signature mismatch must fail");
        assert!(error.contains("signature"), "{error}");
        assert!(runner.calls().is_empty());

        // A malicious archive is rejected before ditto runs.
        let evil_bytes = stored_zip(&[
            ("Vantage.app/Contents/Info.plist", b"x", 0o100644),
            ("Vantage.app/../../../escape", b"x", 0o100644),
        ]);
        let evil_archive = dir.join("evil.zip");
        fs::write(&evil_archive, &evil_bytes).unwrap();
        let evil_manifest = manifest_for("0.8.0", &evil_bytes, &key);
        let runner = FakeRunner::new("0.8.0");
        let error = install_archive_with_key(
            &evil_manifest,
            &evil_archive,
            &current_app,
            &public_key,
            &runner,
        )
        .err()
        .expect("traversal archive must fail");
        assert!(error.contains("unsafe path segment"), "{error}");
        assert!(
            runner.calls().is_empty(),
            "ditto must not run on evil archive"
        );

        let mut wrong_bundle = FakeRunner::new("0.8.0");
        wrong_bundle.bundle_id = "com.example.evil".to_string();
        let error = install_archive_with_key(
            &manifest,
            &archive,
            &current_app,
            &public_key,
            &wrong_bundle,
        )
        .err()
        .expect("wrong bundle id must fail");
        assert!(error.contains("unexpected identifier"), "{error}");
        assert_eq!(wrong_bundle.calls().len(), 1, "codesign is not reached");

        let wrong_version = FakeRunner::new("0.7.9");
        let error = install_archive_with_key(
            &manifest,
            &archive,
            &current_app,
            &public_key,
            &wrong_version,
        )
        .err()
        .expect("wrong version must fail");
        assert!(error.contains("version 0.7.9"), "{error}");

        let mut escaping_runner = FakeRunner::new("0.8.0");
        escaping_runner.create_symlink = true;
        let error = install_archive_with_key(
            &manifest,
            &archive,
            &current_app,
            &public_key,
            &escaping_runner,
        )
        .err()
        .expect("extracted symlink must fail");
        assert!(error.contains("symbolic link"), "{error}");

        let mut bad_codesign = FakeRunner::new("0.8.0");
        bad_codesign.fail_codesign = true;
        let error = install_archive_with_key(
            &manifest,
            &archive,
            &current_app,
            &public_key,
            &bad_codesign,
        )
        .err()
        .expect("codesign failure must fail");
        assert!(error.contains("codesign failed"), "{error}");

        let mut empty_archive = FakeRunner::new("0.8.0");
        empty_archive.create_bundle = false;
        let error = install_archive_with_key(
            &manifest,
            &archive,
            &current_app,
            &public_key,
            &empty_archive,
        )
        .err()
        .expect("missing bundle must fail");
        assert!(error.contains("did not contain"), "{error}");

        let leftover: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(STAGE_PREFIX)
            })
            .collect();
        assert!(leftover.is_empty(), "failed staging must not leave folders");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn install_prepared_swaps_bundles_and_cleans_up_stage_and_backup() {
        let dir = temp_dir("swap_ok");
        let current_app = dir.join("Vantage.app");
        write_bundle(&current_app, EXPECTED_BUNDLE_ID, "0.7.0");
        let stage_dir = dir.join(format!("{STAGE_PREFIX}test"));
        let staged_app = stage_dir.join("Vantage.app");
        write_bundle(&staged_app, EXPECTED_BUNDLE_ID, "0.8.0");

        let prepared = PreparedUpdate {
            current_app: current_app.clone(),
            staged_app: staged_app.clone(),
            stage_dir: stage_dir.clone(),
        };
        let installed = install_prepared(prepared).expect("swap succeeds");
        assert_eq!(installed.app_path, current_app);
        let plist = fs::read_to_string(current_app.join("Contents/Info.plist")).unwrap();
        assert!(
            plist.contains("<string>0.8.0</string>"),
            "the new bundle is in place: {plist}"
        );
        assert!(!stage_dir.exists(), "stage folder is cleaned");
        let artifacts: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.starts_with(BACKUP_PREFIX) || name.starts_with(STAGE_PREFIX)
            })
            .collect();
        assert!(artifacts.is_empty(), "backup and stage folders are gone");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn swap_restores_the_previous_bundle_when_the_new_one_cannot_move() {
        let dir = temp_dir("swap_rollback");
        let current_app = dir.join("Vantage.app");
        write_bundle(&current_app, EXPECTED_BUNDLE_ID, "0.7.0");
        let staged_app = dir.join("staged").join("Vantage.app");
        write_bundle(&staged_app, EXPECTED_BUNDLE_ID, "0.8.0");

        let mut calls = 0;
        let error = swap_staged_app_with(&staged_app, &current_app, &mut |from, to| {
            calls += 1;
            if calls == 2 {
                Err(io::Error::other("simulated move failure"))
            } else {
                fs::rename(from, to)
            }
        })
        .expect_err("swap reports the failure");
        assert!(error.contains("previous version was restored"), "{error}");
        let plist = fs::read_to_string(current_app.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("<string>0.7.0</string>"), "{plist}");
        assert!(staged_app.is_dir(), "the staged bundle was not consumed");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(BACKUP_PREFIX)
            })
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn swap_reports_a_preserved_backup_when_rollback_also_fails() {
        let dir = temp_dir("swap_rollback_fail");
        let current_app = dir.join("Vantage.app");
        write_bundle(&current_app, EXPECTED_BUNDLE_ID, "0.7.0");
        let staged_app = dir.join("staged").join("Vantage.app");
        write_bundle(&staged_app, EXPECTED_BUNDLE_ID, "0.8.0");

        let mut calls = 0;
        let error = swap_staged_app_with(&staged_app, &current_app, &mut |from, to| {
            calls += 1;
            match calls {
                1 => fs::rename(from, to),
                2 => Err(io::Error::other("simulated move failure")),
                _ => Err(io::Error::other("simulated rollback failure")),
            }
        })
        .expect_err("swap reports both failures");
        assert!(error.contains("preserved at"), "{error}");
        assert!(!current_app.exists());
        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(BACKUP_PREFIX)
            })
            .collect();
        assert_eq!(backups.len(), 1);
        let backup_plist =
            fs::read_to_string(backups[0].path().join("Contents/Info.plist")).unwrap();
        assert!(backup_plist.contains("<string>0.7.0</string>"));
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn swap_refuses_missing_bundles_and_staged_paths_outside_the_parent() {
        let dir = temp_dir("swap_missing");
        let current_app = dir.join("Vantage.app");
        write_bundle(&current_app, EXPECTED_BUNDLE_ID, "0.7.0");
        let missing = dir.join("Staged.app");
        assert!(swap_staged_app(&missing, &current_app)
            .unwrap_err()
            .contains("staged update bundle is missing"));
        assert!(swap_staged_app(&current_app, &missing)
            .unwrap_err()
            .contains("current Vantage bundle is missing"));

        let elsewhere = temp_dir("swap_elsewhere");
        let staged = elsewhere.join("Vantage.app");
        write_bundle(&staged, EXPECTED_BUNDLE_ID, "0.8.0");
        assert!(swap_staged_app(&staged, &current_app)
            .unwrap_err()
            .contains("same volume"));
        fs::remove_dir_all(&dir).ok();
        fs::remove_dir_all(&elsewhere).ok();
    }

    #[test]
    fn cleanup_stale_in_removes_only_update_artifacts_without_following_symlinks() {
        let dir = temp_dir("cleanup");
        let stage = dir.join(format!("{STAGE_PREFIX}123"));
        let backup = dir.join(format!("{BACKUP_PREFIX}456"));
        let app = dir.join("Vantage.app");
        fs::create_dir_all(&stage).unwrap();
        fs::create_dir_all(&backup).unwrap();
        fs::create_dir_all(&app).unwrap();
        let other = dir.join("notes.txt");
        fs::write(&other, "keep").unwrap();

        #[cfg(unix)]
        let outside = {
            let outside = temp_dir("cleanup_outside");
            fs::write(outside.join("victim.txt"), "keep").unwrap();
            let link = dir.join(format!("{STAGE_PREFIX}link"));
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            outside
        };

        cleanup_stale_in(&dir);
        assert!(!stage.exists());
        assert!(!backup.exists());
        assert!(app.is_dir());
        assert!(other.is_file());

        #[cfg(unix)]
        {
            assert!(!dir.join(format!("{STAGE_PREFIX}link")).exists());
            assert!(
                outside.join("victim.txt").is_file(),
                "cleanup must not follow symlinks"
            );
            fs::remove_dir_all(&outside).ok();
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn cleanup_ignores_unreadable_locations() {
        cleanup_stale_in(Path::new("/definitely/not/a/real/directory"));
    }
}
