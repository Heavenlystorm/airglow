//! In-app one-click full-install support.
//!
//! Airglow's installer ships the setup helper and payloads next to the app, so an
//! installed copy already has everything. Portable copies use this module to find or
//! download the helper pack, verify it, run the elevated helper, and report the state
//! of the managed sensor/fan/OpenRGB backend.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use airglow_setup::manifest::BackendManifest;
use airglow_setup::paths::{
    backend_manifest_path, default_backend_dir, default_log_file, default_result_file,
    default_user, helper_pack_dir, helper_pack_zip_path,
};
use airglow_setup::payload::{PayloadKind, payload_path, sha256_file, verify_payload};
use airglow_setup::result::SetupResult;
use airglow_setup::win::{random_hex, version_at_least};
use airglow_setup::zip_extract::{extract_zip, find_file, remove_dir_all_retry, rename_retry};
use airglow_setup::{
    BACKEND_MANIFEST_NAME, HELPER_PACK_ASSET, LHM_ASSET, LHM_DIR_NAME, LHM_EXE, OPENRGB_ASSET,
    OPENRGB_DIR_NAME, OPENRGB_EXE, PAWNIO_ASSET, SETUP_EXE_NAME, VCREDIST_ASSET,
};

pub use airglow_setup::install::OpenRgbService;
pub use airglow_setup::manifest::BackendManifest as InstalledBackendManifest;
pub use airglow_setup::result::{SetupResult as BackendSetupResult, SetupStatus};

/// Fixed-name helper pack asset in the latest GitHub release. The app downloads this
/// and `SHA256SUMS.txt` from `/releases/latest/download/`.
pub const HELPER_PACK_URL: &str = "https://github.com/Heavenlystorm/airglow/releases/latest/download/Airglow-Helper-windows-x64.zip";
pub const HELPER_PACK_SUMS_URL: &str =
    "https://github.com/Heavenlystorm/airglow/releases/latest/download/SHA256SUMS.txt";

const HELPER_PACK_DIR: &str = "extracted";
/// Older helpers stop external OpenRGB processes and disable their sign-in
/// entries, even if the pinned hardware packages have not changed.
const MIN_MANAGED_OPENRGB_HELPER: &str = "3.4.0-beta.1";

/// Removes a temporary file on drop unless disarmed after a successful rename.
struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

fn unique_temp_path(dest: &Path, suffix: &str) -> PathBuf {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    dest.with_file_name(format!(
        "{name}.{}.{}.{suffix}",
        std::process::id(),
        random_hex(6)
    ))
}

fn write_sha256_sidecar_atomic(sidecar: &Path, actual_hex: &str) -> Result<(), String> {
    use std::io::Write;
    let tmp = unique_temp_path(sidecar, "tmp");
    let mut guard = TempFileGuard::new(tmp.clone());
    let mut file = std::fs::File::create(&tmp)
        .map_err(|e| format!("Could not create {}: {e}", tmp.display()))?;
    file.write_all(format!("{actual_hex}\n").as_bytes())
        .map_err(|e| format!("Could not write {}: {e}", tmp.display()))?;
    file.flush()
        .map_err(|e| format!("Could not flush {}: {e}", tmp.display()))?;
    file.sync_all()
        .map_err(|e| format!("Could not sync {}: {e}", tmp.display()))?;
    drop(file);
    rename_retry(&tmp, sidecar, 6)
        .map_err(|e| format!("Could not update helper checksum sidecar: {e}"))?;
    guard.disarm();
    Ok(())
}

fn commit_helper_pack(
    part: &Path,
    dest: &Path,
    actual_hex: &str,
    part_guard: &mut TempFileGuard,
) -> Result<(), String> {
    rename_retry(part, dest, 6).map_err(|e| format!("Could not cache the helper pack: {e}"))?;
    part_guard.disarm();
    let sidecar = helper_pack_sha256_sidecar(dest);
    write_sha256_sidecar_atomic(&sidecar, actual_hex)
}

fn remove_stale_result_file(result_path: &Path) -> Result<(), String> {
    match std::fs::remove_file(result_path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "Could not clear previous setup result {}: {e}",
            result_path.display()
        )),
    }
}

fn load_fresh_setup_result(
    result_path: &Path,
    exit_code: i32,
    succeeded: bool,
    launched_at: std::time::SystemTime,
) -> Option<SetupResult> {
    let meta = std::fs::metadata(result_path).ok()?;
    if let Ok(modified) = meta.modified()
        && launched_at
            .duration_since(modified)
            .is_ok_and(|age| age > Duration::from_secs(2))
    {
        return None;
    }
    let result = SetupResult::load(result_path)?;
    let launched_unix = launched_at
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if result.finished_at_unix > 0 && result.finished_at_unix.saturating_add(2) < launched_unix {
        return None;
    }
    let exit_ok = succeeded || (exit_code == 3010 && result.reboot_required);
    if result.ok && (!exit_ok || result.exit_code != exit_code) {
        return None;
    }
    Some(result)
}

/// Removes a temporary staging folder on drop so failed extractions leave no junk behind.
struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = remove_dir_all_retry(&self.0, 2);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperLocation {
    pub helper_exe: PathBuf,
    pub payload_dir: PathBuf,
    /// File version of the helper executable, when its PE metadata is readable.
    pub version: Option<String>,
    /// True when the helper came from the Airglow install folder (bundled) rather than
    /// the downloaded helper-pack cache.
    pub bundled: bool,
}

/// A pending driver replacement may require a second, user-approved run.
/// The protected installation manifest is authoritative, never a cached toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SetupContinuation {
    #[default]
    None,
    Restart,
    Ready,
}

#[derive(Debug, Clone)]
pub struct BackendState {
    pub continuation: SetupContinuation,
    pub backend_dir: PathBuf,
    pub manifest: Option<BackendManifest>,
    pub helper: Option<HelperLocation>,
    pub helper_pack_zip: PathBuf,
    pub helper_pack_zip_cached: bool,
    pub helper_current: bool,
    pub last_result: Option<SetupResult>,
    pub installed: bool,
    pub lhm_installed: bool,
    pub openrgb_installed: bool,
    /// Optional local SDK check, performed only by the background setup worker.
    pub openrgb_service: OpenRgbService,
    pub pawnio_installed: bool,
    pub tasks_installed: bool,
    pub needs_update: bool,
    pub bundled_helper: bool,
}

pub fn install_dir() -> PathBuf {
    default_backend_dir()
}

pub fn log_file() -> PathBuf {
    default_log_file()
}

pub fn result_file() -> PathBuf {
    default_result_file()
}

pub fn current_user() -> String {
    default_user()
}

pub fn helper_pack_zip_file() -> PathBuf {
    helper_pack_zip_path()
}

fn helper_pack_sha256_sidecar(zip_path: &Path) -> PathBuf {
    zip_path.with_extension("zip.sha256")
}

pub fn helper_pack_extract_dir() -> PathBuf {
    helper_pack_dir().join(HELPER_PACK_DIR)
}

