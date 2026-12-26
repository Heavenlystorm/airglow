//! GitHub release checks with ETag caching. Windows can verify and stage its
//! own executable. Linux updates stay with the installed package manager.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::automations::local_time_hm_wday;
use crate::config::UpdateChannel;

pub const GITHUB_RELEASES_API: &str = "https://api.github.com/repos/Heavenlystorm/airglow/releases";
pub const GITHUB_RELEASES_WEB: &str = "https://github.com/Heavenlystorm/airglow/releases";
// Paired releases share one GitHub list. Keep room for 15 versions of each OS.
pub const BETA_RELEASES_PER_PAGE: usize = 30;

pub fn platform_release_page(version: &str) -> String {
    let prefix = if cfg!(target_os = "linux") {
        "linux-v"
    } else {
        "v"
    };
    format!("{GITHUB_RELEASES_WEB}/tag/{prefix}{version}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current: String,
        checked_at: String,
    },
    Available {
        current: String,
        latest: String,
        notes: String,
        html_url: String,
        exe_url: Option<String>,
        sha256_url: Option<String>,
        is_prerelease: bool,
    },
    Downloading {
        latest: String,
        progress_pct: u8,
    },
    ReadyToRestart {
        latest: String,
        staged_exe: String,
    },
    /// Updater swapper launched cleanly; UI should tear down tray/hotkeys and exit cleanly.
    Restarting,
    Error(String),
}

