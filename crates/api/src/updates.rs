//! Release checking for the self-updater: the latest GitHub release, which asset fits this
//! platform, and a download that is only kept when it matches the release's `SHA256SUMS.txt`.
//!
//! GitHub is asked without credentials (60 requests per hour per address are plenty for an update
//! check). Errors reuse [`ApiError`]: transport problems are `Network`, local file problems and
//! checksum mismatches are `Invalid` with a sentence that says what happened.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use log::{debug, warn};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ApiError;
use crate::http::{UrlRules, build_agent, error_from_response, open_download, read_capped, transport_error};

/// The checksum list every release carries, one `<sha256 hex>  <file name>` line per artifact.
pub const CHECKSUMS_FILE: &str = "SHA256SUMS.txt";
/// The update check is one small request; it should never hold up start-up for long.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest release description read (GitHub's own limit on a release body is 125 000 chars).
const MAX_RELEASE_JSON: u64 = 4 * 1024 * 1024;
/// How many of the newest releases a pre-release build looks through.
const RECENT_RELEASES: u32 = 20;
/// The largest checksum list read; a real one is a few hundred bytes.
const MAX_SUMS_BYTES: u64 = 1024 * 1024;
/// The largest installer accepted when the release does not state the asset's size.
const MAX_UPDATE_BYTES: u64 = 1024 * 1024 * 1024;

/// A downloadable file of a release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Asset {
    pub name: String,
    /// `browser_download_url`: `https://github.com/{owner}/{repo}/releases/download/{tag}/{name}`.
    pub url: String,
    /// Bytes, as GitHub reports them (0 = unknown).
    pub size: u64,
}

/// A published release.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Release {
    /// The git tag, e.g. `v1.2.0`.
    pub tag: String,
    /// The tag without its leading `v`, e.g. `1.2.0`.
    pub version: String,
    pub name: String,
    /// The release notes (Markdown).
    pub notes: String,
    /// The release's page, `https://github.com/{owner}/{repo}/releases/tag/{tag}`.
    pub html_url: String,
    pub published_at: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    body: Option<String>,
    html_url: String,
    published_at: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

/// The newest published release of `repo` (`owner/name`), or `None` when it has none. Drafts
/// are never offered. Pre-releases only with `prereleases` (a pre-release build, such as an
/// alpha, follows its channel; a stable build sees stable releases only): GitHub's "latest"
/// leaves them out, so then the newest of the recent releases is taken by version.
pub fn latest_release(repo: &str, user_agent: &str, prereleases: bool) -> Result<Option<Release>, ApiError> {
    if !is_repo_name(repo) {
        return Err(invalid(format!("\"{repo}\" is not a GitHub repository name (owner/name).")));
    }
    if prereleases {
        let url = format!("https://api.github.com/repos/{repo}/releases?per_page={RECENT_RELEASES}");
        let Some(bytes) = get_github(&url, user_agent)? else { return Ok(None) };
        let releases: Vec<GithubRelease> = serde_json::from_slice(&bytes).map_err(|error| ApiError::Decode(format!("GitHub releases: {error}")))?;
        return Ok(newest(releases, true));
    }
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    // 404: no published release yet (drafts and pre-releases do not count as "latest").
    let Some(bytes) = get_github(&url, user_agent)? else { return Ok(None) };
    let release: GithubRelease = serde_json::from_slice(&bytes).map_err(|error| ApiError::Decode(format!("GitHub release: {error}")))?;
    Ok(newest(vec![release], false))
}

/// The newest of `releases` by version: no drafts, no tags that are not versions, and
/// pre-releases only when `prereleases`.
fn newest(releases: Vec<GithubRelease>, prereleases: bool) -> Option<Release> {
    releases
        .into_iter()
        .filter(|release| !release.draft && (prereleases || !release.prerelease))
        .filter_map(|release| {
            let tag = release.tag_name.trim().to_owned();
            let version = semver::Version::parse(strip_v(&tag)).ok()?;
            Some((version, tag, release))
        })
        .max_by(|a, b| a.0.cmp_precedence(&b.0))
        .map(|(_, tag, release)| Release {
            version: strip_v(&tag).to_owned(),
            tag,
            name: release.name.unwrap_or_default(),
            notes: release.body.unwrap_or_default(),
            html_url: release.html_url,
            published_at: release.published_at.unwrap_or_default(),
            prerelease: release.prerelease,
            assets: release.assets.into_iter().map(|asset| Asset { name: asset.name, url: asset.browser_download_url, size: asset.size }).collect(),
        })
}

