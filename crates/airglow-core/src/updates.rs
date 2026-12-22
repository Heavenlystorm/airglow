//! Native Rust GitHub auto-updater: release checking with ETag caching, chunked HTTPS download
//! with progress, streaming hardware-accelerated SHA-256 verification, and detached self-swap restart.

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

pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/Heavenlystorm/airglow/releases";
pub const GITHUB_RELEASES_WEB: &str = "https://github.com/Heavenlystorm/airglow/releases";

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

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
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
            .then_with(|| match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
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
            })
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

fn contains_ascii_icase(haystack: &str, needle_lower: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle_lower.is_empty() {
        return true;
    }
    if h.len() < needle_lower.len() {
        return false;
    }
    h.windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

fn ends_with_ascii_icase(s: &str, suffix_lower: &[u8]) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < suffix_lower.len() {
        return false;
    }
    bytes[bytes.len() - suffix_lower.len()..]
        .iter()
        .zip(suffix_lower)
        .all(|(&a, &b)| a.to_ascii_lowercase() == b)
}

fn select_release_for_channel(
    releases: &[GitHubRelease],
    current: &str,
    channel: UpdateChannel,
    checked_at: String,
) -> UpdateStatus {
    let mut best: Option<(&GitHubRelease, ParsedSemver)> = None;
    for rel in releases {
        if rel.draft {
            continue;
        }
        let Some(ver) = parse_semver(&rel.tag_name) else {
            continue;
        };
        let is_pre = rel.prerelease || !ver.prerelease.is_empty();
        if channel == UpdateChannel::Stable && is_pre {
            continue;
        }
        let replace = match &best {
            None => true,
            Some((_, best_ver)) => ver > *best_ver,
        };
        if replace {
            best = Some((rel, ver));
        }
    }

    let Some((rel, ver)) = best else {
        return UpdateStatus::UpToDate {
            current: clean_version_label(current),
            checked_at,
        };
    };

    if !is_newer_version(current, &rel.tag_name) {
        return UpdateStatus::UpToDate {
            current: clean_version_label(current),
            checked_at,
        };
    }

    let exe_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("airglow.exe"))
        .or_else(|| {
            rel.assets.iter().find(|a| {
                ends_with_ascii_icase(&a.name, b".exe")
                    && contains_ascii_icase(&a.name, b"airglow")
                    && !contains_ascii_icase(&a.name, b"setup")
                    && !contains_ascii_icase(&a.name, b"installer")
            })
        })
        .map(|a| a.browser_download_url.clone());

    let sha256_url = rel
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("sha256sums.txt"))
        .or_else(|| {
            rel.assets.iter().find(|a| {
                contains_ascii_icase(&a.name, b"sha256")
                    && ends_with_ascii_icase(&a.name, b".txt")
            })
        })
        .map(|a| a.browser_download_url.clone());

    let html_url = if rel.html_url.trim().is_empty() {
        GITHUB_RELEASES_WEB.to_string()
    } else {
        rel.html_url.clone()
    };

    let notes = rel
        .body
        .as_deref()
        .unwrap_or("")
        .trim()
        .chars()
        .take(2000)
        .collect::<String>();

    UpdateStatus::Available {
        current: clean_version_label(current),
        latest: clean_version_label(&rel.tag_name),
        notes,
        html_url,
        exe_url,
        sha256_url,
        is_prerelease: rel.prerelease || !ver.prerelease.is_empty(),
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

struct CachedReleaseCheck {
    etag: String,
    status: UpdateStatus,
}

fn etag_cache() -> &'static Mutex<HashMap<UpdateChannel, CachedReleaseCheck>> {
    static CACHE: OnceLock<Mutex<HashMap<UpdateChannel, CachedReleaseCheck>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Checks GitHub Releases for a newer Airglow build on the chosen `channel`.
pub async fn check_github_updates_async(channel: UpdateChannel) -> UpdateStatus {
    let client = match shared_http_client() {
        Ok(c) => c,
        Err(e) => return UpdateStatus::Error(format!("Update client error: {e}")),
    };
    let url = match channel {
        UpdateChannel::Stable => format!("{GITHUB_RELEASES_API}/latest"),
        UpdateChannel::Beta => format!("{GITHUB_RELEASES_API}?per_page=5"),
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
        return match &entry.status {
            UpdateStatus::UpToDate { current, .. } => UpdateStatus::UpToDate {
                current: current.clone(),
                checked_at: now_checked_label(),
            },
            other => other.clone(),
        };
    }
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return UpdateStatus::Error(
            "GitHub API rate limit reached — try again in a few minutes.".to_string(),
        );
    }
    if status.as_u16() == 404 {
        if let Ok(mut map) = etag_cache().lock() {
            map.remove(&channel);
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

    let outcome = match channel {
        UpdateChannel::Stable => match resp.json::<GitHubRelease>().await {
            Ok(rel) => select_release_for_channel(
                std::slice::from_ref(&rel),
                current_version(),
                channel,
                now_checked_label(),
            ),
            Err(e) => return UpdateStatus::Error(format!("Invalid GitHub release data: {e}")),
        },
        UpdateChannel::Beta => match resp.json::<Vec<GitHubRelease>>().await {
            Ok(list) => {
                select_release_for_channel(&list, current_version(), channel, now_checked_label())
            }
            Err(e) => return UpdateStatus::Error(format!("Invalid GitHub release data: {e}")),
        },
    };

    if let Some(etag) = new_etag
        && let Ok(mut map) = etag_cache().lock()
    {
        map.insert(
            channel,
            CachedReleaseCheck {
                etag,
                status: outcome.clone(),
            },
        );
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

/// Resolves the staging path for a downloaded update (`%LOCALAPPDATA%\Airglow\Airglow.new.exe`,
/// falling back alongside the current executable).
pub fn staged_update_path() -> PathBuf {
    if let Some(local_app_data) = resolve_local_app_data(std::env::var_os("LOCALAPPDATA").as_deref())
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
    if let Some(local_app_data) = resolve_local_app_data(std::env::var_os("LOCALAPPDATA").as_deref())
    {
        return local_app_data.join("Airglow").join("update-last-error.log");
    }
    std::env::temp_dir().join("airglow-update-last-error.log")
}

/// Reads and removes any error written by the detached update swapper on the previous restart
/// attempt. Returns `None` when no log exists or it is blank.
pub fn take_last_update_error() -> Option<String> {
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
/// `target_filename` (case-insensitive), or a sole standalone 64-hex-char hash (with no filename
/// token) if only one hash line exists.
pub fn parse_sha256_sums(contents: &str, target_filename: &str) -> Option<String> {
    let target_lower = target_filename.trim().to_ascii_lowercase();
    let mut bare_single_hash: Option<String> = None;
    let mut hash_count = 0usize;

    for raw_line in contents.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let Some(first) = tokens.next() else {
            continue;
        };
        let is_hex64 = first.len() == 64 && first.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_hex64 {
            continue;
        }
        let digest = first.to_ascii_lowercase();
        hash_count += 1;

        if let Some(rest) = tokens.next() {
            let file_token = rest
                .trim_start_matches('*')
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(rest)
                .to_ascii_lowercase();
            if file_token == target_lower {
                return Some(digest);
            }
        } else {
            bare_single_hash = Some(digest);
        }
    }

    if hash_count == 1 {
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
                bail!("CNG BCryptOpenAlgorithmProvider(SHA256) failed: 0x{:08x}", st as u32);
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
                let st = unsafe {
                    BCryptHashData(self.hash, chunk.as_ptr(), chunk.len() as u32, 0)
                };
                if st < 0 {
                    bail!("CNG BCryptHashData failed: 0x{:08x}", st as u32);
                }
            }
            Ok(())
        }

        pub fn finish(self) -> Result<[u8; 32]> {
            let mut digest = [0u8; 32];
            let st = unsafe {
                BCryptFinishHash(self.hash, digest.as_mut_ptr(), digest.len() as u32, 0)
            };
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
        bail!("Staged update checksum file {} is invalid", sidecar.display());
    }
    let actual = sha256_file_hex(staged)?;
    if actual != expected {
        bail!("Staged update SHA-256 mismatch (expected {expected}, got {actual})");
    }
    Ok(())
}

async fn read_sha256_sums_bounded(mut resp: reqwest::Response) -> std::result::Result<String, String> {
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
    if let Err(e) = check_current_exe_writable() {
        return UpdateStatus::Error(e.to_string());
    }

    let client = match shared_http_client() {
        Ok(c) => c,
        Err(e) => return UpdateStatus::Error(format!("Update client error: {e}")),
    };

    on_progress(0);

    const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
    let exe_asset_name = exe_url
        .split('?')
        .next()
        .unwrap_or(&exe_url)
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Airglow.exe");

    // Fetch mandatory SHA256SUMS.txt before downloading the binary.
    let expected_sha256 = match client
        .get(s_url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => match read_sha256_sums_bounded(resp).await {
            Ok(text) => match parse_sha256_sums(&text, exe_asset_name)
                .or_else(|| parse_sha256_sums(&text, "Airglow.exe"))
            {
                Some(hash) => hash,
                None => {
                    return UpdateStatus::Error(format!(
                        "SHA256SUMS.txt did not contain a valid {exe_asset_name} hash."
                    ));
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
        return UpdateStatus::Error(format!(
            "Download returned HTTP {}",
            resp.status().as_u16()
        ));
    }

    let total_bytes = resp.content_length();
    if total_bytes.is_some_and(|n| n > MAX_UPDATE_DOWNLOAD_BYTES) {
        return UpdateStatus::Error("Update download exceeded the 256 MB safety limit.".to_string());
    }
    let dest = staged_update_path();
    if let Some(parent) = dest.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        return UpdateStatus::Error(format!("Could not prepare update folder: {e}"));
    }
    let part_path = dest.with_extension("exe.part");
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

#[cfg(windows)]
fn build_swap_script(
    pid: u32,
    staged: &Path,
    target: &Path,
    self_script: &Path,
    err_log: &Path,
) -> String {
    let staged_q = ps_single_quote(&staged.to_string_lossy());
    let target_q = ps_single_quote(&target.to_string_lossy());
    let self_q = ps_single_quote(&self_script.to_string_lossy());
    let err_log_q = ps_single_quote(&err_log.to_string_lossy());
    let backup_q = ps_single_quote(&format!("{}.bak", target.to_string_lossy()));

    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
$appPid = {pid}\r\n\
$staged = {staged_q}\r\n\
$target = {target_q}\r\n\
$backup = {backup_q}\r\n\
$self = {self_q}\r\n\
$errLog = {err_log_q}\r\n\
$targetDir = [System.IO.Path]::GetDirectoryName($target)\r\n\
$errLogDir = [System.IO.Path]::GetDirectoryName($errLog)\r\n\
$stageLocal = \"$target.new.tmp\"\r\n\
function Start-AirglowProcess($exePath, $workDir) {{\r\n\
    $psi = New-Object System.Diagnostics.ProcessStartInfo\r\n\
    $psi.FileName = $exePath\r\n\
    if ($workDir) {{ $psi.WorkingDirectory = $workDir }}\r\n\
    $psi.UseShellExecute = $true\r\n\
    [void][System.Diagnostics.Process]::Start($psi)\r\n\
}}\r\n\
for ($i = 0; $i -lt 50; $i++) {{\r\n\
    if (-not (Get-Process -Id $appPid -ErrorAction SilentlyContinue)) {{ break }}\r\n\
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

/// Spawns a detached PowerShell swap script that waits for the current Airglow process to exit,
/// replaces `current_exe()` with `staged_exe`, and relaunches Airglow cleanly.
pub fn apply_staged_update_and_restart(staged_exe: &str) -> Result<()> {
    let staged = PathBuf::from(staged_exe);
    if !staged.is_file() {
        bail!("Staged update binary not found at {}", staged.display());
    }
    verify_staged_update_sha256(&staged)?;
    let current = std::env::current_exe().context("resolve current executable path")?;
    check_install_dir_writable(&current)?;
    let pid = std::process::id();

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;

        let temp_dir = std::env::temp_dir();
        let err_log_path = update_error_log_path();
        let (script_path, mut script_file) = reserve_unique_swap_script(&temp_dir, pid)?;
        let script = build_swap_script(pid, &staged, &current, &script_path, &err_log_path);
        let write_res = script_file
            .write_all(&swap_script_bytes(&script))
            .and_then(|_| script_file.sync_all());
        drop(script_file);
        if let Err(e) = write_res {
            let _ = fs::remove_file(&script_path);
            return Err(e).context("write update swap script");
        }
        let spawn_res = std::process::Command::new(system_powershell_exe())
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
            .spawn();
        if let Err(e) = spawn_res {
            let _ = fs::remove_file(&script_path);
            return Err(e).context("launch detached update swapper");
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = (staged, current, pid);
        bail!("In-place restart updates are only supported on Windows")
    }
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

    #[test]
    fn release_selection_respects_stable_vs_beta_channel_and_extracts_assets() {
        let releases = vec![
            GitHubRelease {
                tag_name: "v2.2.0-beta.1".to_string(),
                body: Some("Beta notes".to_string()),
                html_url: "https://github.com/Heavenlystorm/airglow/releases/tag/v2.2.0-beta.1"
                    .to_string(),
                draft: false,
                prerelease: true,
                assets: vec![
                    GitHubAsset {
                        name: "Airglow.exe".to_string(),
                        browser_download_url: "https://example.com/Airglow-beta.exe".to_string(),
                    },
                    GitHubAsset {
                        name: "SHA256SUMS.txt".to_string(),
                        browser_download_url: "https://example.com/SHA256SUMS.txt".to_string(),
                    },
                ],
            },
            GitHubRelease {
                tag_name: "v2.1.0".to_string(),
                body: Some("Stable release notes".to_string()),
                html_url: "https://github.com/Heavenlystorm/airglow/releases/tag/v2.1.0"
                    .to_string(),
                draft: false,
                prerelease: false,
                assets: vec![GitHubAsset {
                    name: "Airglow.exe".to_string(),
                    browser_download_url: "https://example.com/Airglow.exe".to_string(),
                }],
            },
            GitHubRelease {
                tag_name: "v9.9.9".to_string(),
                body: Some("Draft".to_string()),
                html_url: String::new(),
                draft: true,
                prerelease: false,
                assets: vec![],
            },
        ];

        // Stable channel skips prereleases and drafts
        let stable =
            select_release_for_channel(&releases, "2.0.0", UpdateChannel::Stable, "10:00".into());
        match stable {
            UpdateStatus::Available {
                current,
                latest,
                exe_url,
                sha256_url,
                is_prerelease,
                ..
            } => {
                assert_eq!(current, "2.0.0");
                assert_eq!(latest, "2.1.0");
                assert_eq!(exe_url.as_deref(), Some("https://example.com/Airglow.exe"));
                assert_eq!(sha256_url, None);
                assert!(!is_prerelease);
            }
            other => panic!("expected Available, got {other:?}"),
        }

        // Beta channel picks 2.2.0-beta.1
        let beta =
            select_release_for_channel(&releases, "2.0.0", UpdateChannel::Beta, "10:00".into());
        match beta {
            UpdateStatus::Available {
                latest,
                exe_url,
                sha256_url,
                is_prerelease,
                ..
            } => {
                assert_eq!(latest, "2.2.0-beta.1");
                assert_eq!(
                    exe_url.as_deref(),
                    Some("https://example.com/Airglow-beta.exe")
                );
                assert_eq!(
                    sha256_url.as_deref(),
                    Some("https://example.com/SHA256SUMS.txt")
                );
                assert!(is_prerelease);
            }
            other => panic!("expected Available, got {other:?}"),
        }

        // Already on 2.1.0 on Stable -> UpToDate
        let up_to_date =
            select_release_for_channel(&releases, "2.1.0", UpdateChannel::Stable, "10:05".into());
        assert_eq!(
            up_to_date,
            UpdateStatus::UpToDate {
                current: "2.1.0".to_string(),
                checked_at: "10:05".to_string(),
            }
        );
    }

    #[test]
    fn parses_sha256_sums_for_airglow_exe() {
        let hash_a = "a".repeat(64);
        let hash_b = "b".repeat(64);
        let manifest = format!(
            "# checksums\n{hash_a}  other.zip\n{hash_b} *dist/Airglow.exe\n"
        );
        assert_eq!(
            parse_sha256_sums(&manifest, "Airglow.exe"),
            Some(hash_b.clone())
        );
        assert_eq!(parse_sha256_sums(&hash_a, "Airglow.exe"), Some(hash_a.clone()));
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
        let releases = vec![GitHubRelease {
            tag_name: "v3.1.0".to_string(),
            body: None,
            html_url: "https://example.com/v3.1.0".to_string(),
            draft: false,
            prerelease: false,
            assets: vec![GitHubAsset {
                name: "Airglow-Setup-3.1.0-windows-x64.exe".to_string(),
                browser_download_url: "https://example.com/Airglow-Setup-3.1.0-windows-x64.exe"
                    .to_string(),
            }],
        }];
        match select_release_for_channel(&releases, "3.0.0", UpdateChannel::Stable, "12:00".into())
        {
            UpdateStatus::Available { exe_url, .. } => assert_eq!(exe_url, None),
            other => panic!("expected Available, got {other:?}"),
        }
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
        assert!(else_block[backup_restore_end..relaunch_pos].contains("if (Test-Path -LiteralPath $target)"));

        // Inside `if ($swapped)`, $backup must only be deleted AFTER Start-AirglowProcess succeeds, and
        // catch must log to $errLog and roll back $backup -> $target before relaunch.
        let swapped_block_start = script.find("if ($swapped) {").unwrap();
        let else_pos = script.find("} else {").unwrap();
        let swapped_block = &script[swapped_block_start..else_pos];
        let start_pos = swapped_block
            .find("Start-AirglowProcess $target $targetDir")
            .unwrap();
        let swapped_backup_rm = swapped_block.find("Remove-Item -LiteralPath $backup").unwrap();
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
        assert!(String::from_utf8(bytes[3..].to_vec()).unwrap().contains("Jürgen"));
    }

    #[test]
    fn install_dir_writability_and_take_last_update_error_work() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_upd_check_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Writable dir passes and leaves no probe file behind.
        check_install_dir_writable(&dir.join("Airglow.exe")).expect("temp dir is writable");
        let leftover: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(leftover.is_empty(), "probe file should be cleaned up");

        // Missing parent dir fails with an actionable error message.
        let missing = dir.join("nonexistent-subdir").join("Airglow.exe");
        let err = check_install_dir_writable(&missing).unwrap_err().to_string();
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
        h_multi
            .update(b"abcdbcdecdefdefgefghfghighijhijk")
            .unwrap();
        h_multi
            .update(b"ijkljklmklmnlmnomnopnopq")
            .unwrap();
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
}