impl UpdateStatus {
    /// An in-flight check or download belongs to its original release channel.
    /// Keep a staged release available until the user restarts.
    pub fn can_check_or_change_channel(&self) -> bool {
        matches!(
            self,
            Self::Idle | Self::UpToDate { .. } | Self::Available { .. } | Self::Error(_)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

/// Returns the compiled Airglow crate version (`CARGO_PKG_VERSION`).
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PreIdent {
    Num(u64),
    Alpha(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
            // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
            (Self::Num(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Num(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PreIdent>,
}

impl Ord for ParsedSemver {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(
                || match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    // Stable release has higher precedence than a pre-release of the same core version.
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => {
                        for (a, b) in self.prerelease.iter().zip(other.prerelease.iter()) {
                            let ord = a.cmp(b);
                            if ord != Ordering::Equal {
                                return ord;
                            }
                        }
                        self.prerelease.len().cmp(&other.prerelease.len())
                    }
                },
            )
    }
}

impl PartialOrd for ParsedSemver {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if without_v.is_empty() {
        return None;
    }
    // Strip optional build metadata (+build.123) per SemVer 2.0.0.
    let without_build = without_v.split('+').next().unwrap_or(without_v);
    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = match parts.next() {
        Some(p) => p.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    let mut prerelease = Vec::new();
    if let Some(pre) = pre_str {
        if pre.is_empty() {
            return None;
        }
        for seg in pre.split('.') {
            if seg.is_empty() {
                return None;
            }
            if seg.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = seg.parse::<u64>() {
                    prerelease.push(PreIdent::Num(n));
                } else {
                    prerelease.push(PreIdent::Alpha(seg.to_ascii_lowercase()));
                }
            } else {
                prerelease.push(PreIdent::Alpha(seg.to_ascii_lowercase()));
            }
        }
    }
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Returns `true` when `candidate` is strictly newer than `current` according to SemVer 2.0.0
/// (handling optional leading `v`/`V` prefixes, pre-releases, and build metadata).
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let Some(cur) = parse_semver(current) else {
        return false;
    };
    let Some(cand) = parse_semver(candidate) else {
        return false;
    };
    cand > cur
}

fn clean_version_label(tag: &str) -> String {
    let trimmed = tag.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_string()
}

fn now_checked_label() -> String {
    let (h, m, _) = local_time_hm_wday();
    format!("{h:02}:{m:02}")
}

// Assets are scoped to one repository and one tag. A setup executable, a
// lookalike filename or a link into the other platform's release cannot
// substitute for the executable used by the Windows swapper.
fn release_asset_url(tag: &str, name: &str) -> String {
    format!("{GITHUB_RELEASES_WEB}/download/{tag}/{name}")
}

fn has_release_asset(release: &GitHubRelease, name: &str) -> bool {
    let url = release_asset_url(&release.tag_name, name);
    release
        .assets
        .iter()
        .any(|asset| asset.name == name && asset.browser_download_url == url)
}

fn windows_update_urls(version: &str) -> (String, String) {
    let tag = format!("v{version}");
    (
        release_asset_url(&tag, "Airglow.exe"),
        release_asset_url(&tag, "SHA256SUMS.txt"),
    )
}

#[cfg(any(not(target_os = "linux"), test))]
fn select_release_for_channel(
    releases: &[GitHubRelease],
    current: &str,
    channel: UpdateChannel,
    checked_at: String,
) -> UpdateStatus {
    select_platform_release(releases, current, channel, checked_at, None)
}

// Each installer records its format. Both package managers can be present on
// the same computer, so their presence does not identify the installed build.
#[cfg(any(target_os = "linux", test))]
fn linux_package_extension(arch: &str, marker: &str) -> Option<&'static str> {
    match (arch, marker.trim()) {
        ("x86_64", "deb") => Some("deb"),
        ("x86_64", "rpm") => Some("rpm"),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn installed_package_extension() -> Option<&'static str> {
    let path = Path::new("/opt/airglow/package-format");
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 16 {
        return None;
    }
    linux_package_extension(std::env::consts::ARCH, &fs::read_to_string(path).ok()?)
}

// Keep the Windows "v" namespace intact for installed 2.x and 3.x clients.
// They skip "linux-v..." during SemVer parsing, even on the beta channel.
fn compatible_version<'a>(
    release: &'a GitHubRelease,
    linux_extension: Option<&str>,
) -> Option<&'a str> {
    let prefix = if linux_extension.is_some() {
        "linux-v"
    } else {
        "v"
    };
    let version = release.tag_name.strip_prefix(prefix)?;
    if !version.starts_with(|c: char| c.is_ascii_digit())
        || !version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return None;
    }
    let matches = match linux_extension {
        Some(ext @ ("deb" | "rpm")) => {
            let name = format!("Airglow-Setup-{version}-linux-x86_64.{ext}");
            has_release_asset(release, &name)
        }
        Some(_) => false,
        None => {
            has_release_asset(release, "Airglow.exe")
                && has_release_asset(release, "SHA256SUMS.txt")
        }
    };
    matches.then_some(version)
}

fn select_platform_release(
    releases: &[GitHubRelease],
    current: &str,
    channel: UpdateChannel,
    checked_at: String,
    linux_extension: Option<&str>,
) -> UpdateStatus {
    let best = releases
        .iter()
        .filter(|rel| !rel.draft)
        .filter_map(|rel| {
            let version = compatible_version(rel, linux_extension)?;
            let parsed = parse_semver(version)?;
            let is_pre = rel.prerelease || !parsed.prerelease.is_empty();
            if channel == UpdateChannel::Stable && is_pre {
                return None;
            }
            Some((rel, version, parsed, is_pre))
        })
        .max_by(|a, b| a.2.cmp(&b.2));

    let Some((rel, version, _, is_prerelease)) =
        best.filter(|(_, version, _, _)| is_newer_version(current, version))
    else {
        return UpdateStatus::UpToDate {
            current: clean_version_label(current),
            checked_at,
        };
    };

    let notes = rel
        .body
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(2000)
        .collect::<String>();
    let (html_url, exe_url, sha256_url) = if let Some(ext) = linux_extension {
        let package = format!("Airglow-Setup-{version}-linux-x86_64.{ext}");
        (release_asset_url(&rel.tag_name, &package), None, None)
    } else {
        let (exe, sums) = windows_update_urls(version);
        (
            format!("{GITHUB_RELEASES_WEB}/tag/{}", rel.tag_name),
            Some(exe),
            Some(sums),
        )
    };
    UpdateStatus::Available {
        current: clean_version_label(current),
        latest: version.into(),
        notes,
        html_url,
        exe_url,
        sha256_url,
        is_prerelease,
    }
}

pub(crate) fn shared_http_client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(format!("Airglow/{}", current_version()))
                .https_only(true)
                // Each check/download runs on its own short-lived runtime. Pooled connections
                // would belong to a runtime that is already gone, so don't keep any.
                .pool_max_idle_per_host(0)
                .build()
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|msg| anyhow::anyhow!("build HTTPS update client: {msg}"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CachedReleaseCheck {
    etag: String,
    releases: Vec<GitHubRelease>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct PersistedEtagCacheFile {
    #[serde(default)]
    stable: Option<CachedReleaseCheck>,
    #[serde(default)]
    beta: Option<CachedReleaseCheck>,
}

const MAX_ETAG_CACHE_BYTES: u64 = 1024 * 1024;

#[cfg(target_os = "linux")]
pub fn update_etag_cache_path() -> PathBuf {
    crate::config::linux_cache_dir().join("update-etag-cache.json")
}

/// Resolves the persistent GitHub ETag + release cache path
/// (`%LOCALAPPDATA%\Airglow\update-etag-cache.json`, falling back to temp).
#[cfg(not(target_os = "linux"))]
pub fn update_etag_cache_path() -> PathBuf {
    if let Some(local_app_data) =
        resolve_local_app_data(std::env::var_os("LOCALAPPDATA").as_deref())
    {
        return local_app_data
            .join("Airglow")
            .join("update-etag-cache.json");
    }
    std::env::temp_dir().join("airglow-update-etag-cache.json")
}

fn load_etag_cache_from(path: &Path) -> HashMap<UpdateChannel, CachedReleaseCheck> {
    use std::io::Read;

    let mut out = HashMap::new();
    let Ok(file) = fs::File::open(path) else {
        return out;
    };
    let Ok(meta) = file.metadata() else {
        return out;
    };
    if meta.len() > MAX_ETAG_CACHE_BYTES {
        return out;
    }
    let mut raw = Vec::with_capacity((meta.len() as usize).min(MAX_ETAG_CACHE_BYTES as usize));
    if file
        .take(MAX_ETAG_CACHE_BYTES + 1)
        .read_to_end(&mut raw)
        .is_err()
        || raw.len() as u64 > MAX_ETAG_CACHE_BYTES
    {
        return out;
    }
    let Ok(parsed) = serde_json::from_slice::<PersistedEtagCacheFile>(&raw) else {
        return out;
    };
    if let Some(stable) = parsed.stable
        && !stable.etag.is_empty()
    {
        out.insert(UpdateChannel::Stable, stable);
    }
    if let Some(beta) = parsed.beta
        && !beta.etag.is_empty()
    {
        out.insert(UpdateChannel::Beta, beta);
    }
    out
}

fn save_etag_cache_to(path: &Path, map: &HashMap<UpdateChannel, CachedReleaseCheck>) {
    let payload = PersistedEtagCacheFile {
        stable: map.get(&UpdateChannel::Stable).cloned(),
        beta: map.get(&UpdateChannel::Beta).cloned(),
    };
    let Ok(bytes) = serde_json::to_vec(&payload) else {
        return;
    };
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_err()
    {
        return;
    }
    let tmp = path.with_file_name(format!(
        "{}.{}.{}.tmp",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("update-etag-cache.json"),
        std::process::id(),
        unique_file_nonce()
    ));
    let ok = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if ok.is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn etag_cache() -> &'static Mutex<HashMap<UpdateChannel, CachedReleaseCheck>> {
    static CACHE: OnceLock<Mutex<HashMap<UpdateChannel, CachedReleaseCheck>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(load_etag_cache_from(&update_etag_cache_path())))
}

/// Checks GitHub Releases for a newer Airglow build on the chosen `channel`.
pub async fn check_github_updates_async(channel: UpdateChannel) -> UpdateStatus {
    if cfg!(test) || crate::engine::hardware_output_disabled() {
        return UpdateStatus::Idle;
    }
    #[cfg(target_os = "linux")]
    let Some(extension) = installed_package_extension() else {
        return UpdateStatus::Error(
            "Could not identify the installed Linux package. Check GitHub Releases manually."
                .into(),
        );
    };
    let select = |releases: &[GitHubRelease]| {
        #[cfg(target_os = "linux")]
        {
            select_platform_release(
                releases,
                current_version(),
                channel,
                now_checked_label(),
                Some(extension),
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            select_release_for_channel(releases, current_version(), channel, now_checked_label())
        }
    };
    let client = match shared_http_client() {
        Ok(c) => c,
        Err(e) => return UpdateStatus::Error(format!("Update client error: {e}")),
    };
    // The highest Windows version can ship before its Linux packages. Check
    // the recent list for Linux stable too, then filter by channel and format.
    let latest_only = channel == UpdateChannel::Stable && !cfg!(target_os = "linux");
    let url = if latest_only {
        format!("{GITHUB_RELEASES_API}/latest")
    } else {
        format!("{GITHUB_RELEASES_API}?per_page={BETA_RELEASES_PER_PAGE}")
    };
    let cached_etag = etag_cache()
        .lock()
        .ok()
        .and_then(|map| map.get(&channel).map(|c| c.etag.clone()));

    let mut req = client
        .get(&url)
        .timeout(Duration::from_secs(12))
        .header("Accept", "application/vnd.github+json");
    if let Some(ref etag) = cached_etag {
        req = req.header("If-None-Match", etag);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => return UpdateStatus::Error(format!("Could not reach GitHub: {e}")),
    };

    let status = resp.status();
    if status.as_u16() == 304
        && let Ok(map) = etag_cache().lock()
        && let Some(entry) = map.get(&channel)
    {
        return select(&entry.releases);
    }
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return UpdateStatus::Error(
            "GitHub API rate limit reached — try again in a few minutes.".to_string(),
        );
    }
    if status.as_u16() == 404 {
        if let Ok(mut map) = etag_cache().lock()
            && map.remove(&channel).is_some()
        {
            let snapshot = map.clone();
            drop(map);
            save_etag_cache_to(&update_etag_cache_path(), &snapshot);
        }
        return UpdateStatus::UpToDate {
            current: current_version().to_string(),
            checked_at: now_checked_label(),
        };
    }
    if !status.is_success() {
        return UpdateStatus::Error(format!("GitHub returned HTTP {}", status.as_u16()));
    }

    let new_etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    let releases = if latest_only {
        resp.json::<GitHubRelease>().await.map(|rel| vec![rel])
    } else {
        resp.json::<Vec<GitHubRelease>>().await
    };
    let releases = match releases {
        Ok(list) => list,
        Err(e) => return UpdateStatus::Error(format!("Invalid GitHub release data: {e}")),
    };
    let outcome = select(&releases);

    if let Some(etag) = new_etag
        && let Ok(mut map) = etag_cache().lock()
    {
        map.insert(channel, CachedReleaseCheck { etag, releases });
        let snapshot = map.clone();
        drop(map);
        save_etag_cache_to(&update_etag_cache_path(), &snapshot);
    }
    outcome
}

fn resolve_local_app_data(raw: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let val = raw?;
    if val.to_string_lossy().trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(val))
    }
}

/// Resolves the user-writable staging path used when the installed executable folder is
/// write-protected (e.g. `C:\Program Files\Airglow`): `%LOCALAPPDATA%\Airglow\updates\Airglow.new.exe`.
pub fn elevated_staged_update_path() -> PathBuf {
    if let Some(local_app_data) =
        resolve_local_app_data(std::env::var_os("LOCALAPPDATA").as_deref())
    {
        return local_app_data
            .join("Airglow")
            .join("updates")
            .join("Airglow.new.exe");
    }
    std::env::temp_dir()
        .join("Airglow")
        .join("updates")
        .join("Airglow.new.exe")
}

fn resolve_staging_dest_for_exe(exe_path: Option<&Path>) -> PathBuf {
    if exe_path.is_some_and(|p| check_install_dir_writable(p).is_ok()) {
        staged_update_path()
    } else {
        elevated_staged_update_path()
    }
}

/// Resolves the staging path for a downloaded update (`%LOCALAPPDATA%\Airglow\Airglow.new.exe`,
/// falling back alongside the current executable).
pub fn staged_update_path() -> PathBuf {
    if let Some(local_app_data) =
        resolve_local_app_data(std::env::var_os("LOCALAPPDATA").as_deref())
    {
        let dir = local_app_data.join("Airglow");
        return dir.join("Airglow.new.exe");
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        return parent.join("Airglow.new.exe");
    }
    std::env::temp_dir().join("Airglow.new.exe")
}

/// Resolves the always-writable log path for detached update-swapper errors
/// (`%LOCALAPPDATA%\Airglow\update-last-error.log`, falling back to the temp directory).
pub fn update_error_log_path() -> PathBuf {
    if let Some(local_app_data) =
        resolve_local_app_data(std::env::var_os("LOCALAPPDATA").as_deref())
    {
        return local_app_data.join("Airglow").join("update-last-error.log");
    }
    std::env::temp_dir().join("airglow-update-last-error.log")
}

/// Reads and removes any error written by the detached update swapper on the previous restart
/// attempt. Returns `None` when no log exists or it is blank.
pub fn take_last_update_error() -> Option<String> {
    if !cfg!(windows) || cfg!(test) || crate::engine::hardware_output_disabled() {
        return None;
    }
    take_last_update_error_from(&update_error_log_path())
}

/// Same as [`take_last_update_error`] for an explicit log path.
pub fn take_last_update_error_from(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let _ = fs::remove_file(path);
    let cleaned = raw.trim_start_matches('\u{FEFF}').trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

/// Verifies that the directory containing `exe_path` allows creating and removing files,
/// catching write-protected locations (such as `C:\Program Files\Airglow\`) before downloading
/// or exiting to swap the binary.
pub fn check_install_dir_writable(exe_path: &Path) -> Result<()> {
    static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);
    let Some(dir) = exe_path.parent().filter(|p| !p.as_os_str().is_empty()) else {
        bail!(
            "Cannot determine install folder for {} — download the update manually from GitHub Releases.",
            exe_path.display()
        );
    };
    let seq = PROBE_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let probe = dir.join(format!(
        ".airglow-write-probe-{}-{seq}.tmp",
        std::process::id()
    ));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(file) => {
            drop(file);
            let _ = fs::remove_file(&probe);
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&probe);
            bail!(
                "Cannot update in place because Airglow's folder ({}) is not writable ({e}). \
                 Move Airglow.exe to a user-writable folder (for example %LOCALAPPDATA%\\Programs\\Airglow) \
                 or download the latest release manually from GitHub Releases.",
                dir.display()
            );
        }
    }
}

/// Verifies that the directory containing the currently running Airglow executable is writable.
pub fn check_current_exe_writable() -> Result<()> {
    let current = std::env::current_exe().context("resolve current executable path")?;
    check_install_dir_writable(&current)
}