/// GETs a GitHub API document; `None` on 404. Rate limits become [`ApiError::RateLimited`].
fn get_github(url: &str, user_agent: &str) -> Result<Option<Vec<u8>>, ApiError> {
    let agent = build_agent(user_agent, CHECK_TIMEOUT);
    let mut response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .map_err(transport_error)?;
    let status = response.status().as_u16();
    debug!("GET {url} -> {status}");
    if status == 404 {
        return Ok(None);
    }
    if !response.status().is_success() {
        let headers = response.headers();
        // GitHub signals its hourly limit as 403 or 429 with remaining 0 and a reset time.
        let exhausted = headers.get("x-ratelimit-remaining").and_then(|value| value.to_str().ok()).is_some_and(|value| value.trim() == "0");
        let retry_after = headers.get("retry-after").and_then(|value| value.to_str().ok()).and_then(|value| value.trim().parse::<u64>().ok());
        let reset = headers.get("x-ratelimit-reset").and_then(|value| value.to_str().ok()).and_then(|value| value.trim().parse::<u64>().ok());
        let body = response.body_mut().with_config().limit(64 * 1024).lossy_utf8(true).read_to_string().unwrap_or_default();
        if exhausted || status == 429 {
            let wait = retry_after.or_else(|| reset.map(|reset| reset.saturating_sub(unix_now_secs()))).unwrap_or(60);
            return Err(ApiError::RateLimited { retry_after_secs: wait });
        }
        return Err(match error_from_response(status, &body, retry_after, "the release") {
            // "No API access" is about Supermachine plans; for GitHub it is just a refusal.
            ApiError::Forbidden(message) => ApiError::Server { status, message },
            other => other,
        });
    }
    response.body_mut().with_config().limit(MAX_RELEASE_JSON).read_to_vec().map(Some).map_err(transport_error)
}

/// Whether `version` is a pre-release (`0.2.0-alpha.1`): such a build is offered pre-releases.
pub fn is_prerelease(version: &str) -> bool {
    semver::Version::parse(strip_v(version)).is_ok_and(|version| !version.pre.is_empty())
}

/// Whether `candidate_tag` (`v1.3.0` or `1.3.0`) is a newer version than `current`. Build
/// metadata is ignored, a pre-release is older than its release, and anything that is not a
/// semantic version is never newer.
pub fn is_newer(current: &str, candidate_tag: &str) -> bool {
    match (semver::Version::parse(strip_v(current)), semver::Version::parse(strip_v(candidate_tag))) {
        (Ok(current), Ok(candidate)) => candidate.cmp_precedence(&current).is_gt(),
        _ => false,
    }
}

/// The release artifact for a platform (`os`/`arch` as in `std::env::consts`), or `None` when no
/// build is published for it.
pub fn asset_name_for(version: &str, os: &str, arch: &str) -> Option<String> {
    let version = strip_v(version);
    // The name becomes a file name in the download folder: no separators or other surprises.
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+')) {
        return None;
    }
    match (os, arch) {
        ("windows", "x86_64") => Some(format!("superimage-{version}-windows-x64.msi")),
        ("macos", _) => Some(format!("superimage-{version}-macos-universal.dmg")),
        ("linux", "x86_64" | "aarch64") => Some(format!("superimage-{version}-linux-{arch}.AppImage")),
        _ => None,
    }
}

/// The version a downloaded release file belongs to, from its name (as [`asset_name_for`] makes
/// them, also unfinished); `None` for any other file.
pub fn version_of_file(name: &str) -> Option<&str> {
    let name = name.strip_prefix('.').and_then(|name| name.strip_suffix(".part")).unwrap_or(name);
    let rest = name.strip_prefix("superimage-")?;
    ["-windows-x64.msi", "-macos-universal.dmg", "-linux-x86_64.AppImage", "-linux-aarch64.AppImage"].iter().find_map(|end| rest.strip_suffix(end))
}

/// What went wrong while asking GitHub ([`ApiError`]'s own words are about Supermachine).
pub fn explain(error: &ApiError) -> String {
    match error {
        ApiError::Network(why) => format!("GitHub could not be reached: {why}"),
        ApiError::NoAnswer(why) => format!("GitHub did not answer: {why}"),
        ApiError::Server { status, message } => format!("GitHub had a problem (HTTP {status}): {message}"),
        ApiError::RateLimited { retry_after_secs } => format!("GitHub asks to wait {} minute(s).", retry_after_secs.div_ceil(60).max(1)),
        ApiError::Decode(what) => format!("GitHub sent an answer this app does not understand: {what}"),
        other => other.to_string(),
    }
}