pub fn last_result() -> Option<SetupResult> {
    let mut result = SetupResult::load(&result_file())?;
    // Clear stale reboot_required once Windows has actually rebooted after the setup run finished.
    if result.reboot_required && result.finished_at_unix > 0 {
        let boot_unix = sysinfo::System::boot_time();
        if boot_unix > result.finished_at_unix {
            result.reboot_required = false;
        }
    }
    Some(result)
}

fn setup_continuation(
    manifest: &BackendManifest,
    user: &str,
    app_dir: &Path,
    boot: u64,
) -> SetupContinuation {
    // A second account, a portable app in a different folder or a partial
    // command-line installation must not be offered a full-install continuation.
    let same_app = manifest.app_dir.as_deref().is_some_and(|installed| {
        let normalize = |s: &str| {
            s.trim_start_matches(r"\\?\")
                .trim_end_matches(['\\', '/'])
                .to_lowercase()
        };
        !installed.is_empty() && normalize(installed) == normalize(&app_dir.to_string_lossy())
    });
    if !manifest.resume_after_restart
        || manifest.components.lhm.is_none()
        || manifest.components.openrgb.is_none()
        || !same_app
        || user.is_empty()
        || user == "."
        || manifest.user.to_lowercase() != user.to_lowercase()
        || manifest.installed_at_unix == 0
    {
        return SetupContinuation::None;
    }
    if boot > manifest.installed_at_unix {
        SetupContinuation::Ready
    } else {
        SetupContinuation::Restart
    }
}

fn payload_complete(dir: &Path) -> bool {
    [LHM_ASSET, OPENRGB_ASSET, PAWNIO_ASSET, VCREDIST_ASSET]
        .iter()
        .all(|name| {
            std::fs::metadata(dir.join(name))
                .map(|m| m.is_file() && m.len() > 0)
                .unwrap_or(false)
        })
}

fn normalize_product_version_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('\0').trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .trim();
    if without_v.is_empty() {
        return None;
    }
    // Strip optional +build metadata while preserving SemVer pre-release tags like `3.2.0-beta.1`.
    let without_build = without_v.split('+').next().unwrap_or(without_v).trim();
    let (core, pre_opt) = match without_build.split_once('-') {
        Some((c, p)) => (c.trim(), Some(p.trim())),
        None => (without_build, None),
    };
    let nums: Option<Vec<u64>> = core.split('.').map(|seg| seg.trim().parse().ok()).collect();
    let nums = nums?;
    if nums.len() < 2 || nums.len() > 4 {
        return None;
    }
    let major = nums[0];
    let minor = nums[1];
    let patch = nums.get(2).copied().unwrap_or(0);
    if let Some(pre) = pre_opt {
        if pre.is_empty()
            || !pre
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return None;
        }
        Some(format!("{major}.{minor}.{patch}-{pre}"))
    } else {
        Some(format!("{major}.{minor}.{patch}"))
    }
}

#[cfg(windows)]
fn read_pe_product_version(path: &Path) -> Option<String> {
    use core::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "version")]
    unsafe extern "system" {
        fn GetFileVersionInfoSizeW(lptstr_filename: *const u16, lpdw_handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(
            lptstr_filename: *const u16,
            dw_handle: u32,
            dw_len: u32,
            lp_data: *mut c_void,
        ) -> i32;
        fn VerQueryValueW(
            p_block: *const c_void,
            lp_sub_block: *const u16,
            lplp_buffer: *mut *const c_void,
            pu_len: *mut u32,
        ) -> i32;
    }

    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut handle = 0u32;
    let size = unsafe { GetFileVersionInfoSizeW(wide_path.as_ptr(), &mut handle) };
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    let ok = unsafe {
        GetFileVersionInfoW(wide_path.as_ptr(), 0, size, block.as_mut_ptr().cast())
    };
    if ok == 0 {
        return None;
    }

    let mut pairs: Vec<(u16, u16)> = Vec::with_capacity(6);
    let trans_sub: Vec<u16> = "\\VarFileInfo\\Translation\0".encode_utf16().collect();
    let mut trans_ptr: *const c_void = std::ptr::null();
    let mut trans_bytes = 0u32;
    let base_addr = block.as_ptr() as usize;
    let end_addr = base_addr + block.len();
    if unsafe {
        VerQueryValueW(
            block.as_ptr().cast(),
            trans_sub.as_ptr(),
            &mut trans_ptr,
            &mut trans_bytes,
        )
    } != 0
    {
        let p_addr = trans_ptr as usize;
        if p_addr >= base_addr && p_addr <= end_addr {
            let avail = (end_addr - p_addr).min(trans_bytes as usize);
            let count = avail / 4;
            for idx in 0..count.min(16) {
                let pair = unsafe {
                    std::ptr::read_unaligned((trans_ptr as *const [u16; 2]).add(idx))
                };
                if !pairs.contains(&(pair[0], pair[1])) {
                    pairs.push((pair[0], pair[1]));
                }
            }
        }
    }
    for fallback_pair in [
        (0x0409u16, 0x04B0u16),
        (0x0000, 0x04B0),
        (0x0409, 0x04E4),
        (0x0409, 0x0000),
    ] {
        if !pairs.contains(&fallback_pair) {
            pairs.push(fallback_pair);
        }
    }

    for (lang, cp) in pairs {
        let query = format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\ProductVersion\0");
        let query_wide: Vec<u16> = query.encode_utf16().collect();
        let mut val_ptr: *const c_void = std::ptr::null();
        let mut val_chars = 0u32;
        if unsafe {
            VerQueryValueW(
                block.as_ptr().cast(),
                query_wide.as_ptr(),
                &mut val_ptr,
                &mut val_chars,
            )
        } == 0
            || val_chars == 0
        {
            continue;
        }
        let v_addr = val_ptr as usize;
        if v_addr < base_addr || v_addr >= end_addr || (v_addr & 1) != 0 {
            continue;
        }
        let max_u16 = (end_addr - v_addr) / 2;
        let len_u16 = (val_chars as usize).min(max_u16);
        if len_u16 == 0 {
            continue;
        }
        let wide_slice = unsafe { std::slice::from_raw_parts(val_ptr.cast::<u16>(), len_u16) };
        let nul_pos = wide_slice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(wide_slice.len());
        let raw_str = String::from_utf16_lossy(&wide_slice[..nul_pos]);
        if let Some(parsed) = normalize_product_version_str(&raw_str) {
            return Some(parsed);
        }
    }
    None
}

#[cfg(not(windows))]
fn read_pe_product_version(_path: &Path) -> Option<String> {
    None
}

fn helper_exe_version(helper_exe: &Path) -> Option<String> {
    read_pe_product_version(helper_exe).or_else(|| {
        airglow_setup::win::file_version(helper_exe).map(|(a, b, c, _)| format!("{a}.{b}.{c}"))
    })
}

/// SemVer 2.0.0 aware `actual >= required` check (properly ordering pre-releases such as
/// `3.2.0-beta.1 < 3.2.0`), falling back to `airglow_setup::win::version_at_least`.
fn semver_version_at_least(actual: &str, required: &str) -> bool {
    if normalize_product_version_str(actual).is_some()
        && normalize_product_version_str(required).is_some()
    {
        // When both are valid SemVer strings, `actual >= required` iff `required` is NOT strictly newer than `actual`.
        !crate::updates::is_newer_version(actual, required)
    } else {
        version_at_least(actual, required)
    }
}