/// Parses a `SHA256SUMS.txt` file and returns the lowercase 64-hex-char SHA-256 hash matching
/// `target_filename` (case-insensitive, supporting filenames with spaces, preferring an exact
/// relative-path match over a basename fallback, and rejecting BSD `SHA256 (...) =` lines), or
/// a sole standalone 64-hex-char hash (with no filename token) if only one hash line exists.
pub fn parse_sha256_sums(contents: &str, target_filename: &str) -> Option<String> {
    let target_trimmed = target_filename.trim().trim_start_matches('*').trim();
    if target_trimmed.is_empty() {
        return None;
    }
    let target_rel_lower = target_trimmed
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_ascii_lowercase();
    let target_base_lower = target_rel_lower
        .rsplit('/')
        .next()
        .unwrap_or(&target_rel_lower);

    let mut bare_single_hash: Option<String> = None;
    let mut basename_match: Option<String> = None;
    let mut hash_count = 0usize;

    for raw_line in contents.lines() {
        let line = raw_line.trim_start_matches('\u{FEFF}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.len() < 64 || !line.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit) {
            continue;
        }
        if line.len() > 64 && !line.as_bytes()[64].is_ascii_whitespace() {
            continue;
        }
        let digest = line[..64].to_ascii_lowercase();
        hash_count += 1;

        let after_ws = line[64..].trim_start_matches(|c: char| c.is_ascii_whitespace());
        let file_part = after_ws.strip_prefix('*').unwrap_or(after_ws).trim();
        if file_part.is_empty() {
            bare_single_hash = Some(digest);
            continue;
        }
        let entry_rel_lower = file_part
            .replace('\\', "/")
            .trim_start_matches("./")
            .to_ascii_lowercase();
        if entry_rel_lower == target_rel_lower {
            return Some(digest);
        }
        let entry_base_lower = entry_rel_lower
            .rsplit('/')
            .next()
            .unwrap_or(&entry_rel_lower);
        if basename_match.is_none() && entry_base_lower == target_base_lower {
            basename_match = Some(digest);
        }
    }

    if let Some(found) = basename_match {
        Some(found)
    } else if hash_count == 1 {
        bare_single_hash
    } else {
        None
    }
}

#[cfg(windows)]
fn ps_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        // PowerShell 5.1 treats ASCII ' and Unicode curly single quotes as single-quote delimiters.
        if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            out.push(ch);
            out.push(ch);
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn encode_sha256_hex_lower(digest: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(windows)]
mod sha256_impl {
    use anyhow::{Result, bail};
    use core::ffi::c_void;

    type BcryptAlgHandle = *mut c_void;
    type BcryptHashHandle = *mut c_void;
    type NtStatus = i32;

    // "SHA256\0" in UTF-16LE
    const BCRYPT_SHA256_ALGORITHM: [u16; 7] = [
        b'S' as u16,
        b'H' as u16,
        b'A' as u16,
        b'2' as u16,
        b'5' as u16,
        b'6' as u16,
        0,
    ];

    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(
            ph_algorithm: *mut BcryptAlgHandle,
            psz_alg_id: *const u16,
            psz_implementation: *const u16,
            dw_flags: u32,
        ) -> NtStatus;
        fn BCryptCloseAlgorithmProvider(h_algorithm: BcryptAlgHandle, dw_flags: u32) -> NtStatus;
        fn BCryptCreateHash(
            h_algorithm: BcryptAlgHandle,
            ph_hash: *mut BcryptHashHandle,
            pb_hash_object: *mut u8,
            cb_hash_object: u32,
            pb_secret: *const u8,
            cb_secret: u32,
            dw_flags: u32,
        ) -> NtStatus;
        fn BCryptHashData(
            h_hash: BcryptHashHandle,
            pb_input: *const u8,
            cb_input: u32,
            dw_flags: u32,
        ) -> NtStatus;
        fn BCryptFinishHash(
            h_hash: BcryptHashHandle,
            pb_output: *mut u8,
            cb_output: u32,
            dw_flags: u32,
        ) -> NtStatus;
        fn BCryptDestroyHash(h_hash: BcryptHashHandle) -> NtStatus;
    }

    pub struct StreamingSha256 {
        alg: BcryptAlgHandle,
        hash: BcryptHashHandle,
    }

    impl StreamingSha256 {
        pub fn new() -> Result<Self> {
            let mut alg: BcryptAlgHandle = std::ptr::null_mut();
            let st = unsafe {
                BCryptOpenAlgorithmProvider(
                    &mut alg,
                    BCRYPT_SHA256_ALGORITHM.as_ptr(),
                    std::ptr::null(),
                    0,
                )
            };
            if st < 0 || alg.is_null() {
                bail!(
                    "CNG BCryptOpenAlgorithmProvider(SHA256) failed: 0x{:08x}",
                    st as u32
                );
            }
            let mut hash: BcryptHashHandle = std::ptr::null_mut();
            let st = unsafe {
                BCryptCreateHash(
                    alg,
                    &mut hash,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                    0,
                    0,
                )
            };
            if st < 0 || hash.is_null() {
                unsafe {
                    BCryptCloseAlgorithmProvider(alg, 0);
                }
                bail!("CNG BCryptCreateHash(SHA256) failed: 0x{:08x}", st as u32);
            }
            Ok(Self { alg, hash })
        }

        pub fn update(&mut self, data: &[u8]) -> Result<()> {
            for chunk in data.chunks(1 << 30) {
                let st =
                    unsafe { BCryptHashData(self.hash, chunk.as_ptr(), chunk.len() as u32, 0) };
                if st < 0 {
                    bail!("CNG BCryptHashData failed: 0x{:08x}", st as u32);
                }
            }
            Ok(())
        }

        pub fn finish(self) -> Result<[u8; 32]> {
            let mut digest = [0u8; 32];
            let st =
                unsafe { BCryptFinishHash(self.hash, digest.as_mut_ptr(), digest.len() as u32, 0) };
            if st < 0 {
                bail!("CNG BCryptFinishHash failed: 0x{:08x}", st as u32);
            }
            Ok(digest)
        }
    }

    impl Drop for StreamingSha256 {
        fn drop(&mut self) {
            unsafe {
                if !self.hash.is_null() {
                    BCryptDestroyHash(self.hash);
                }
                if !self.alg.is_null() {
                    BCryptCloseAlgorithmProvider(self.alg, 0);
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod sha256_impl {
    use anyhow::Result;

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    pub struct StreamingSha256 {
        state: [u32; 8],
        block: [u8; 64],
        block_len: usize,
        total_bits: u64,
    }

    impl StreamingSha256 {
        pub fn new() -> Result<Self> {
            Ok(Self {
                state: [
                    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
                    0x1f83d9ab, 0x5be0cd19,
                ],
                block: [0u8; 64],
                block_len: 0,
                total_bits: 0,
            })
        }

        fn compress(&mut self, chunk: &[u8; 64]) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[i * 4],
                    chunk[i * 4 + 1],
                    chunk[i * 4 + 2],
                    chunk[i * 4 + 3],
                ]);
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
            for i in 0..64 {
                let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                let ch = (e & f) ^ ((!e) & g);
                let temp1 = h
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                let maj = (a & b) ^ (a & c) ^ (b & c);
                let temp2 = s0.wrapping_add(maj);

                h = g;
                g = f;
                f = e;
                e = d.wrapping_add(temp1);
                d = c;
                c = b;
                b = a;
                a = temp1.wrapping_add(temp2);
            }
            let adds = [a, b, c, d, e, f, g, h];
            for (s, delta) in self.state.iter_mut().zip(adds) {
                *s = s.wrapping_add(delta);
            }
        }

        pub fn update(&mut self, mut data: &[u8]) -> Result<()> {
            self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
            if self.block_len > 0 {
                let need = 64 - self.block_len;
                let take = need.min(data.len());
                self.block[self.block_len..self.block_len + take].copy_from_slice(&data[..take]);
                self.block_len += take;
                data = &data[take..];
                if self.block_len == 64 {
                    let block = self.block;
                    self.compress(&block);
                    self.block_len = 0;
                }
            }
            while data.len() >= 64 {
                let mut chunk = [0u8; 64];
                chunk.copy_from_slice(&data[..64]);
                self.compress(&chunk);
                data = &data[64..];
            }
            if !data.is_empty() {
                self.block[..data.len()].copy_from_slice(data);
                self.block_len = data.len();
            }
            Ok(())
        }

        pub fn finish(mut self) -> Result<[u8; 32]> {
            let total_bits = self.total_bits;
            self.block[self.block_len] = 0x80;
            self.block_len += 1;
            if self.block_len > 56 {
                for b in &mut self.block[self.block_len..64] {
                    *b = 0;
                }
                let block = self.block;
                self.compress(&block);
                self.block_len = 0;
            }
            for b in &mut self.block[self.block_len..56] {
                *b = 0;
            }
            self.block[56..64].copy_from_slice(&total_bits.to_be_bytes());
            let block = self.block;
            self.compress(&block);
            let mut out = [0u8; 32];
            for (i, word) in self.state.iter().enumerate() {
                out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
            }
            Ok(out)
        }
    }
}

pub(crate) use sha256_impl::StreamingSha256;

// A digest protects the bytes in transit. Check the target as well, so even
// a mistakenly renamed Linux payload with a matching digest cannot be staged.
fn verify_windows_image(mut image: impl std::io::Read + std::io::Seek) -> Result<()> {
    let mut dos = [0; 64];
    image.read_exact(&mut dos)?;
    if !dos.starts_with(b"MZ") {
        bail!("Missing Windows executable header.");
    }
    let offset = u32::from_le_bytes(dos[60..64].try_into().unwrap());
    if !(64..=1_048_576).contains(&offset) {
        bail!("Invalid Windows executable header offset.");
    }
    image.seek(std::io::SeekFrom::Start(u64::from(offset)))?;
    let mut pe = [0; 26];
    image.read_exact(&mut pe)?;
    // IMAGE_FILE_MACHINE_AMD64, executable image, no DLL, PE32+.
    let flags = u16::from_le_bytes([pe[22], pe[23]]);
    if !pe.starts_with(b"PE\0\0\x64\x86") || flags & 0x2002 != 0x0002 || pe[24..26] != [0x0b, 0x02]
    {
        bail!("Expected a Windows x64 application.");
    }
    Ok(())
}

/// Downloads `exe_url` to `%LOCALAPPDATA%\Airglow\Airglow.new.exe`, requires and verifies
/// SHA-256 via `sha256_url`, and returns `UpdateStatus::ReadyToRestart` or `UpdateStatus::Error`.
pub async fn download_update_async(
    exe_url: String,
    sha256_url: Option<String>,
    latest: String,
) -> UpdateStatus {
    download_update_with_progress_async(exe_url, sha256_url, latest, |_| {}).await
}

const MAX_SHA256_SUMS_BYTES: usize = 64 * 1024;

fn staged_sha256_sidecar_path(staged: &Path) -> PathBuf {
    let mut name = staged
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("Airglow.new.exe"));
    name.push(".sha256");
    staged.with_file_name(name)
}