/// The lowercase SHA-256 the checksum list `sums` gives for `file_name`. Lines are
/// `<64 hex>  <name>` (`sha256sum` output, also with its `*` binary marker). `None` when the file
/// is missing, or listed twice with different sums.
pub fn expected_sha256(sums: &str, file_name: &str) -> Option<String> {
    let mut found: Option<String> = None;
    for line in sums.lines() {
        let line = line.trim();
        let Some((hash, name)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let name = name.trim_start();
        let name = name.strip_prefix('*').unwrap_or(name);
        if name != file_name || hash.len() != 64 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let hash = hash.to_ascii_lowercase();
        match &found {
            Some(earlier) if *earlier != hash => return None,
            _ => found = Some(hash),
        }
    }
    found
}

/// Downloads `asset_name` of `release` into `dest_dir` and keeps it only if its SHA-256 matches
/// the release's checksum list. Both files must come from the release's own download address on
/// github.com. On any failure no file is left behind (an older file of the same name stays). A
/// file that is there already and matches is not downloaded again.
pub fn download_verified(release: &Release, asset_name: &str, dest_dir: &Path, user_agent: &str) -> Result<PathBuf, ApiError> {
    check_file_name(asset_name)?;
    let repo = repo_from_html_url(&release.html_url)
        .ok_or_else(|| invalid("The release does not come from a GitHub repository page; the update was not downloaded.".into()))?;
    let prefix = format!("https://github.com/{repo}/releases/download/");
    let asset = release_asset(release, asset_name, &prefix)?;
    let sums_asset = release_asset(release, CHECKSUMS_FILE, &prefix)?;

    let agent = build_agent(user_agent, CHECK_TIMEOUT);
    let rules = UrlRules { allow_insecure: false, host_allowed: &is_github_host };
    let sums = read_capped(open_download(&agent, &sums_asset.url, &rules)?, MAX_SUMS_BYTES)?;
    let sums = String::from_utf8_lossy(&sums);
    let expected = expected_sha256(&sums, asset_name).ok_or_else(|| {
        invalid(format!("{CHECKSUMS_FILE} of release {} has no checksum for {asset_name}; the update was not downloaded.", release.tag))
    })?;

    let there = dest_dir.join(asset_name);
    if sha256_of(&there).is_ok_and(|found| found == expected) {
        return Ok(there);
    }

    // GitHub states each asset's size: anything longer is not the published file.
    let max = if asset.size > 0 { asset.size.min(MAX_UPDATE_BYTES) } else { MAX_UPDATE_BYTES };
    let response = open_download(&agent, &asset.url, &rules)?;
    if response.body().content_length().is_some_and(|length| length > max) {
        return Err(ApiError::TooLarge(max));
    }
    let reader = response.into_body().into_with_config().limit(max).reader();
    save_verified(reader, &expected, dest_dir, asset_name, max)
}

/// Writes `reader` to `dest_dir/file_name` through a temporary file, hashing on the way, and
/// renames it into place only if the SHA-256 equals `expected_hex`. On a mismatch, a read error
/// or more than `max_bytes`, the temporary file is removed and nothing else is touched.
pub fn save_verified(mut reader: impl Read, expected_hex: &str, dest_dir: &Path, file_name: &str, max_bytes: u64) -> Result<PathBuf, ApiError> {
    check_file_name(file_name)?;
    let expected = expected_hex.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(invalid(format!("The checksum for {file_name} is not a SHA-256; the update was not saved.")));
    }
    let target = dest_dir.join(file_name);
    let mut temp = TempFile { path: dest_dir.join(format!(".{file_name}.part")), renamed: false };
    let mut file = File::create(&temp.path).map_err(|error| local_error(dest_dir, &error))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut written: u64 = 0;
    loop {
        let read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            // A download's reader wraps ureq's own errors (size limit, timeout) in io::Error.
            Err(error) => return Err(transport_error(ureq::Error::from(error))),
        };
        written = written.saturating_add(read as u64);
        if written > max_bytes {
            return Err(ApiError::TooLarge(max_bytes));
        }
        let chunk = buffer.get(..read).unwrap_or_default();
        hasher.update(chunk);
        file.write_all(chunk).map_err(|error| local_error(dest_dir, &error))?;
    }
    file.sync_all().map_err(|error| local_error(dest_dir, &error))?;
    drop(file);
    let actual = to_hex(&hasher.finalize());
    if actual != expected {
        warn!("{file_name}: SHA-256 {actual} does not match the published {expected}");
        return Err(invalid(format!("The downloaded {file_name} does not match its published checksum and was deleted. Try again later.")));
    }
    std::fs::rename(&temp.path, &target).map_err(|error| local_error(dest_dir, &error))?;
    temp.renamed = true;
    Ok(target)
}