fn candidate(helper_exe: &Path, payload_dir: &Path, bundled: bool) -> Option<HelperLocation> {
    if helper_exe.is_file() && payload_complete(payload_dir) {
        let version = helper_exe_version(helper_exe);
        Some(HelperLocation {
            helper_exe: helper_exe.to_path_buf(),
            payload_dir: payload_dir.to_path_buf(),
            version,
            bundled,
        })
    } else {
        None
    }
}

fn supports_managed_openrgb(version: Option<&str>) -> bool {
    version
        .and_then(normalize_product_version_str)
        .is_some_and(|version| {
            version == MIN_MANAGED_OPENRGB_HELPER
                || crate::updates::is_newer_version(MIN_MANAGED_OPENRGB_HELPER, &version)
        })
}

fn is_current_helper(helper: &HelperLocation) -> bool {
    helper.version.as_deref().is_some_and(|v| {
        supports_managed_openrgb(Some(v)) && semver_version_at_least(v, env!("CARGO_PKG_VERSION"))
    })
}

fn helper_recovery(message: String) -> String {
    format!(
        "{message} Run the full Windows installer for Airglow {} or newer. It includes a compatible setup helper and the files needed for offline setup.",
        env!("CARGO_PKG_VERSION")
    )
}

fn supports_setup_action(version: Option<&str>, install: bool) -> bool {
    // The beta helpers can remove their own tools, but cannot preserve
    // damaged sensor configurations reliably during an install or repair.
    supports_managed_openrgb(version)
        && (!install || version.is_some_and(|v| semver_version_at_least(v, "3.4.0")))
}

fn verify_launch_helper(helper: &HelperLocation, install: bool) -> Result<(), String> {
    // The extracted cache may have changed since the UI last checked it.
    let version = helper_exe_version(&helper.helper_exe);
    if !supports_setup_action(version.as_deref(), install) {
        return Err(helper_recovery(
            "This setup helper is too old to manage the hardware tools safely.".into(),
        ));
    }
    Ok(())
}

/// Locates an already-present helper executable and payload folder. Checked in order:
/// bundled with the app (installer), an explicit `AIRGLOW_HELPER_DIR`, then the
/// downloaded helper-pack cache.
pub fn helper_location() -> Option<HelperLocation> {
    let all = helper_locations();
    all.iter()
        .find(|helper| is_current_helper(helper))
        .cloned()
        .or_else(|| all.into_iter().next())
}

/// All available helper/payload locations, in preference order.
pub fn helper_locations() -> Vec<HelperLocation> {
    let mut out = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for (helper, payload) in [
            (
                dir.join(SETUP_EXE_NAME),
                dir.join("backend").join("payload"),
            ),
            (dir.join(SETUP_EXE_NAME), dir.join("payload")),
            (
                dir.join("backend").join(SETUP_EXE_NAME),
                dir.join("backend").join("payload"),
            ),
        ] {
            if let Some(found) = candidate(&helper, &payload, true) {
                out.push(found);
            }
        }
    }
    if let Some(dir) = std::env::var_os("AIRGLOW_HELPER_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        for (helper, payload) in [
            (dir.join(SETUP_EXE_NAME), dir.join("payload")),
            (
                dir.join(SETUP_EXE_NAME),
                dir.join("backend").join("payload"),
            ),
        ] {
            if let Some(found) = candidate(&helper, &payload, false) {
                out.push(found);
            }
        }
    }
    let extracted = helper_pack_extract_dir();
    if let Some(found) = candidate(
        &extracted.join(SETUP_EXE_NAME),
        &extracted.join("payload"),
        false,
    ) {
        out.push(found);
    }
    out
}

/// A newer app/helper does not imply newer hardware software. The helper is
/// bundled with the app, while these pinned components are installed separately.
/// Missing components are reported as partial setup by the connection checks.
fn backend_needs_update(manifest: &BackendManifest) -> bool {
    let pins = airglow_setup::payload::payload_lock();
    let installed = &manifest.components;
    for (component, pin) in [
        (installed.lhm.as_ref(), &pins.lhm),
        (installed.openrgb.as_ref(), &pins.openrgb),
    ] {
        let Some(component) = component else { continue };
        if !semver_version_at_least(&component.version, &pin.version)
            || (component.version == pin.version
                && !component.sha256.is_empty()
                && !component.sha256.eq_ignore_ascii_case(&pin.sha256))
        {
            return true;
        }
    }
    installed
        .pawnio
        .as_ref()
        .is_some_and(|driver| !semver_version_at_least(&driver.version, &pins.pawnio.version))
}

/// Reads the current backend state without touching the network or spawning subprocesses.
/// Component presence is derived from live disk/driver checks rather than trusting a
/// stale manifest alone, and `tasks_installed` requires both sign-in tasks.
pub fn backend_state() -> BackendState {
    let backend_dir = install_dir();
    let mut manifest = BackendManifest::load(&backend_manifest_path(&backend_dir))
        .ok()
        .flatten();
    let mut continuation = SetupContinuation::None;
    if let Some(record) = manifest.as_mut() {
        let boot = sysinfo::System::boot_time();
        if record.installed_at_unix > 0
            && boot > record.installed_at_unix
            && let Some(driver) = record.components.pawnio.as_mut()
        {
            driver.reboot_required = false;
        }
        if record.resume_after_restart
            && let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            continuation = setup_continuation(record, &current_user(), dir, boot);
        }
    }
    let lhm_exe = backend_dir.join(LHM_DIR_NAME).join(LHM_EXE);
    let openrgb_exe = backend_dir.join(OPENRGB_DIR_NAME).join(OPENRGB_EXE);
    let lhm_installed = lhm_exe.is_file();
    let openrgb_installed = openrgb_exe.is_file();
    let pawnio_installed = airglow_setup::pawnio::detect().is_some_and(|p| p.service_present);
    let tasks_installed = manifest
        .as_ref()
        .is_some_and(|m| m.tasks.sensors.is_some() && m.tasks.openrgb.is_some());
    let helper = helper_location();
    let helper_current = helper.as_ref().is_some_and(is_current_helper);
    let bundled_helper = helper.as_ref().is_some_and(|h| h.bundled);
    let helper_pack_zip = helper_pack_zip_file();
    let helper_pack_zip_cached = helper_pack_zip.is_file();
    let needs_update = manifest.as_ref().is_some_and(backend_needs_update);
    BackendState {
        continuation,
        installed: manifest.is_some() || lhm_installed || openrgb_installed,
        lhm_installed,
        openrgb_installed,
        openrgb_service: OpenRgbService::default(),
        pawnio_installed,
        tasks_installed,
        needs_update,
        bundled_helper,
        helper,
        helper_pack_zip,
        helper_pack_zip_cached,
        helper_current,
        last_result: last_result().filter(|result| {
            !result.resume_after_restart || continuation == SetupContinuation::Restart
        }),
        manifest,
        backend_dir,
    }
}

/// Background-only variant for a normal Windows session using the local SDK.
/// The synchronous startup and headless paths keep their disk-only behavior.
pub fn backend_state_with_openrgb() -> BackendState {
    let mut state = backend_state();
    if cfg!(all(windows, not(test))) && !crate::engine::hardware_output_disabled() {
        state.openrgb_service = airglow_setup::install::openrgb_service(&state.backend_dir);
    }
    state
}