fn sha256_file_hex(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = fs::File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = StreamingSha256::new()?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n])?;
    }
    Ok(encode_sha256_hex_lower(&hasher.finish()?))
}

fn unique_file_nonce() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    #[cfg(windows)]
    {
        format!("{}-{seq}-{nanos:x}", airglow_setup::win::random_hex(6))
    }
    #[cfg(not(windows))]
    {
        format!("{seq}-{nanos:x}")
    }
}

fn unique_part_path(dest: &Path) -> PathBuf {
    let base = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Airglow.new.exe".to_string());
    dest.with_file_name(format!(
        "{base}.{}.{}.part",
        std::process::id(),
        unique_file_nonce()
    ))
}

fn write_staged_sha256_sidecar(staged: &Path, digest_hex: &str) -> Result<()> {
    let sidecar = staged_sha256_sidecar_path(staged);
    let tmp = sidecar.with_file_name(format!(
        "{}.{}.{}.tmp",
        sidecar
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("staged.sha256"),
        std::process::id(),
        unique_file_nonce()
    ));
    let res = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp).context("create staged SHA-256 sidecar temp")?;
        f.write_all(format!("{digest_hex}\n").as_bytes())
            .context("write staged SHA-256 sidecar")?;
        f.sync_all().context("sync staged SHA-256 sidecar")?;
        drop(f);
        fs::rename(&tmp, &sidecar).context("replace staged SHA-256 sidecar")?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

fn verify_staged_update_sha256(staged: &Path) -> Result<()> {
    let sidecar = staged_sha256_sidecar_path(staged);
    let expected = fs::read_to_string(&sidecar)
        .with_context(|| format!("read staged update checksum {}", sidecar.display()))?;
    let expected = expected.trim().to_ascii_lowercase();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(
            "Staged update checksum file {} is invalid",
            sidecar.display()
        );
    }
    let actual = sha256_file_hex(staged)?;
    if actual != expected {
        bail!("Staged update SHA-256 mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

async fn read_sha256_sums_bounded(
    mut resp: reqwest::Response,
) -> std::result::Result<String, String> {
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_SHA256_SUMS_BYTES as u64)
    {
        return Err("SHA256SUMS.txt exceeded maximum allowed size (64 KiB).".to_string());
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Failed reading SHA256SUMS.txt: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > MAX_SHA256_SUMS_BYTES {
            return Err("SHA256SUMS.txt exceeded maximum allowed size (64 KiB).".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|e| format!("Invalid UTF-8 in SHA256SUMS.txt: {e}"))
}

#[cfg(windows)]
fn reserve_unique_swap_script(dir: &Path, pid: u32) -> Result<(PathBuf, fs::File)> {
    use std::fs::OpenOptions;
    for _ in 0..8 {
        let candidate = dir.join(format!(
            "airglow-apply-update-{pid}-{}.ps1",
            unique_file_nonce()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("create update swap script"),
        }
    }
    bail!("Could not create a unique update swap script path")
}

/// Same as [`download_update_async`], invoking `on_progress(0..=100)` as chunks arrive.
pub async fn download_update_with_progress_async<F>(
    exe_url: String,
    sha256_url: Option<String>,
    latest: String,
    mut on_progress: F,
) -> UpdateStatus
where
    F: FnMut(u8),
{
    if !exe_url.starts_with("https://") {
        return UpdateStatus::Error("Update download URL must use HTTPS.".to_string());
    }
    let Some(ref s_url) = sha256_url else {
        return UpdateStatus::Error(
            "Release is missing SHA256SUMS.txt — refusing to stage an unverified update."
                .to_string(),
        );
    };
    if !s_url.starts_with("https://") {
        return UpdateStatus::Error("Checksum URL must use HTTPS.".to_string());
    }
    if !cfg!(windows) {
        return UpdateStatus::Error(
            "Use the package for your system from GitHub Releases.".to_string(),
        );
    }
    let (exe, sums) = windows_update_urls(&latest);
    if !is_newer_version(current_version(), &latest)
        || !latest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || exe_url != exe
        || *s_url != sums
    {
        return UpdateStatus::Error(
            "The Windows application and checksum must belong to the same newer Windows release."
                .into(),
        );
    }
    if cfg!(test) || crate::engine::hardware_output_disabled() {
        return UpdateStatus::Idle;
    }

    let client = match shared_http_client() {
        Ok(c) => c,
        Err(e) => return UpdateStatus::Error(format!("Update client error: {e}")),
    };

    on_progress(0);

    const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;

    // Fetch mandatory SHA256SUMS.txt before downloading the binary.
    let expected_sha256 = match client
        .get(s_url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match read_sha256_sums_bounded(resp).await {
            Ok(text) => match parse_sha256_sums(&text, "Airglow.exe") {
                Some(hash) => hash,
                None => {
                    return UpdateStatus::Error(
                        "SHA256SUMS.txt did not contain a valid Airglow.exe hash.".into(),
                    );
                }
            },
            Err(e) => {
                return UpdateStatus::Error(e);
            }
        },
        Ok(resp) => {
            return UpdateStatus::Error(format!(
                "Failed fetching SHA256SUMS.txt (HTTP {})",
                resp.status().as_u16()
            ));
        }
        Err(e) => {
            return UpdateStatus::Error(format!("Failed downloading SHA256SUMS.txt: {e}"));
        }
    };

    let mut resp = match client
        .get(&exe_url)
        .timeout(Duration::from_secs(120))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return UpdateStatus::Error(format!("Download failed: {e}")),
    };
    if !resp.status().is_success() {
        return UpdateStatus::Error(format!("Download returned HTTP {}", resp.status().as_u16()));
    }

    let total_bytes = resp.content_length();
    if total_bytes.is_some_and(|n| n > MAX_UPDATE_DOWNLOAD_BYTES) {
        return UpdateStatus::Error(
            "Update download exceeded the 256 MB safety limit.".to_string(),
        );
    }
    let dest = resolve_staging_dest_for_exe(std::env::current_exe().ok().as_deref());
    if let Some(parent) = dest.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        return UpdateStatus::Error(format!("Could not prepare update folder: {e}"));
    }
    let part_path = unique_part_path(&dest);
    let file = match fs::File::create(&part_path) {
        Ok(f) => f,
        Err(e) => return UpdateStatus::Error(format!("Could not create staging file: {e}")),
    };
    let mut writer = BufWriter::with_capacity(256 * 1024, file);
    let mut hasher = match StreamingSha256::new() {
        Ok(h) => h,
        Err(e) => {
            drop(writer);
            let _ = fs::remove_file(&part_path);
            return UpdateStatus::Error(format!("SHA-256 initialization failed: {e}"));
        }
    };

    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if downloaded > MAX_UPDATE_DOWNLOAD_BYTES {
                    drop(writer);
                    let _ = fs::remove_file(&part_path);
                    return UpdateStatus::Error(
                        "Update download exceeded the 256 MB safety limit.".to_string(),
                    );
                }
                if let Err(e) = hasher.update(&chunk) {
                    drop(writer);
                    let _ = fs::remove_file(&part_path);
                    return UpdateStatus::Error(format!("SHA-256 hashing failed: {e}"));
                }
                if let Err(e) = writer.write_all(&chunk) {
                    drop(writer);
                    let _ = fs::remove_file(&part_path);
                    return UpdateStatus::Error(format!("Failed writing update file: {e}"));
                }
                if let Some(total) = total_bytes
                    && total > 0
                {
                    let pct = ((downloaded.saturating_mul(100)) / total).min(99) as u8;
                    if pct != last_pct {
                        last_pct = pct;
                        on_progress(pct);
                    }
                }
            }
            Ok(None) => break,
            Err(e) => {
                drop(writer);
                let _ = fs::remove_file(&part_path);
                return UpdateStatus::Error(format!("Download interrupted: {e}"));
            }
        }
    }
    let file = match writer.into_inner() {
        Ok(f) => f,
        Err(e) => {
            let err = e.into_error();
            let _ = fs::remove_file(&part_path);
            return UpdateStatus::Error(format!("Failed flushing update file: {err}"));
        }
    };
    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = fs::remove_file(&part_path);
        return UpdateStatus::Error(format!("Failed syncing update file: {e}"));
    }
    drop(file);

    if downloaded < 1024 {
        let _ = fs::remove_file(&part_path);
        return UpdateStatus::Error("Downloaded file was unexpectedly small.".to_string());
    }

    let actual_digest = match hasher.finish() {
        Ok(d) => encode_sha256_hex_lower(&d),
        Err(e) => {
            let _ = fs::remove_file(&part_path);
            return UpdateStatus::Error(format!("SHA-256 verification failed: {e}"));
        }
    };
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if actual_digest != expected {
        let _ = fs::remove_file(&part_path);
        return UpdateStatus::Error(format!(
            "SHA-256 mismatch (expected {expected}, got {actual_digest})"
        ));
    }

    if let Err(error) = fs::File::open(&part_path)
        .map_err(anyhow::Error::from)
        .and_then(verify_windows_image)
    {
        let _ = fs::remove_file(&part_path);
        return UpdateStatus::Error(format!("Invalid Windows update: {error}"));
    }

    let mut rename_err = None;
    for attempt in 0..6u32 {
        match fs::rename(&part_path, &dest) {
            Ok(()) => {
                rename_err = None;
                break;
            }
            Err(e) if attempt < 5 => {
                rename_err = Some(e);
                std::thread::sleep(Duration::from_millis(50u64 << attempt.min(3)));
            }
            Err(e) => {
                rename_err = Some(e);
                break;
            }
        }
    }
    if let Some(e) = rename_err {
        let _ = fs::remove_file(&part_path);
        return UpdateStatus::Error(format!("Could not stage downloaded update: {e}"));
    }
    if let Err(e) = write_staged_sha256_sidecar(&dest, &actual_digest) {
        return UpdateStatus::Error(format!("Could not record staged update checksum: {e}"));
    }

    on_progress(100);
    UpdateStatus::ReadyToRestart {
        latest,
        staged_exe: dest.to_string_lossy().to_string(),
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
#[cfg(windows)]
const UPDATE_SPAWNER_CREATION_FLAGS: u32 = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;

/// Windows PowerShell 5.1 reads a BOM-less `.ps1` as the ANSI code page, which mangles any
/// non-ASCII character in the install path (`C:\Users\Jürgen\...`). A UTF-8 BOM makes it read
/// the script as UTF-8.
#[cfg(windows)]
fn swap_script_bytes(script: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(script.len() + 3);
    out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    out.extend_from_slice(script.as_bytes());
    out
}

const SAFE_RELAUNCH_FLAGS: &[&str] = &[
    "--background",
    "--minimized",
    "--hidden",
    "--tray",
    "--compact",
    "--mini",
    "--demo",
    "--no-hardware",
    "--fullscreen",
    "--maximized",
];

/// Filters startup CLI arguments down to known, safe Airglow flags for post-update relaunch.
pub fn filter_safe_relaunch_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = Vec::new();
    for raw in args {
        let trimmed = raw.as_ref().trim();
        if let Some(&canonical) = SAFE_RELAUNCH_FLAGS
            .iter()
            .find(|&&allowed| allowed.eq_ignore_ascii_case(trimmed))
            && !out.iter().any(|existing| existing == canonical)
        {
            out.push(canonical.to_string());
        }
    }
    out
}