/// A temporary file that is removed when dropped, so every early return cleans up after itself.
struct TempFile {
    path: PathBuf,
    /// Set once the file became the real one.
    renamed: bool,
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.renamed
            && self.path.exists()
            && let Err(error) = std::fs::remove_file(&self.path)
        {
            warn!("could not remove {}: {error}", self.path.display());
        }
    }
}

fn release_asset<'a>(release: &'a Release, name: &str, prefix: &str) -> Result<&'a Asset, ApiError> {
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == name)
        .ok_or_else(|| invalid(format!("Release {} has no file {name}; the update was not downloaded.", release.tag)))?;
    let rest = asset.url.strip_prefix(prefix).unwrap_or_default();
    // Only the release's own download path: no other repository, no query, no `..` tricks.
    if rest.is_empty() || rest.contains("..") || rest.contains(['?', '#', '\\']) || rest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid(format!("The download address of {name} is not this release's; the update was not downloaded.")));
    }
    Ok(asset)
}

/// `owner/name` from `https://github.com/{owner}/{name}/releases/…`.
fn repo_from_html_url(html_url: &str) -> Option<String> {
    let rest = html_url.trim().strip_prefix("https://github.com/")?;
    let mut parts = rest.split('/');
    let repo = format!("{}/{}", parts.next()?, parts.next()?);
    (parts.next() == Some("releases") && is_repo_name(&repo)).then_some(repo)
}

fn is_repo_name(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let valid = |part: Option<&str>| {
        part.is_some_and(|part| {
            !part.is_empty() && part != "." && part != ".." && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
    };
    valid(parts.next()) && valid(parts.next()) && parts.next().is_none()
}

/// GitHub serves release files from github.com and redirects to its asset CDN.
fn is_github_host(host: &str) -> bool {
    host == "github.com" || host.ends_with(".githubusercontent.com")
}

fn check_file_name(name: &str) -> Result<(), ApiError> {
    let ok = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control);
    if ok { Ok(()) } else { Err(invalid(format!("\"{name}\" is not a plain file name; the update was not downloaded."))) }
}

fn strip_v(tag: &str) -> &str {
    let tag = tag.trim();
    tag.strip_prefix(['v', 'V']).unwrap_or(tag)
}

fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(to_hex(&hasher.finalize()));
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
    }
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_secs()).unwrap_or(0)
}

fn invalid(message: String) -> ApiError {
    ApiError::Invalid { message, available_resolutions: Vec::new() }
}

fn local_error(dir: &Path, error: &std::io::Error) -> ApiError {
    invalid(format!("Could not save the update in {}: {error}.", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(tags: &[(&str, bool, bool)]) -> Vec<GithubRelease> {
        let json: Vec<serde_json::Value> = tags
            .iter()
            .map(|(tag, prerelease, draft)| serde_json::json!({"tag_name": tag, "prerelease": prerelease, "draft": draft, "html_url": format!("https://github.com/o/r/releases/tag/{tag}")}))
            .collect();
        serde_json::from_value(serde_json::Value::Array(json)).unwrap()
    }

    #[test]
    fn an_alpha_build_follows_the_newest_release_and_a_stable_build_only_stable_ones() {
        // GitHub lists by date, not by version: a fix for an older line can come last.
        let releases = || {
            listed(&[
                ("v0.1.0-alpha.2", true, false),
                ("v0.2.0-alpha.1", true, true),
                ("v0.1.0-alpha.10", true, false),
                ("v0.0.9", false, false),
                ("nightly", true, false),
            ])
        };
        let pick = |prereleases| newest(releases(), prereleases).map(|release| release.tag);
        assert_eq!(pick(true).as_deref(), Some("v0.1.0-alpha.10"), "by version (alpha.10 after alpha.2), never a draft or a non-version");
        assert_eq!(pick(false).as_deref(), Some("v0.0.9"), "a stable build is offered no pre-release");
        let with_stable = listed(&[("v0.1.0-alpha.10", true, false), ("v0.1.0", false, false)]);
        assert_eq!(newest(with_stable, true).map(|release| release.version).as_deref(), Some("0.1.0"), "the release beats its pre-releases");
        assert!(is_prerelease("0.1.0-alpha.1") && is_prerelease("v1.0.0-rc.2"));
        assert!(!is_prerelease("0.1.0") && !is_prerelease("not a version"));
    }
}