/// Verifies a cached helper-pack zip against its persisted `.sha256` sidecar.
fn verify_cached_helper_pack(zip_path: &Path) -> bool {
    let sidecar = helper_pack_sha256_sidecar(zip_path);
    let Ok(expected) = std::fs::read_to_string(&sidecar) else {
        return false;
    };
    let expected = expected.trim();
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    sha256_file(zip_path)
        .map(|actual| actual.eq_ignore_ascii_case(expected))
        .unwrap_or(false)
}

/// Extracts a helper pack into the local cache and validates its layout (and payload
/// hashes when the extracted helper matches this release's version).
pub fn extract_helper_pack(zip_path: &Path) -> Result<HelperLocation, String> {
    extract_helper_pack_with_min_version(zip_path, None)
}

fn extract_helper_pack_with_min_version(
    zip_path: &Path,
    min_version: Option<&str>,
) -> Result<HelperLocation, String> {
    if !zip_path.is_file() {
        return Err(format!(
            "Helper pack not found at {}. Download it from GitHub Releases or use the installer.",
            zip_path.display()
        ));
    }
    let base = helper_pack_dir();
    std::fs::create_dir_all(&base)
        .map_err(|e| format!("Could not create {}: {e}", base.display()))?;
    let tag = format!("{}-{}", std::process::id(), random_hex(8));
    let staging = base.join(format!("extracted.new-{tag}"));
    let backup = base.join(format!("extracted.old-{tag}"));
    let _guard = StagingGuard(staging.clone());
    let _ = remove_dir_all_retry(&staging, 2);
    extract_zip(zip_path, &staging)
        .map_err(|e| format!("Could not unpack {}: {e}", zip_path.display()))?;
    let helper_in_staging = find_file(&staging, SETUP_EXE_NAME)
        .ok_or_else(|| format!("{} did not contain {SETUP_EXE_NAME}.", zip_path.display()))?;
    let payload_in_staging = helper_in_staging
        .parent()
        .map(|p| p.join("payload"))
        .unwrap_or_else(|| staging.join("payload"));
    if !payload_complete(&payload_in_staging) {
        return Err(format!(
            "{} is missing the bundled backend payloads. Download it again from GitHub Releases.",
            zip_path.display()
        ));
    }
    let staged_version = helper_exe_version(&helper_in_staging);
    if let Some(req_ver) = min_version
        && !staged_version.as_deref().is_some_and(|v| {
            supports_managed_openrgb(Some(v)) && semver_version_at_least(v, req_ver)
        })
    {
        return Err(format!(
            "The published helper pack ({}) is older than Airglow {req_ver}. Try again once the v{req_ver} release finishes publishing.",
            staged_version.as_deref().unwrap_or("unknown version")
        ));
    }
    // When the helper pack matches this Airglow release, validate its bundled payloads
    // against our compiled payload lock right away.
    if staged_version.as_deref() == Some(env!("CARGO_PKG_VERSION")) {
        for kind in [
            PayloadKind::Lhm,
            PayloadKind::OpenRgb,
            PayloadKind::PawnIo,
            PayloadKind::VcRedist,
        ] {
            verify_payload(&payload_in_staging, kind)
                .map_err(|e| format!("Helper pack payload check failed: {e}"))?;
        }
    }

    let extracted = helper_pack_extract_dir();
    let mut moved_to_backup = false;
    if extracted.exists() {
        let _ = remove_dir_all_retry(&backup, 2);
        if rename_retry(&extracted, &backup, 6).is_ok() {
            moved_to_backup = true;
        } else {
            remove_dir_all_retry(&extracted, 8)
                .map_err(|e| format!("Could not replace {}: {e}", extracted.display()))?;
        }
    }
    if let Err(e) = rename_retry(&staging, &extracted, 8) {
        if moved_to_backup {
            let _ = rename_retry(&backup, &extracted, 4);
        }
        return Err(format!("Could not move the helper pack into place: {e}"));
    }
    if moved_to_backup {
        let _ = remove_dir_all_retry(&backup, 4);
    }

    let helper_exe = find_file(&extracted, SETUP_EXE_NAME)
        .ok_or_else(|| "Helper executable missing after extraction.".to_string())?;
    let payload_dir = helper_exe
        .parent()
        .map(|p| p.join("payload"))
        .unwrap_or_else(|| extracted.join("payload"));
    if !payload_complete(&payload_dir) {
        return Err("Helper payloads are incomplete after extraction.".to_string());
    }
    Ok(HelperLocation {
        version: helper_exe_version(&helper_exe),
        helper_exe,
        payload_dir,
        bundled: false,
    })
}

/// Candidate (zip, sums) URLs. The helper pack for the app's own release is preferred
/// so a self-updated app does not fetch an older backend; the latest release is a
/// fallback for builds whose tag does not exist yet.
pub fn helper_pack_url_candidates() -> Vec<(String, String)> {
    let tag = format!("v{}", env!("CARGO_PKG_VERSION"));
    let mut out = Vec::new();
    out.push((
        format!(
            "https://github.com/Heavenlystorm/airglow/releases/download/{tag}/{HELPER_PACK_ASSET}"
        ),
        format!("https://github.com/Heavenlystorm/airglow/releases/download/{tag}/SHA256SUMS.txt"),
    ));
    out.push((
        HELPER_PACK_URL.to_string(),
        HELPER_PACK_SUMS_URL.to_string(),
    ));
    out
}