#[cfg(windows)]
fn build_swap_script(
    pid: u32,
    staged: &Path,
    target: &Path,
    self_script: &Path,
    err_log: &Path,
) -> String {
    let args = filter_safe_relaunch_args(std::env::args().skip(1));
    build_swap_script_with_args(pid, staged, target, self_script, err_log, &args)
}

#[cfg(windows)]
fn build_swap_script_with_args(
    pid: u32,
    staged: &Path,
    target: &Path,
    self_script: &Path,
    err_log: &Path,
    relaunch_args: &[String],
) -> String {
    let staged_q = ps_single_quote(&staged.to_string_lossy());
    let staged_sha_q = ps_single_quote(&staged_sha256_sidecar_path(staged).to_string_lossy());
    let target_q = ps_single_quote(&target.to_string_lossy());
    let self_q = ps_single_quote(&self_script.to_string_lossy());
    let err_log_q = ps_single_quote(&err_log.to_string_lossy());
    let backup_q = ps_single_quote(&format!("{}.bak", target.to_string_lossy()));
    let safe_args = filter_safe_relaunch_args(relaunch_args);
    let launch_args_q = ps_single_quote(&safe_args.join(" "));

    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
$appPid = {pid}\r\n\
$staged = {staged_q}\r\n\
$stagedSha = {staged_sha_q}\r\n\
$target = {target_q}\r\n\
$backup = {backup_q}\r\n\
$self = {self_q}\r\n\
$errLog = {err_log_q}\r\n\
$launchArgs = {launch_args_q}\r\n\
$targetDir = [System.IO.Path]::GetDirectoryName($target)\r\n\
$errLogDir = [System.IO.Path]::GetDirectoryName($errLog)\r\n\
$stageLocal = \"$target.new.tmp\"\r\n\
function Start-AirglowProcess($exePath, $workDir) {{\r\n\
    $psi = New-Object System.Diagnostics.ProcessStartInfo\r\n\
    $psi.FileName = $exePath\r\n\
    if ($launchArgs) {{ $psi.Arguments = $launchArgs }}\r\n\
    if ($workDir) {{ $psi.WorkingDirectory = $workDir }}\r\n\
    $psi.UseShellExecute = $true\r\n\
    [void][System.Diagnostics.Process]::Start($psi)\r\n\
}}\r\n\
for ($i = 0; $i -lt 50; $i++) {{\r\n\
    $p = Get-Process -Id $appPid -ErrorAction SilentlyContinue\r\n\
    if ((-not $p) -or (-not ($p.ProcessName -like 'airglow*'))) {{ break }}\r\n\
    Start-Sleep -Milliseconds 300\r\n\
}}\r\n\
Start-Sleep -Milliseconds 300\r\n\
$swapped = $false\r\n\
$backedUp = $false\r\n\
$stageLocalReady = $false\r\n\
$lastErr = ''\r\n\
for ($attempt = 0; $attempt -lt 16; $attempt++) {{\r\n\
    try {{\r\n\
        if (-not $stageLocalReady) {{\r\n\
            Copy-Item -LiteralPath $staged -Destination $stageLocal -Force\r\n\
            $stageLocalReady = $true\r\n\
        }}\r\n\
        if ((-not $backedUp) -and (Test-Path -LiteralPath $target)) {{\r\n\
            if (Test-Path -LiteralPath $backup) {{ Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue }}\r\n\
            Move-Item -LiteralPath $target -Destination $backup -Force\r\n\
            $backedUp = $true\r\n\
        }}\r\n\
        Move-Item -LiteralPath $stageLocal -Destination $target -Force\r\n\
        $swapped = $true\r\n\
        break\r\n\
    }} catch {{\r\n\
        $lastErr = $_.Exception.Message\r\n\
        if (-not $stageLocalReady) {{\r\n\
            Remove-Item -LiteralPath $stageLocal -Force -ErrorAction SilentlyContinue\r\n\
        }}\r\n\
        Start-Sleep -Milliseconds 350\r\n\
    }}\r\n\
}}\r\n\
if ($swapped) {{\r\n\
    try {{\r\n\
        Start-AirglowProcess $target $targetDir\r\n\
        Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue\r\n\
        Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue\r\n\
        Remove-Item -LiteralPath $stagedSha -Force -ErrorAction SilentlyContinue\r\n\
        Remove-Item -LiteralPath $errLog -Force -ErrorAction SilentlyContinue\r\n\
    }} catch {{\r\n\
        $startErr = $_.Exception.Message\r\n\
        if ($errLogDir) {{ try {{ [void][System.IO.Directory]::CreateDirectory($errLogDir) }} catch {{}} }}\r\n\
        Set-Content -LiteralPath $errLog -Value $startErr -Encoding UTF8 -ErrorAction SilentlyContinue\r\n\
        Remove-Item -LiteralPath $stageLocal -Force -ErrorAction SilentlyContinue\r\n\
        if ($backedUp -and (Test-Path -LiteralPath $backup)) {{\r\n\
            if (Test-Path -LiteralPath $target) {{ Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue }}\r\n\
            Move-Item -LiteralPath $backup -Destination $target -Force -ErrorAction SilentlyContinue\r\n\
        }}\r\n\
        if (Test-Path -LiteralPath $target) {{\r\n\
            try {{ Start-AirglowProcess $target $targetDir }} catch {{}}\r\n\
        }}\r\n\
    }}\r\n\
}} else {{\r\n\
    if ($lastErr) {{\r\n\
        if ($errLogDir) {{ try {{ [void][System.IO.Directory]::CreateDirectory($errLogDir) }} catch {{}} }}\r\n\
        Set-Content -LiteralPath $errLog -Value $lastErr -Encoding UTF8 -ErrorAction SilentlyContinue\r\n\
    }}\r\n\
    Remove-Item -LiteralPath $stageLocal -Force -ErrorAction SilentlyContinue\r\n\
    if ($backedUp -and (Test-Path -LiteralPath $backup)) {{\r\n\
        if (Test-Path -LiteralPath $target) {{ Remove-Item -LiteralPath $target -Force -ErrorAction SilentlyContinue }}\r\n\
        Move-Item -LiteralPath $backup -Destination $target -Force -ErrorAction SilentlyContinue\r\n\
    }}\r\n\
    if (Test-Path -LiteralPath $target) {{\r\n\
        try {{ Start-AirglowProcess $target $targetDir }} catch {{}}\r\n\
    }}\r\n\
}}\r\n\
Remove-Item -LiteralPath $self -Force -ErrorAction SilentlyContinue\r\n"
    )
}

/// Resolves Windows PowerShell via `GetSystemDirectoryW` so the swapper never executes
/// a search-order-hijacked `powershell.exe` from the app folder.
#[cfg(windows)]
fn system_powershell_exe() -> PathBuf {
    let ps = airglow_setup::win::system_directory()
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if ps.is_file() {
        ps
    } else {
        PathBuf::from("powershell.exe")
    }
}

#[cfg(windows)]
fn spawn_swap_powershell_elevated(powershell_exe: &Path, script_path: &Path) -> Result<()> {
    use core::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    const SW_HIDE: i32 = 0;
    const ERROR_CANCELLED: u32 = 1223;

    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut c_void,
        lp_id_list: *mut c_void,
        lp_class: *const u16,
        hkey_class: *mut c_void,
        dw_hot_key: u32,
        h_icon_or_monitor: *mut c_void,
        h_process: *mut c_void,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file_wide: Vec<u16> = powershell_exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let params_str = format!(
        "-NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File \"{}\"",
        script_path.display()
    );
    let params_wide: Vec<u16> = params_str
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut info = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_mask: 0,
        hwnd: std::ptr::null_mut(),
        lp_verb: verb.as_ptr(),
        lp_file: file_wide.as_ptr(),
        lp_parameters: params_wide.as_ptr(),
        lp_directory: std::ptr::null(),
        n_show: SW_HIDE,
        h_inst_app: std::ptr::null_mut(),
        lp_id_list: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: std::ptr::null_mut(),
        dw_hot_key: 0,
        h_icon_or_monitor: std::ptr::null_mut(),
        h_process: std::ptr::null_mut(),
    };

    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == ERROR_CANCELLED {
            bail!(
                "Administrator permission was declined — Airglow needs elevation once to update {}",
                script_path.display()
            );
        }
        bail!("Could not launch elevated update swapper (Win32 error {code})");
    }
    Ok(())
}

/// Verifies `staged` and spawns the detached PowerShell swap script to replace `target` once the
/// current Airglow process exits, requesting UAC elevation (`ShellExecuteExW` `"runas"`) ONLY when
/// `target`'s install folder is not user-writable (e.g. `C:\Program Files\Airglow`).
pub fn launch_staged_update(staged: &Path, target: &Path) -> Result<()> {
    if !cfg!(windows) || cfg!(test) || crate::engine::hardware_output_disabled() {
        bail!("In-place updates are unavailable in this session.");
    }
    if !staged.is_file() {
        bail!("Staged update binary not found at {}", staged.display());
    }
    verify_staged_update_sha256(staged)?;
    verify_windows_image(fs::File::open(staged)?)?;
    let Some(target_dir) = target.parent().filter(|p| !p.as_os_str().is_empty()) else {
        bail!(
            "Cannot determine target install folder for {}",
            target.display()
        );
    };
    if !target_dir.is_dir() {
        bail!(
            "Target install folder does not exist: {}",
            target_dir.display()
        );
    }
    let needs_elevation = check_install_dir_writable(target).is_err();
    let pid = std::process::id();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let temp_dir = std::env::temp_dir();
        let err_log_path = update_error_log_path();
        let (script_path, mut script_file) = reserve_unique_swap_script(&temp_dir, pid)?;
        let script = build_swap_script(pid, staged, target, &script_path, &err_log_path);
        let write_res = script_file
            .write_all(&swap_script_bytes(&script))
            .and_then(|_| script_file.sync_all());
        drop(script_file);
        if let Err(e) = write_res {
            let _ = fs::remove_file(&script_path);
            return Err(e).context("write update swap script");
        }

        let ps_exe = system_powershell_exe();
        let launch_res = if needs_elevation {
            spawn_swap_powershell_elevated(&ps_exe, &script_path)
        } else {
            std::process::Command::new(&ps_exe)
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                    "-WindowStyle",
                    "Hidden",
                    "-File",
                    &script_path.to_string_lossy(),
                ])
                .creation_flags(UPDATE_SPAWNER_CREATION_FLAGS)
                .spawn()
                .map(|_| ())
                .context("launch detached update swapper")
        };
        if let Err(e) = launch_res {
            let _ = fs::remove_file(&script_path);
            return Err(e);
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (needs_elevation, pid);
        bail!("In-place restart updates are only supported on Windows")
    }
}