/// Downloads the latest helper pack, verifies its SHA-256 and caches the zip.
pub async fn download_helper_pack_async<F>(mut on_progress: F) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    use crate::updates::{
        StreamingSha256, encode_sha256_hex_lower, parse_sha256_sums, shared_http_client,
    };
    use std::io::Write;

    let client = shared_http_client().map_err(|e| format!("Update client error: {e}"))?;

    let mut chosen = None;
    let mut last_error = String::new();
    for (zip_url, sums_url) in helper_pack_url_candidates() {
        let sums = match client
            .get(&sums_url)
            .timeout(Duration::from_secs(20))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => resp,
            Ok(resp) => {
                last_error = format!(
                    "SHA256SUMS.txt returned HTTP {} at {}",
                    resp.status().as_u16(),
                    sums_url
                );
                continue;
            }
            Err(e) => {
                last_error = format!("Could not fetch SHA256SUMS.txt: {e}");
                continue;
            }
        };
        let sums_text = match sums.text().await {
            Ok(text) => text,
            Err(e) => {
                last_error = format!("Could not read SHA256SUMS.txt: {e}");
                continue;
            }
        };
        let Some(expected) = parse_sha256_sums(&sums_text, HELPER_PACK_ASSET) else {
            last_error =
                "SHA256SUMS.txt did not contain a hash for the Airglow helper pack.".to_string();
            continue;
        };
        let resp = match client
            .get(&zip_url)
            .timeout(Duration::from_secs(300))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => resp,
            Ok(resp) => {
                last_error = format!(
                    "Setup helper download returned HTTP {} at {}",
                    resp.status().as_u16(),
                    zip_url
                );
                continue;
            }
            Err(e) => {
                last_error = format!("Could not download the setup helper: {e}");
                continue;
            }
        };
        chosen = Some((resp, expected));
        break;
    }
    let Some((mut resp, expected)) = chosen else {
        return Err(if last_error.is_empty() {
            "Could not download the setup helper from GitHub Releases.".to_string()
        } else {
            last_error
        });
    };

    const MAX_HELPER_PACK_BYTES: u64 = 256 * 1024 * 1024;
    on_progress(0);
    let total = resp.content_length();
    if total.is_some_and(|n| n > MAX_HELPER_PACK_BYTES) {
        return Err("Setup helper pack exceeded the 256 MB safety limit.".to_string());
    }
    let dest = helper_pack_zip_file();
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not prepare {}: {e}", parent.display()))?;
    }
    let part = unique_temp_path(&dest, "part");
    let mut part_guard = TempFileGuard::new(part.clone());
    let mut file = std::fs::File::create(&part)
        .map_err(|e| format!("Could not create {}: {e}", part.display()))?;
    let mut hasher = StreamingSha256::new().map_err(|e| format!("SHA-256 init failed: {e}"))?;
    let mut downloaded: u64 = 0;
    let mut last_pct = 0u8;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                downloaded = downloaded.saturating_add(chunk.len() as u64);
                if downloaded > MAX_HELPER_PACK_BYTES {
                    drop(file);
                    return Err("Setup helper pack exceeded the 256 MB safety limit.".to_string());
                }
                hasher
                    .update(&chunk)
                    .map_err(|e| format!("SHA-256 failed: {e}"))?;
                file.write_all(&chunk)
                    .map_err(|e| format!("Could not write helper pack: {e}"))?;
                if let Some(total) = total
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
                drop(file);
                return Err(format!("Setup helper download interrupted: {e}"));
            }
        }
    }
    file.flush()
        .map_err(|e| format!("Could not flush helper pack: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("Could not sync helper pack: {e}"))?;
    drop(file);
    if downloaded < 1024 {
        return Err("Downloaded helper pack was unexpectedly small.".to_string());
    }
    let digest = hasher
        .finish()
        .map_err(|e| format!("SHA-256 verification failed: {e}"))?;
    let actual = encode_sha256_hex_lower(&digest);
    if actual != expected {
        return Err(format!(
            "Helper pack SHA-256 mismatch (expected {expected}, got {actual})."
        ));
    }
    commit_helper_pack(&part, &dest, &actual, &mut part_guard)?;
    on_progress(100);
    Ok(dest)
}

fn resolve_downloaded_helper_outcome(
    extracted: Result<HelperLocation, String>,
    fallback: Option<HelperLocation>,
    require_current: bool,
    min_version: &str,
) -> Result<(HelperLocation, bool), String> {
    let fallback = fallback.filter(|helper| supports_managed_openrgb(helper.version.as_deref()));
    match extracted {
        Ok(location) => {
            let current_enough = location.version.as_deref().is_some_and(|v| {
                supports_managed_openrgb(Some(v)) && semver_version_at_least(v, min_version)
            });
            if current_enough {
                Ok((location, false))
            } else if !require_current && let Some(old) = fallback {
                Ok((old, true))
            } else {
                Err(format!(
                    "The published helper pack ({}) is older than Airglow {min_version}. Try again once the v{min_version} release finishes publishing.",
                    location.version.as_deref().unwrap_or("unknown version")
                ))
            }
        }
        Err(e) => {
            // Offline/fallback: an already-present local/bundled helper can still repair an
            // existing install when `require_current` is false, whereas a fresh online download
            // with no local helper NEVER silently downgrades below `min_version`.
            if !require_current && let Some(old) = fallback {
                Ok((old, true))
            } else {
                Err(e)
            }
        }
    }
}

/// Continuations use the original installed payloads, even if a separate
/// development override or a newer download exists. Recheck the files on click.
pub fn bundled_resume_helper() -> Result<HelperLocation, String> {
    helper_locations()
        .into_iter()
        .find(|helper| helper.bundled && is_current_helper(helper))
        .ok_or_else(|| {
            "The bundled setup files are missing or out of date. Open the full Airglow installer again to restore them.".to_string()
        })
}

/// Finds or obtains a usable helper and payload folder.
///
/// When `require_current` is `true` (e.g. "Update backend" after a self-update), this
/// NEVER silently falls back to an older helper on download/extract failure or if the
/// downloaded pack is still older than the running Airglow build.
pub async fn ensure_helper_available_for_mode<F>(
    require_current: bool,
    mut progress: F,
) -> Result<HelperLocation, String>
where
    F: FnMut(&str, Option<u8>),
{
    if let Some(zip) = std::env::var_os("AIRGLOW_HELPER_PACK")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        if let Some(expected_sha) = std::env::var_os("AIRGLOW_HELPER_PACK_SHA256")
            .and_then(|v| v.into_string().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let actual = sha256_file(&zip)
                .map_err(|e| format!("Could not hash {}: {e}", zip.display()))?;
            if !actual.eq_ignore_ascii_case(&expected_sha) {
                return Err(format!(
                    "Local helper pack SHA-256 mismatch (expected {expected_sha}, got {actual})."
                ));
            }
        }
        progress("Unpacking the setup helper…", Some(80));
        let minimum = if require_current {
            env!("CARGO_PKG_VERSION")
        } else {
            MIN_MANAGED_OPENRGB_HELPER
        };
        return extract_helper_pack_with_min_version(&zip, Some(minimum)).map_err(helper_recovery);
    }

    let existing = helper_locations();
    if let Some(location) = existing.iter().find(|h| is_current_helper(h)) {
        progress("Setup helper is ready.", Some(100));
        return Ok(location.clone());
    }

    let mut fallback = existing
        .into_iter()
        .find(|helper| supports_managed_openrgb(helper.version.as_deref()));
    let cached = helper_pack_zip_file();
    if cached.is_file() {
        if verify_cached_helper_pack(&cached) {
            progress("Unpacking the cached setup helper…", Some(50));
            match extract_helper_pack_with_min_version(&cached, Some(MIN_MANAGED_OPENRGB_HELPER)) {
                Ok(location) if is_current_helper(&location) => {
                    progress("Setup helper is ready.", Some(100));
                    return Ok(location);
                }
                Ok(location) => {
                    // Keep the valid cached pack as fallback without deleting it in a loop
                    // if the latest published release is still older than this build.
                    if fallback.is_none() {
                        fallback = Some(location);
                    }
                }
                Err(_) => {
                    let _ = std::fs::remove_file(&cached);
                    let _ = std::fs::remove_file(helper_pack_sha256_sidecar(&cached));
                }
            }
        } else {
            let _ = std::fs::remove_file(&cached);
            let _ = std::fs::remove_file(helper_pack_sha256_sidecar(&cached));
        }
    }

    progress("Downloading the full-install helper pack…", Some(0));
    let downloaded = download_helper_pack_async(|pct| {
        progress(
            "Downloading the full-install helper pack…",
            Some(pct.min(90)),
        );
    })
    .await;
    let extracted = downloaded.and_then(|zip| {
        progress("Verifying and unpacking the setup helper…", Some(92));
        let result = extract_helper_pack_with_min_version(&zip, Some(env!("CARGO_PKG_VERSION")));
        if result.is_err() {
            let _ = std::fs::remove_file(&zip);
            let _ = std::fs::remove_file(helper_pack_sha256_sidecar(&zip));
        }
        result
    });
    let (location, used_fallback) = resolve_downloaded_helper_outcome(
        extracted,
        fallback,
        require_current,
        env!("CARGO_PKG_VERSION"),
    )
    .map_err(helper_recovery)?;
    if used_fallback {
        progress("Using the existing setup helper…", Some(100));
    } else {
        progress("Setup helper is ready.", Some(100));
    }
    Ok(location)
}

/// Finds or obtains a usable helper and payload folder. Installed copies return
/// immediately; portable copies use the cached pack, then download and verify it.
pub async fn ensure_helper_available<F>(progress: F) -> Result<HelperLocation, String>
where
    F: FnMut(&str, Option<u8>),
{
    ensure_helper_available_for_mode(false, progress).await
}

/// Runs the helper's elevated install and returns its structured result. Call from a
/// blocking worker thread: this waits for the UAC prompt and the backend setup.
pub fn run_helper_install(
    helper: &HelperLocation,
    backend_dir: &Path,
    user: &str,
    app_dir: Option<&Path>,
    lhm_url: &str,
) -> Result<SetupResult, String> {
    verify_launch_helper(helper, true)?;
    let result_path = result_file();
    if let Some(parent) = result_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not prepare {}: {e}", parent.display()))?;
    }
    remove_stale_result_file(&result_path)?;
    let log_path = log_file();
    let mut args: Vec<String> = vec![
        "--install".to_string(),
        "--backend-dir".to_string(),
        backend_dir.display().to_string(),
        "--payload-dir".to_string(),
        helper.payload_dir.display().to_string(),
        "--user".to_string(),
        user.to_string(),
        "--log-file".to_string(),
        log_path.display().to_string(),
        "--result-file".to_string(),
        result_path.display().to_string(),
    ];
    protect_external_sensors(&mut args, lhm_url);
    if let Some(sid) = airglow_setup::win::current_user_sid() {
        args.push("--user-sid".to_string());
        args.push(sid);
    }
    if let Some(dir) = app_dir {
        args.push("--app-dir".to_string());
        args.push(dir.display().to_string());
    }
    let mut cmd = Command::new(&helper.helper_exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(airglow_setup::win::CREATE_NO_WINDOW);
    }
    let launched_at = std::time::SystemTime::now();
    let status = cmd
        .status()
        .map_err(|e| format!("Could not start {}: {e}", helper.helper_exe.display()))?;
    let code = status.code().unwrap_or(-1);
    if let Some(result) = load_fresh_setup_result(&result_path, code, status.success(), launched_at)
    {
        return Ok(result);
    }
    if status.success() {
        Ok(SetupResult::ok("Airglow setup finished.", 0))
    } else if code == 5 {
        Err("Administrator permission was declined. Airglow's full install needs it once to install the driver and managed backend.".to_string())
    } else {
        Err(format!(
            "Airglow setup exited with code {code}. See {} for details.",
            log_path.display()
        ))
    }
}

fn protect_external_sensors(args: &mut Vec<String>, url: &str) {
    if !url.trim().is_empty()
        && crate::sensors::fan_server_key(url)
            != crate::sensors::fan_server_key("http://127.0.0.1:8085")
    {
        args.push("--no-stop-existing".into());
    }
}

fn build_helper_uninstall_args(
    backend_dir: &Path,
    user: &str,
    user_sid: Option<&str>,
    log_path: &Path,
    result_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "--uninstall".to_string(),
        "--backend-dir".to_string(),
        backend_dir.display().to_string(),
        "--user".to_string(),
        user.to_string(),
        "--log-file".to_string(),
        log_path.display().to_string(),
        "--result-file".to_string(),
        result_path.display().to_string(),
    ];
    if let Some(sid) = user_sid.filter(|s| !s.trim().is_empty()) {
        args.push("--user-sid".to_string());
        args.push(sid.to_string());
    }
    args
}

/// Runs the helper's elevated uninstall to remove the Airglow-managed backend
/// (scheduled tasks and LibreHardwareMonitor/OpenRGB files; PawnIO is left installed by default).
/// Call from a blocking worker thread.
pub fn run_helper_uninstall(
    helper: &HelperLocation,
    backend_dir: &Path,
) -> Result<SetupResult, String> {
    verify_launch_helper(helper, false)?;
    let result_path = result_file();
    if let Some(parent) = result_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not prepare {}: {e}", parent.display()))?;
    }
    remove_stale_result_file(&result_path)?;
    let log_path = log_file();
    let user = default_user();
    let sid = airglow_setup::win::current_user_sid();
    let args = build_helper_uninstall_args(
        backend_dir,
        &user,
        sid.as_deref(),
        &log_path,
        &result_path,
    );
    let mut cmd = Command::new(&helper.helper_exe);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(airglow_setup::win::CREATE_NO_WINDOW);
    }
    let launched_at = std::time::SystemTime::now();
    let status = cmd
        .status()
        .map_err(|e| format!("Could not start {}: {e}", helper.helper_exe.display()))?;
    let code = status.code().unwrap_or(-1);
    if let Some(result) = load_fresh_setup_result(&result_path, code, status.success(), launched_at)
    {
        return Ok(result);
    }
    if status.success() {
        Ok(SetupResult::ok("Airglow backend removed.", 0))
    } else if code == 5 {
        Err("Administrator permission was declined. Removing the managed backend needs it once.".to_string())
    } else {
        Err(format!(
            "Airglow backend removal exited with code {code}. See {} for details.",
            log_path.display()
        ))
    }
}

/// Human-readable status rows for diagnostics and the setup card.
pub fn helper_pack_zip_exists() -> bool {
    helper_pack_zip_file().is_file()
}

/// Returns whether a backend manifest is present in the default backend folder.
pub fn manifest_exists() -> bool {
    backend_manifest_path(&install_dir()).is_file()
}

/// Exposes the manifest filename for diagnostics and support docs.
pub fn manifest_name() -> &'static str {
    BACKEND_MANIFEST_NAME
}

/// Exposes the payload-file names for checks elsewhere in the UI.
pub fn payload_file_names() -> [&'static str; 4] {
    [LHM_ASSET, OPENRGB_ASSET, PAWNIO_ASSET, VCREDIST_ASSET]
}