/// Spawns a detached PowerShell swap script that waits for the current Airglow process to exit,
/// replaces `current_exe()` with `staged_exe`, and relaunches Airglow cleanly.
pub fn apply_staged_update_and_restart(staged_exe: &str) -> Result<()> {
    if !cfg!(windows) || cfg!(test) || crate::engine::hardware_output_disabled() {
        bail!("In-place updates are unavailable in this session.");
    }
    let staged = PathBuf::from(staged_exe);
    let current = std::env::current_exe().context("resolve current executable path")?;
    launch_staged_update(&staged, &current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_v_prefix_prereleases_and_build_metadata() {
        assert!(is_newer_version("2.0.0", "2.0.1"));
        assert!(is_newer_version("2.0.0", "v2.1.0"));
        assert!(is_newer_version("v2.0.0", "V3.0.0"));
        assert!(!is_newer_version("2.0.0", "2.0.0"));
        assert!(!is_newer_version("2.0.0", "v2.0.0"));
        assert!(!is_newer_version("2.1.0", "2.0.9"));

        // Pre-release vs stable
        assert!(is_newer_version("2.1.0-beta.1", "2.1.0"));
        assert!(!is_newer_version("2.1.0", "2.1.0-beta.1"));
        assert!(is_newer_version("2.0.0", "2.1.0-beta.1"));
        assert!(is_newer_version("2.1.0-alpha.1", "2.1.0-beta.1"));
        assert!(is_newer_version("2.1.0-beta.2", "2.1.0-beta.10"));
        assert!(is_newer_version("2.1.0-beta.1", "2.1.0-rc.1"));
        assert!(is_newer_version("2.1.0-beta", "2.1.0-beta.1"));

        // Build metadata ignored
        assert!(!is_newer_version("2.0.0+abc", "2.0.0+def"));
        assert!(is_newer_version("2.0.0+abc", "2.0.1+xyz"));

        // Invalid versions return false
        assert!(!is_newer_version("2.0.0", ""));
        assert!(!is_newer_version("2.0.0", "not-a-version"));
        assert!(!is_newer_version("invalid", "2.1.0"));
    }

    fn fixture_release(tag: &str, names: &[&str]) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.into(),
            body: Some("Release notes".into()),
            html_url: "https://example.invalid/untrusted".into(),
            draft: false,
            prerelease: false,
            assets: names
                .iter()
                .map(|&name| GitHubAsset {
                    name: name.into(),
                    browser_download_url: format!("{GITHUB_RELEASES_WEB}/download/{tag}/{name}"),
                })
                .collect(),
        }
    }

    #[test]
    fn release_selection_respects_stable_vs_beta_channel_and_extracts_assets() {
        let windows = |tag| fixture_release(tag, &["Airglow.exe", "SHA256SUMS.txt"]);
        let mut draft = windows("v9.9.9");
        draft.draft = true;
        let mut flagged_beta = windows("v3.4.0-beta.1");
        flagged_beta.prerelease = true;
        let releases = [
            draft,
            // Even a mislabeled Linux release with complete Windows assets
            // must never outrank the real Windows release.
            windows("linux-v9.0.0"),
            fixture_release("v8.0.0", &["Airglow-Setup-8.0.0-linux-x86_64.deb"]),
            fixture_release("v7.0.0", &["Airglow.exe"]),
            fixture_release("v6.0.0", &["Airglow-linux.exe", "SHA256SUMS.txt"]),
            flagged_beta,
            windows("v3.3.0"),
        ];
        for (channel, version, is_prerelease) in [
            (UpdateChannel::Stable, "3.3.0", false),
            (UpdateChannel::Beta, "3.4.0-beta.1", true),
        ] {
            let url = format!("{GITHUB_RELEASES_WEB}/download/v{version}");
            assert_eq!(
                select_release_for_channel(&releases, "3.2.0", channel, "10:00".into()),
                UpdateStatus::Available {
                    current: "3.2.0".into(),
                    latest: version.into(),
                    notes: "Release notes".into(),
                    html_url: format!("{GITHUB_RELEASES_WEB}/tag/v{version}"),
                    exe_url: Some(format!("{url}/Airglow.exe")),
                    sha256_url: Some(format!("{url}/SHA256SUMS.txt")),
                    is_prerelease,
                }
            );
        }
        assert!(matches!(
            select_release_for_channel(&releases, "3.3.0", UpdateChannel::Stable, "10:05".into()),
            UpdateStatus::UpToDate { .. }
        ));
    }

    #[test]
    fn existing_windows_semver_parser_cannot_recognize_linux_tags() {
        for tag in ["linux-v3.4.0-beta.1", "linux-v99.0.0"] {
            assert!(parse_semver(tag).is_none());
            assert!(!is_newer_version("3.3.0", tag));
        }
    }

    #[test]
    fn windows_only_hotfix_reaches_only_windows_beta_clients() {
        let windows = |tag| fixture_release(tag, &["Airglow.exe", "SHA256SUMS.txt"]);
        let releases = [
            windows("v3.4.0-beta.1"),
            fixture_release(
                "linux-v3.4.0-beta.1",
                &[
                    "Airglow-Setup-3.4.0-beta.1-linux-x86_64.deb",
                    "Airglow-Setup-3.4.0-beta.1-linux-x86_64.rpm",
                ],
            ),
            windows("v3.4.0-beta.2"),
            windows("v3.3.0"),
        ];
        let select = |current: &str, channel, ext| {
            select_platform_release(&releases, current, channel, "10:00".into(), ext)
        };
        let url = format!("{GITHUB_RELEASES_WEB}/download/v3.4.0-beta.2");
        assert_eq!(
            select("3.4.0-beta.1", UpdateChannel::Beta, None),
            UpdateStatus::Available {
                current: "3.4.0-beta.1".into(),
                latest: "3.4.0-beta.2".into(),
                notes: "Release notes".into(),
                html_url: format!("{GITHUB_RELEASES_WEB}/tag/v3.4.0-beta.2"),
                exe_url: Some(format!("{url}/Airglow.exe")),
                sha256_url: Some(format!("{url}/SHA256SUMS.txt")),
                is_prerelease: true,
            }
        );
        for status in [
            select("3.3.0", UpdateChannel::Stable, None),
            select("3.4.0-beta.2", UpdateChannel::Beta, None),
            select("3.4.0-beta.1", UpdateChannel::Beta, Some("deb")),
            select("3.4.0-beta.1", UpdateChannel::Beta, Some("rpm")),
        ] {
            assert!(matches!(status, UpdateStatus::UpToDate { .. }));
        }
    }

    #[test]
    fn windows_rejects_cross_release_links_even_with_correct_asset_names() {
        let mut win = fixture_release("v3.4.0", &["Airglow.exe", "SHA256SUMS.txt"]);
        for (idx, wrong) in [
            (0, release_asset_url("linux-v3.4.0", "Airglow.exe")),
            (
                0,
                release_asset_url("v3.4.0", "Airglow-Setup-3.4.0-linux-x86_64.rpm"),
            ),
            (1, release_asset_url("v3.3.0", "SHA256SUMS.txt")),
            (1, "https://example.invalid/SHA256SUMS.txt".into()),
        ] {
            let saved = std::mem::replace(&mut win.assets[idx].browser_download_url, wrong);
            assert!(compatible_version(&win, None).is_none());
            win.assets[idx].browser_download_url = saved;
        }
    }

    #[test]
    fn windows_image_guard_rejects_linux_packages_and_wrong_architecture() {
        use std::io::Cursor;
        let mut bytes = vec![0; 1024];
        for magic in [&b"\x7fELF"[..], b"!<arch>\n", b"\xed\xab\xee\xdb"] {
            bytes[..magic.len()].copy_from_slice(magic);
            assert!(verify_windows_image(Cursor::new(&bytes)).is_err());
        }
        bytes[..2].copy_from_slice(b"MZ");
        bytes[60..64].copy_from_slice(&128_u32.to_le_bytes());
        bytes[128..134].copy_from_slice(b"PE\0\0\x64\x86");
        bytes[150] = 2;
        bytes[152..154].copy_from_slice(&[0x0b, 0x02]);
        verify_windows_image(Cursor::new(&bytes)).unwrap();
        bytes[151] = 0x20;
        assert!(verify_windows_image(Cursor::new(&bytes)).is_err());
        bytes[151] = 0;
        bytes[132..134].copy_from_slice(&0xaa64_u16.to_le_bytes());
        assert!(verify_windows_image(Cursor::new(&bytes)).is_err());
        assert!(verify_windows_image(Cursor::new(&bytes[..125])).is_err());
        #[cfg(all(windows, target_arch = "x86_64"))]
        verify_windows_image(fs::File::open(std::env::current_exe().unwrap()).unwrap()).unwrap();
    }

    #[test]
    fn linux_installer_marker_matches_only_supported_machine_formats() {
        assert_eq!(linux_package_extension("x86_64", "deb\n"), Some("deb"));
        assert_eq!(linux_package_extension("x86_64", "rpm\n"), Some("rpm"));
        assert_eq!(linux_package_extension("aarch64", "deb"), None);
        for marker in ["", "deb\nrpm", "exe", "../deb", "linux"] {
            assert_eq!(linux_package_extension("x86_64", marker), None);
        }
    }

    #[test]
    fn linux_checks_select_the_newest_matching_package_without_exposing_executables() {
        let release =
            |version: &str, names: &[&str]| fixture_release(&format!("linux-v{version}"), names);
        let mut draft = release("8.0.0", &["Airglow-Setup-8.0.0-linux-x86_64.deb"]);
        draft.draft = true;
        let releases = [
            draft,
            fixture_release("v9.0.0", &["Airglow-Setup-9.0.0-linux-x86_64.deb"]),
            release("7.0.0", &["Airglow.exe", "SHA256SUMS.txt"]),
            release(
                "6.0.0",
                &[
                    "Airglow-Setup-6.0.0-linux-aarch64.deb",
                    "Airglow-Setup-5.0.0-linux-x86_64.deb",
                    "Airglow-Setup-6.0.0-linux-x86_64.deb.asc",
                ],
            ),
            release(
                "5.0.0-beta.2",
                &["Airglow-Setup-5.0.0-beta.2-linux-x86_64.deb"],
            ),
            release("4.1.0", &["Airglow-Setup-4.1.0-linux-x86_64.rpm"]),
            release(
                "4.0.0",
                &[
                    "Airglow-Setup-4.0.0-linux-x86_64.deb",
                    "Airglow.exe",
                    "SHA256SUMS.txt",
                ],
            ),
        ];
        let select = |current: &str, channel, ext| {
            select_platform_release(&releases, current, channel, "10:00".into(), Some(ext))
        };
        for (channel, ext, expected, prerelease) in [
            (UpdateChannel::Stable, "deb", "4.0.0", false),
            (UpdateChannel::Stable, "rpm", "4.1.0", false),
            (UpdateChannel::Beta, "deb", "5.0.0-beta.2", true),
        ] {
            assert_eq!(
                select("3.0.0", channel, ext),
                UpdateStatus::Available {
                    current: "3.0.0".into(),
                    latest: expected.into(),
                    notes: "Release notes".into(),
                    html_url: format!(
                        "{GITHUB_RELEASES_WEB}/download/linux-v{expected}/Airglow-Setup-{expected}-linux-x86_64.{ext}"
                    ),
                    exe_url: None,
                    sha256_url: None,
                    is_prerelease: prerelease,
                }
            );
        }
        assert!(matches!(
            select("4.0.0", UpdateChannel::Stable, "deb"),
            UpdateStatus::UpToDate { .. }
        ));
    }

    #[test]
    fn isolated_update_checks_never_access_the_network_or_swapper() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        assert_eq!(
            runtime.block_on(check_github_updates_async(UpdateChannel::Stable)),
            UpdateStatus::Idle
        );
        let status = runtime.block_on(download_update_with_progress_async(
            release_asset_url("v999.0.0", "Airglow.exe"),
            Some(release_asset_url("v999.0.0", "SHA256SUMS.txt")),
            "999.0.0".into(),
            |_| panic!("unexpected download"),
        ));
        #[cfg(not(windows))]
        assert!(matches!(status, UpdateStatus::Error(message) if message.contains("package")));
        #[cfg(windows)]
        assert_eq!(status, UpdateStatus::Idle);
        assert!(take_last_update_error().is_none());
        assert!(apply_staged_update_and_restart("unused").is_err());
    }

    #[test]
    fn parses_sha256_sums_for_airglow_exe() {
        let hash_a = "a".repeat(64);
        let hash_b = "b".repeat(64);
        let manifest = format!("# checksums\n{hash_a}  other.zip\n{hash_b} *dist/Airglow.exe\n");
        assert_eq!(
            parse_sha256_sums(&manifest, "Airglow.exe"),
            Some(hash_b.clone())
        );
        assert_eq!(
            parse_sha256_sums(&hash_a, "Airglow.exe"),
            Some(hash_a.clone())
        );
        // Single line naming a DIFFERENT file must NOT match an unrelated target.
        let single_other = format!("{hash_a}  Airglow.exe\n");
        assert_eq!(
            parse_sha256_sums(&single_other, "Airglow-Helper-windows-x64.zip"),
            None
        );
        assert_eq!(parse_sha256_sums("invalid line", "Airglow.exe"), None);
    }

    #[test]
    fn release_selection_does_not_pick_setup_installer_as_self_update_exe() {
        let releases = [fixture_release(
            "v3.1.0",
            &["Airglow-Setup-3.1.0-windows-x64.exe", "SHA256SUMS.txt"],
        )];
        assert!(matches!(
            select_release_for_channel(&releases, "3.0.0", UpdateChannel::Stable, "12:00".into()),
            UpdateStatus::UpToDate { .. }
        ));
    }

    #[test]
    fn refuses_download_when_sha256_asset_is_missing() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("build test tokio runtime");
        let status = rt.block_on(download_update_async(
            "https://example.com/Airglow.exe".to_string(),
            None,
            "2.6.0".to_string(),
        ));
        match status {
            UpdateStatus::Error(msg) => {
                assert!(
                    msg.contains("SHA256SUMS.txt"),
                    "unexpected error message: {msg}"
                );
            }
            other => panic!("expected UpdateStatus::Error, got {other:?}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_updater_spawn_flags_are_valid_and_swap_script_preserves_backup() {
        use std::os::windows::process::CommandExt;

        // Mutually exclusive CREATE_NO_WINDOW | DETACHED_PROCESS causes ERROR_INVALID_PARAMETER (87).
        assert_eq!(
            UPDATE_SPAWNER_CREATION_FLAGS & 0x0000_0008,
            0,
            "DETACHED_PROCESS must never be combined with CREATE_NO_WINDOW"
        );

        let status = std::process::Command::new(system_powershell_exe())
            .args(["-NoProfile", "-NonInteractive", "-Command", "exit 0"])
            .creation_flags(UPDATE_SPAWNER_CREATION_FLAGS)
            .status()
            .expect("powershell.exe spawn with UPDATE_SPAWNER_CREATION_FLAGS must succeed");
        assert!(status.success());

        let script = build_swap_script(
            4242,
            Path::new(r"C:\Users\demo\AppData\Local\Airglow\Airglow.new.exe"),
            Path::new(r"C:\Program Files\Airglow\Airglow.exe"),
            Path::new(r"C:\Temp\airglow-apply-update-4242.ps1"),
            Path::new(r"C:\Users\demo\AppData\Local\Airglow\update-last-error.log"),
        );
        // Must stage locally into $target.new.tmp and guard backup with $backedUp so retries
        // never clobber a good $backup with a partial $target.
        assert!(script.contains("$stageLocal = \"$target.new.tmp\""));
        let backed_up_if = script
            .find("if ((-not $backedUp) -and (Test-Path -LiteralPath $target))")
            .unwrap();
        let backup_rm = script.find("Remove-Item -LiteralPath $backup").unwrap();
        assert!(backup_rm > backed_up_if);
        // Must use ProcessStartInfo with UseShellExecute = $true (immune to `[`/`]` paths on PS 5.1).
        assert!(!script.contains("Start-Process -FilePath"));
        assert!(script.contains("System.Diagnostics.ProcessStartInfo"));
        assert!(script.contains("$psi.UseShellExecute = $true"));
        assert!(script.contains("[System.Diagnostics.Process]::Start($psi)"));
        assert!(script.contains(r"C:\Users\demo\AppData\Local\Airglow\update-last-error.log"));
        // Error log must NOT be written into $targetDir (which may be read-only Program Files),
        // and directory creation must use .NET CreateDirectory (immune to `[`/`]` wildcard paths).
        assert!(!script.contains("Join-Path $targetDir 'update-last-error.log'"));
        assert!(script.contains("[System.IO.Directory]::CreateDirectory($errLogDir)"));
        assert!(!script.contains("New-Item -ItemType Directory"));
        // On failure, relaunch must be wrapped in try/catch so $self cleanup always runs.
        let else_block = &script[script.find("} else {").unwrap()..];
        let backup_restore_end = else_block
            .find("if ($backedUp -and (Test-Path -LiteralPath $backup))")
            .unwrap();
        let relaunch_pos = else_block
            .rfind("try { Start-AirglowProcess $target $targetDir } catch {}")
            .unwrap();
        assert!(relaunch_pos > backup_restore_end);
        assert!(
            else_block[backup_restore_end..relaunch_pos]
                .contains("if (Test-Path -LiteralPath $target)")
        );

        // Inside `if ($swapped)`, $backup must only be deleted AFTER Start-AirglowProcess succeeds, and
        // catch must log to $errLog and roll back $backup -> $target before relaunch.
        let swapped_block_start = script.find("if ($swapped) {").unwrap();
        let else_pos = script.find("} else {").unwrap();
        let swapped_block = &script[swapped_block_start..else_pos];
        let start_pos = swapped_block
            .find("Start-AirglowProcess $target $targetDir")
            .unwrap();
        let swapped_backup_rm = swapped_block
            .find("Remove-Item -LiteralPath $backup")
            .unwrap();
        let catch_pos = swapped_block.find("} catch {").unwrap();
        assert!(
            swapped_backup_rm > start_pos && swapped_backup_rm < catch_pos,
            "swapped branch must remove $backup only after Start-AirglowProcess succeeds"
        );
        let catch_block = &swapped_block[catch_pos..];
        assert!(catch_block.contains("Set-Content -LiteralPath $errLog"));
        let catch_restore = catch_block
            .find("if ($backedUp -and (Test-Path -LiteralPath $backup))")
            .unwrap();
        let catch_relaunch = catch_block
            .find("Start-AirglowProcess $target $targetDir")
            .unwrap();
        assert!(catch_relaunch > catch_restore);
    }

    #[test]
    fn empty_local_app_data_env_is_ignored_instead_of_yielding_relative_paths() {
        use std::ffi::OsStr;
        assert_eq!(resolve_local_app_data(None), None);
        assert_eq!(resolve_local_app_data(Some(OsStr::new(""))), None);
        assert_eq!(resolve_local_app_data(Some(OsStr::new("   "))), None);
        assert_eq!(
            resolve_local_app_data(Some(OsStr::new(r"C:\Users\Alice\AppData\Local"))),
            Some(PathBuf::from(r"C:\Users\Alice\AppData\Local"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn swap_script_is_written_with_a_utf8_bom_so_non_ascii_paths_survive() {
        let script = build_swap_script(
            1,
            Path::new(r"C:\Users\Jürgen\AppData\Local\Airglow\Airglow.new.exe"),
            Path::new(r"C:\Users\Jürgen\AppData\Local\Airglow\Airglow.exe"),
            Path::new(r"C:\Temp\s.ps1"),
            Path::new(r"C:\Users\Jürgen\AppData\Local\Airglow\update-last-error.log"),
        );
        let bytes = swap_script_bytes(&script);
        assert_eq!(bytes[..3], [0xEF, 0xBB, 0xBF]);
        assert!(
            String::from_utf8(bytes[3..].to_vec())
                .unwrap()
                .contains("Jürgen")
        );
    }

    #[test]
    fn install_dir_writability_and_take_last_update_error_work() {
        let dir =
            std::env::temp_dir().join(format!("airglow_upd_check_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Writable dir passes and leaves no probe file behind.
        check_install_dir_writable(&dir.join("Airglow.exe")).expect("temp dir is writable");
        let leftover: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(leftover.is_empty(), "probe file should be cleaned up");

        // Missing parent dir fails with an actionable error message.
        let missing = dir.join("nonexistent-subdir").join("Airglow.exe");
        let err = check_install_dir_writable(&missing)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not writable"), "err: {err}");

        // take_last_update_error_from strips UTF-8 BOM, returns message once, and deletes log.
        let log_path = dir.join("update-last-error.log");
        assert_eq!(take_last_update_error_from(&log_path), None);
        fs::write(&log_path, "\u{FEFF}Access to the path is denied.\r\n").unwrap();
        assert_eq!(
            take_last_update_error_from(&log_path).as_deref(),
            Some("Access to the path is denied.")
        );
        assert!(!log_path.exists());
        assert_eq!(take_last_update_error_from(&log_path), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn streaming_sha256_matches_nist_fips_180_4_vectors() {
        // Empty string
        let h_empty = StreamingSha256::new().unwrap();
        assert_eq!(
            encode_sha256_hex_lower(&h_empty.finish().unwrap()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );

        // "abc" split across multiple chunks
        let mut h_abc = StreamingSha256::new().unwrap();
        h_abc.update(b"a").unwrap();
        h_abc.update(b"bc").unwrap();
        assert_eq!(
            encode_sha256_hex_lower(&h_abc.finish().unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        // Two-block standard NIST vector
        let mut h_multi = StreamingSha256::new().unwrap();
        h_multi.update(b"abcdbcdecdefdefgefghfghighijhijk").unwrap();
        h_multi.update(b"ijkljklmklmnlmnomnopnopq").unwrap();
        assert_eq!(
            encode_sha256_hex_lower(&h_multi.finish().unwrap()),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn staged_update_sha256_reverification_and_unique_script_work() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_upd_stage_verify_{}_{}",
            std::process::id(),
            unique_file_nonce()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let staged = dir.join("Airglow.new.exe");
        fs::write(&staged, b"abc").unwrap();
        // Missing sidecar must fail verification.
        assert!(verify_staged_update_sha256(&staged).is_err());

        // Matching sidecar passes; tampered binary fails.
        write_staged_sha256_sidecar(
            &staged,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        )
        .unwrap();
        assert!(verify_staged_update_sha256(&staged).is_ok());
        fs::write(&staged, b"xyz").unwrap();
        assert!(verify_staged_update_sha256(&staged).is_err());

        #[cfg(windows)]
        {
            let (p1, f1) = reserve_unique_swap_script(&dir, 42).unwrap();
            let (p2, f2) = reserve_unique_swap_script(&dir, 42).unwrap();
            drop((f1, f2));
            assert_ne!(p1, p2);
            assert!(p1.is_file() && p2.is_file());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_sums_supports_spaces_exact_relpath_priority_and_rejects_bsd_lines() {
        let h1 = "1".repeat(64);
        let h2 = "2".repeat(64);
        let h3 = "3".repeat(64);
        let sums = format!(
            "SHA256 (Airglow.exe) = {}\n\
             {h1}  nested/Airglow.exe\n\
             {h2} *Airglow.exe\n\
             {h3} *dist/Airglow Portable (windows x64).exe\n",
            "f".repeat(64)
        );
        // Exact top-level match beats nested basename match.
        assert_eq!(parse_sha256_sums(&sums, "Airglow.exe"), Some(h2));
        // Exact relative path match selects nested entry.
        assert_eq!(parse_sha256_sums(&sums, "nested/Airglow.exe"), Some(h1));
        // Filenames with spaces match both by basename and by relative path.
        assert_eq!(
            parse_sha256_sums(&sums, "Airglow Portable (windows x64).exe"),
            Some(h3.clone())
        );
        assert_eq!(
            parse_sha256_sums(&sums, "dist/Airglow Portable (windows x64).exe"),
            Some(h3)
        );
        // BSD-only manifest is rejected cleanly.
        let bsd_only = format!("SHA256 (Airglow.exe) = {}\n", "a".repeat(64));
        assert_eq!(parse_sha256_sums(&bsd_only, "Airglow.exe"), None);
    }

    #[test]
    fn etag_cache_persists_to_disk_unique_parts_and_relaunch_arg_filtering() {
        assert_eq!(BETA_RELEASES_PER_PAGE, 2 * 15);
        let dir = std::env::temp_dir().join(format!(
            "airglow_etag_persist_{}_{}",
            std::process::id(),
            unique_file_nonce()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let dest = dir.join("Airglow.new.exe");
        let part_a = unique_part_path(&dest);
        let part_b = unique_part_path(&dest);
        assert_ne!(part_a, part_b);
        assert!(part_a.to_string_lossy().ends_with(".part"));
        assert_ne!(part_a, dest.with_extension("exe.part"));

        // Non-writable target directory stages into %LOCALAPPDATA%\Airglow\updates\Airglow.new.exe.
        let non_writable = dir.join("missing-program-files").join("Airglow.exe");
        let staged_for_ro = resolve_staging_dest_for_exe(Some(&non_writable));
        assert!(
            staged_for_ro
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("updates")),
            "staged_for_ro: {}",
            staged_for_ro.display()
        );

        let cache_file = dir.join("update-etag-cache.json");
        let mut map = HashMap::new();
        map.insert(
            UpdateChannel::Beta,
            CachedReleaseCheck {
                etag: "W/\"etag-123\"".to_string(),
                releases: vec![GitHubRelease {
                    tag_name: "v9.0.0-beta.1".to_string(),
                    body: Some("Notes".to_string()),
                    html_url: "https://example.com".to_string(),
                    draft: false,
                    prerelease: true,
                    assets: Vec::new(),
                }],
            },
        );
        save_etag_cache_to(&cache_file, &map);
        let reloaded = load_etag_cache_from(&cache_file);
        assert_eq!(reloaded, map);

        // Safe relaunch args filter drops arbitrary/unknown flags and preserves allowlisted ones.
        let filtered = filter_safe_relaunch_args([
            "--background",
            "--evil-flag",
            "C:\\arbitrary.txt",
            "--COMPACT",
            "--background",
            "--minimized",
        ]);
        assert_eq!(filtered, vec!["--background", "--compact", "--minimized"]);

        #[cfg(windows)]
        {
            let script = build_swap_script_with_args(
                777,
                Path::new(r"C:\Users\demo\AppData\Local\Airglow\updates\Airglow.new.exe"),
                Path::new(r"C:\Program Files\Airglow\Airglow.exe"),
                Path::new(r"C:\Temp\swap.ps1"),
                Path::new(r"C:\Users\demo\AppData\Local\Airglow\update-last-error.log"),
                &[
                    "--background".to_string(),
                    "--injected".to_string(),
                    "--minimized".to_string(),
                ],
            );
            assert!(script.contains("$launchArgs = '--background --minimized'"));
            assert!(!script.contains("--injected"));
            assert!(script.contains("if ($launchArgs) { $psi.Arguments = $launchArgs }"));
            assert!(script.contains("($p.ProcessName -like 'airglow*')"));
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