/// For tests/diagnostics: resolves a payload path from a helper location.
pub fn payload_file(helper: &HelperLocation, kind: PayloadKind) -> PathBuf {
    payload_path(&helper.payload_dir, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn driver_continuation_is_scoped_to_the_installation_and_an_actual_restart() {
        let mut record = BackendManifest {
            resume_after_restart: true,
            installed_at_unix: 700,
            user: r"PC\Owner".into(),
            app_dir: Some(r"C:\Apps\Airglow".into()),
            ..BackendManifest::default()
        };
        record.components.lhm = Some(Default::default());
        record.components.openrgb = Some(Default::default());
        let here = Path::new(r"\\?\c:\apps\airglow\");
        let owner = r"pc\owner";
        let check = |record: &BackendManifest, boot| setup_continuation(record, owner, here, boot);
        for boot in [0, 699, 700] {
            assert_eq!(check(&record, boot), SetupContinuation::Restart);
        }
        assert_eq!(check(&record, 701), SetupContinuation::Ready);
        assert_eq!(
            setup_continuation(&record, r"PC\Other", here, 701),
            SetupContinuation::None
        );
        assert_eq!(
            setup_continuation(&record, owner, Path::new(r"C:\Portable"), 701),
            SetupContinuation::None
        );
        record.resume_after_restart = false;
        assert_eq!(check(&record, 701), SetupContinuation::None);
        record.resume_after_restart = true;
        record.components.openrgb = None;
        assert_eq!(check(&record, 701), SetupContinuation::None);
    }

    #[test]
    fn app_only_upgrade_offers_updates_only_for_outdated_payloads() {
        use airglow_setup::manifest::{InstalledComponent, InstalledPawnio};
        let pins = airglow_setup::payload::payload_lock();
        let mut state = BackendManifest {
            helper_version: "3.0.1".into(),
            ..BackendManifest::default()
        };
        assert!(!backend_needs_update(&state));
        state.components.lhm = Some(InstalledComponent {
            version: pins.lhm.version.clone(),
            sha256: pins.lhm.sha256.to_ascii_uppercase(),
            ..InstalledComponent::default()
        });
        state.components.openrgb = Some(InstalledComponent {
            version: pins.openrgb.version.clone(),
            sha256: pins.openrgb.sha256.clone(),
            ..InstalledComponent::default()
        });
        state.components.pawnio = Some(InstalledPawnio {
            version: pins.pawnio.version.clone(),
            ..InstalledPawnio::default()
        });
        assert!(!backend_needs_update(&state));
        state.components.openrgb.as_mut().unwrap().sha256 = "stale".into();
        assert!(backend_needs_update(&state));
        state.components.openrgb.as_mut().unwrap().version = "99.0.0".into();
        assert!(!backend_needs_update(&state));
        state.helper_version = env!("CARGO_PKG_VERSION").into();
        state.components.lhm.as_mut().unwrap().version = "0.1.0".into();
        assert!(backend_needs_update(&state));
        state.components.lhm = None;
        state.components.pawnio.as_mut().unwrap().version = "1.0.0".into();
        assert!(backend_needs_update(&state));
    }

    #[test]
    fn helper_pack_urls_are_https_and_fixed_name() {
        assert!(HELPER_PACK_URL.starts_with("https://"));
        assert!(HELPER_PACK_URL.ends_with(HELPER_PACK_ASSET));
        assert!(HELPER_PACK_SUMS_URL.ends_with("SHA256SUMS.txt"));
    }

    #[test]
    fn helper_pack_prefers_the_current_release_and_falls_back_to_latest() {
        let candidates = helper_pack_url_candidates();
        assert_eq!(candidates.len(), 2);
        let version = env!("CARGO_PKG_VERSION");
        assert!(
            candidates[0]
                .0
                .contains(&format!("/releases/download/v{version}/"))
        );
        assert!(candidates[0].1.ends_with("SHA256SUMS.txt"));
        assert_eq!(candidates[1].0, HELPER_PACK_URL);
        assert_eq!(candidates[1].1, HELPER_PACK_SUMS_URL);
    }

    #[test]
    fn payload_complete_requires_all_non_empty_files() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_setup_payload_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!payload_complete(&dir));
        for name in [LHM_ASSET, OPENRGB_ASSET, PAWNIO_ASSET, VCREDIST_ASSET] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        // Empty placeholder files must not count as complete.
        assert!(!payload_complete(&dir));
        for name in [LHM_ASSET, OPENRGB_ASSET, PAWNIO_ASSET] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        // Missing or empty Visual C++ redistributable still fails completeness.
        assert!(!payload_complete(&dir));
        std::fs::write(dir.join(VCREDIST_ASSET), b"x").unwrap();
        assert!(payload_complete(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_cached_helper_pack_requires_matching_sidecar_hash() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_cached_pack_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join(HELPER_PACK_ASSET);
        std::fs::write(&zip, b"abc").unwrap();

        // Missing sidecar fails verification.
        assert!(!verify_cached_helper_pack(&zip));

        // Wrong sidecar fails verification.
        std::fs::write(helper_pack_sha256_sidecar(&zip), format!("{}\n", "0".repeat(64))).unwrap();
        assert!(!verify_cached_helper_pack(&zip));

        // Exact SHA-256 of "abc" passes verification.
        std::fs::write(
            helper_pack_sha256_sidecar(&zip),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n",
        )
        .unwrap();
        assert!(verify_cached_helper_pack(&zip));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commit_helper_pack_replaces_existing_and_cleans_temp_on_failure() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_commit_pack_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join(HELPER_PACK_ASSET);
        std::fs::write(&dest, b"old-zip").unwrap();
        let sidecar = helper_pack_sha256_sidecar(&dest);
        std::fs::write(&sidecar, format!("{}\n", "0".repeat(64))).unwrap();

        let part = unique_temp_path(&dest, "part");
        assert_ne!(part, dest.with_extension("zip.part"));
        std::fs::write(&part, b"abc").unwrap();
        let mut guard = TempFileGuard::new(part.clone());
        commit_helper_pack(
            &part,
            &dest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            &mut guard,
        )
        .expect("commit replaces dest and sidecar");
        assert!(!part.exists());
        assert_eq!(std::fs::read(&dest).unwrap(), b"abc");
        assert!(verify_cached_helper_pack(&dest));

        // Failure case: sidecar path is a directory -> error propagates (not ignored).
        let bad_dir = dir.join("bad");
        std::fs::create_dir_all(&bad_dir).unwrap();
        let bad_dest = bad_dir.join(HELPER_PACK_ASSET);
        let bad_sidecar = helper_pack_sha256_sidecar(&bad_dest);
        std::fs::create_dir_all(&bad_sidecar).unwrap();
        let bad_part = unique_temp_path(&bad_dest, "part");
        std::fs::write(&bad_part, b"abc").unwrap();
        let mut bad_guard = TempFileGuard::new(bad_part.clone());
        assert!(
            commit_helper_pack(
                &bad_part,
                &bad_dest,
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                &mut bad_guard,
            )
            .is_err()
        );
        drop(bad_guard);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_and_freshness_checks_reject_stale_setup_results() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_stale_result_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Missing file is ok.
        let missing = dir.join("missing.json");
        assert!(remove_stale_result_file(&missing).is_ok());

        // Non-removable path (directory) must error instead of being swallowed.
        let locked_dir = dir.join("locked.json");
        std::fs::create_dir_all(&locked_dir).unwrap();
        assert!(remove_stale_result_file(&locked_dir).is_err());

        // Fresh ok:true result must not mask a non-zero exit code (e.g. UAC decline = 5).
        let res_path = dir.join("result.json");
        SetupResult::ok("old ok", 0).save(&res_path).unwrap();
        let now = std::time::SystemTime::now();
        assert!(load_fresh_setup_result(&res_path, 5, false, now).is_none());
        assert!(load_fresh_setup_result(&res_path, 0, true, now).is_some());

        // Result older than launch window is rejected even if exit code is 0.
        let future_launch = now + Duration::from_secs(30);
        assert!(load_fresh_setup_result(&res_path, 0, true, future_launch).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_fresh_setup_result_accepts_3010_only_when_reboot_required() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_reboot_result_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let res_path = dir.join("result.json");
        let now = std::time::SystemTime::now();

        let mut reboot_ok = SetupResult::ok("reboot needed", 3010);
        reboot_ok.reboot_required = true;
        reboot_ok.save(&res_path).unwrap();
        assert!(load_fresh_setup_result(&res_path, 3010, false, now).is_some());
        // Mismatched process exit code must still be rejected even with reboot_required.
        assert!(load_fresh_setup_result(&res_path, 5, false, now).is_none());

        // Exit code 3010 without reboot_required must be rejected.
        SetupResult::ok("unexpected 3010", 3010).save(&res_path).unwrap();
        assert!(load_fresh_setup_result(&res_path, 3010, false, now).is_none());

        // Non-3010 non-zero exit code must be rejected even if reboot_required is set.
        let mut reboot_bad_code = SetupResult::ok("bad exit", 5);
        reboot_bad_code.reboot_required = true;
        reboot_bad_code.save(&res_path).unwrap();
        assert!(load_fresh_setup_result(&res_path, 5, false, now).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn product_version_parser_preserves_prereleases_and_uninstall_forwards_user_and_sid() {
        assert_eq!(
            normalize_product_version_str("3.2.0-beta.1").as_deref(),
            Some("3.2.0-beta.1")
        );
        assert_eq!(
            normalize_product_version_str("v3.2.0-rc.2+git.abc").as_deref(),
            Some("3.2.0-rc.2")
        );
        assert_eq!(
            normalize_product_version_str("3.2.0.0").as_deref(),
            Some("3.2.0")
        );
        assert!(semver_version_at_least("3.2.0-beta.1", "3.2.0-beta.1"));
        assert!(semver_version_at_least("3.2.0-beta.2", "3.2.0-beta.1"));
        assert!(semver_version_at_least("3.2.0", "3.2.0-beta.1"));
        assert!(!semver_version_at_least("3.2.0-beta.1", "3.2.0"));
        assert!(!semver_version_at_least("3.1.9", "3.2.0-beta.1"));

        #[cfg(windows)]
        {
            let cmd_exe = airglow_setup::win::system_directory().join("cmd.exe");
            if cmd_exe.is_file() {
                let ver = helper_exe_version(&cmd_exe);
                assert!(ver.is_some(), "expected version from cmd.exe");
            }
        }

        let args = build_helper_uninstall_args(
            Path::new(r"C:\ProgramData\Airglow\backend"),
            "Alice",
            Some("S-1-5-21-1000-2000-3000-1001"),
            Path::new(r"C:\Temp\setup.log"),
            Path::new(r"C:\Temp\result.json"),
        );
        assert!(args.windows(2).any(|w| w == ["--user", "Alice"]));
        assert!(
            args.windows(2)
                .any(|w| w == ["--user-sid", "S-1-5-21-1000-2000-3000-1001"])
        );
    }

    #[test]
    fn setup_with_custom_sensor_endpoint_preserves_external_services() {
        for (url, protect) in [
            ("", false),
            ("http://LOCALHOST/data.json", false),
            ("http://127.0.0.1:8085/", false),
            ("http://localhost:9000", true),
            ("http://127.0.0.1:8085/lab", true),
            ("http://other-pc.local:8085", true),
        ] {
            let mut args = vec!["--install".into()];
            protect_external_sensors(&mut args, url);
            assert_eq!(args.iter().any(|arg| arg == "--no-stop-existing"), protect);
            assert!(!args.iter().any(|arg| arg == url));
        }
    }

    #[test]
    fn repair_requires_a_helper_that_preserves_existing_sensor_settings() {
        for beta in ["3.4.0-beta.1", "3.4.0-beta.2"] {
            assert!(!supports_setup_action(Some(beta), true));
            assert!(supports_setup_action(Some(beta), false));
        }
        assert!(supports_setup_action(Some("3.4.0"), true));
        assert!(!supports_setup_action(None, true));
    }

    #[test]
    fn app_only_upgrades_never_run_a_legacy_or_unidentified_setup_helper() {
        let current = HelperLocation {
            helper_exe: PathBuf::from(r"C:\App\AirglowSetup.exe"),
            payload_dir: PathBuf::from(r"C:\App\backend\payload"),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            bundled: true,
        };
        assert!(is_current_helper(&current));
        assert!(supports_managed_openrgb(Some("3.4.0-beta.1")));
        assert!(supports_managed_openrgb(Some("3.4.0")));
        assert!(supports_managed_openrgb(Some("3.5.0-beta.3")));
        for version in [None, Some("unknown"), Some("3.3.0"), Some("3.4.0-beta.0")] {
            let legacy = HelperLocation {
                version: version.map(str::to_owned),
                ..current.clone()
            };
            assert!(!is_current_helper(&legacy));
            for attempt in [Err("Offline.".into()), Ok(legacy.clone())] {
                let error = resolve_downloaded_helper_outcome(
                    attempt,
                    Some(legacy.clone()),
                    false,
                    env!("CARGO_PKG_VERSION"),
                )
                .map_err(helper_recovery)
                .unwrap_err();
                assert!(error.contains("full Windows installer"));
                assert!(error.contains("offline setup"));
            }
        }
    }

    #[test]
    fn online_helper_download_rejects_downgrade_unless_local_fallback_allowed() {
        let older_downloaded = HelperLocation {
            helper_exe: PathBuf::from(r"C:\Cache\AirglowSetup.exe"),
            payload_dir: PathBuf::from(r"C:\Cache\payload"),
            version: Some("3.1.0".to_string()),
            bundled: false,
        };
        let local_bundled = HelperLocation {
            helper_exe: PathBuf::from(r"C:\App\AirglowSetup.exe"),
            payload_dir: PathBuf::from(r"C:\App\payload"),
            version: Some("3.4.0-beta.1".to_string()),
            bundled: true,
        };

        // Fresh portable copy with NO local fallback must reject a downgraded `/releases/latest` download
        // even when `require_current == false`!
        let err_no_fallback = resolve_downloaded_helper_outcome(
            Ok(older_downloaded.clone()),
            None,
            false,
            "3.2.0-beta.1",
        )
        .unwrap_err();
        assert!(err_no_fallback.contains("older than Airglow 3.2.0-beta.1"));

        // A compatible local helper may still repair a newer app's existing setup offline.
        let (chosen, used_fb) = resolve_downloaded_helper_outcome(
            Err("The published helper pack (3.1.0) is older than Airglow 3.5.0-beta.1.".into()),
            Some(local_bundled.clone()),
            false,
            "3.5.0-beta.1",
        )
        .expect("falls back to already-present local helper");
        assert!(used_fb);
        assert_eq!(chosen, local_bundled);

        // When `require_current == true`, NEVER falls back to an older local helper either.
        assert!(
            resolve_downloaded_helper_outcome(
                Ok(older_downloaded),
                Some(local_bundled),
                true,
                "3.5.0-beta.1",
            )
            .is_err()
        );
    }
}
