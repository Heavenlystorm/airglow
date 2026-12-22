//! Detection, safe upgrading, and silent installation/uninstallation of the PawnIO driver.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::log::Log;
use crate::paths::is_under_program_files;
use crate::payload::{PayloadKind, copy_payload_verified};
use crate::win::{
    create_admin_only_temp_dir, file_version, format_version_tuple, has_any_reparse_point,
    hklm_key_exists, product_or_file_version, program_files_dir, read_hklm_dword, read_hklm_string,
    run_hidden, version_at_least,
};

const PAWNIO_UNINSTALL_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO";
const PAWNIO_SERVICE_SUBKEY: &str = r"SYSTEM\CurrentControlSet\Services\PawnIO";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PawnioInstall {
    pub version: Option<(u16, u16, u16, u16)>,
    pub version_string: Option<String>,
    pub marker_path: PathBuf,
    /// True when `HKLM\SYSTEM\CurrentControlSet\Services\PawnIO` is registered.
    pub service_present: bool,
}

impl PawnioInstall {
    pub fn meets(&self, required: &str) -> bool {
        self.service_present
            && self
                .version_string
                .as_deref()
                .is_some_and(|v| version_at_least(v, required))
    }
}

/// Maps PawnIO setup/uninstall exit codes:
/// `0` -> `Ok(false)` (success), `3010 | 1641` -> `Ok(true)` (success, reboot required),
/// any other code -> `Err(code)`.
pub fn classify_exit_code(code: i32) -> std::result::Result<bool, i32> {
    match code {
        0 => Ok(false),
        3010 | 1641 => Ok(true),
        other => Err(other),
    }
}

/// Canonical PawnIO install directory (backed by HKLM `ProgramFilesDir` on Windows).
pub fn install_dir() -> PathBuf {
    program_files_dir().join("PawnIO")
}

/// Checks HKLM Uninstall entries (64-bit, then WOW6432Node) for a registered PawnIO install.
fn detect_from_registry() -> Option<(Option<PathBuf>, Option<String>)> {
    for wow64_32 in [false, true] {
        if !hklm_key_exists(PAWNIO_UNINSTALL_SUBKEY, wow64_32) {
            continue;
        }
        let location = read_hklm_string(PAWNIO_UNINSTALL_SUBKEY, "InstallLocation", wow64_32)
            .map(|s| s.trim().trim_matches('"').to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let display_version = read_hklm_string(PAWNIO_UNINSTALL_SUBKEY, "DisplayVersion", wow64_32)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        return Some((location, display_version));
    }
    None
}

fn service_is_active(key_exists: bool, delete_flag: Option<u32>) -> bool {
    key_exists && delete_flag != Some(1)
}

/// True when `HKLM\SYSTEM\CurrentControlSet\Services\PawnIO` exists with `DeleteFlag=1`,
/// meaning Windows has queued the old kernel service for deletion on the next reboot.
pub fn service_pending_delete() -> bool {
    hklm_key_exists(PAWNIO_SERVICE_SUBKEY, false)
        && read_hklm_dword(PAWNIO_SERVICE_SUBKEY, "DeleteFlag", false) == Some(1)
}

/// Detects an installed (or partially registered) PawnIO driver by inspecting the
/// HKLM Uninstall registry keys, the PawnIO kernel driver service, and the canonical
/// install folder. Returns `None` when no PawnIO installation is present.
pub fn detect() -> Option<PawnioInstall> {
    let service_present = service_is_active(
        hklm_key_exists(PAWNIO_SERVICE_SUBKEY, false),
        read_hklm_dword(PAWNIO_SERVICE_SUBKEY, "DeleteFlag", false),
    );
    if let Some((reg_location, reg_version)) = detect_from_registry() {
        let dir = reg_location.unwrap_or_else(install_dir);
        let uninstaller = dir.join("uninstall.exe");
        let marker_path = if uninstaller.is_file() {
            uninstaller
        } else {
            let lib = dir.join("PawnIOLib.dll");
            if lib.is_file() { lib } else { uninstaller }
        };
        let version = marker_path.is_file().then(|| file_version(&marker_path)).flatten();
        let version_string = marker_path
            .is_file()
            .then(|| product_or_file_version(&marker_path))
            .flatten()
            .or_else(|| version.map(format_version_tuple))
            .or(reg_version);
        return Some(PawnioInstall {
            version,
            version_string,
            marker_path,
            service_present,
        });
    }

    let dir = install_dir();
    let candidates = [dir.join("uninstall.exe"), dir.join("PawnIOLib.dll")];
    for path in candidates {
        if !path.is_file() {
            continue;
        }
        let version = file_version(&path);
        let version_string = product_or_file_version(&path)
            .or_else(|| version.map(format_version_tuple));
        return Some(PawnioInstall {
            version,
            version_string,
            marker_path: path,
            service_present,
        });
    }
    None
}

/// Creates a brand-new admin-protected temporary staging directory (with protected DACL
/// `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)` when elevated so `BUILTIN\Users:(CI)(WD,AD)` is
/// not inherited from `C:\Windows\Temp`) for executing a verified `PawnIO_setup.exe` copy.
fn create_admin_staging_dir() -> Result<PathBuf> {
    create_admin_only_temp_dir("airglow-pawnio")
}

/// Finds an admin-protected installed `uninstall.exe` under `%ProgramFiles%`, verifying
/// that neither the file nor any ancestor directory is a reparse point.
fn installed_admin_uninstaller() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some((Some(loc), _)) = detect_from_registry()
        && is_under_program_files(&loc)
    {
        candidates.push(loc.join("uninstall.exe"));
    }
    let default_uninstaller = install_dir().join("uninstall.exe");
    if is_under_program_files(&default_uninstaller) {
        candidates.push(default_uninstaller);
    }
    candidates
        .into_iter()
        .find(|p| p.is_file() && !has_any_reparse_point(p))
}

/// Ensures a sufficiently new, healthy PawnIO driver is installed using an already
/// admin-staged, SHA-256-verified `PawnIO_setup.exe`.
/// Returns `(was_preexisting, installed_now, reboot_required)`.
///
/// Because `PawnIO_setup.exe` refuses in-place upgrades when an older PawnIO uninstall
/// entry exists, an older or broken installation is silently uninstalled first. If the
/// uninstall requests a reboot (`3010`/`1641`), this returns `(true, false, true)` so
/// Windows can finish removing the old driver before installing the new one.
pub fn ensure_from_verified(
    verified_setup: &Path,
    required_version: &str,
    log: &Log,
) -> Result<(bool, bool, bool)> {
    if service_pending_delete() {
        log.warn(
            "PawnIO service is marked for deletion pending a Windows restart; skipping reinstall until after reboot.",
        );
        return Ok((true, false, true));
    }
    let preexisting = detect();
    if let Some(existing) = &preexisting {
        if existing.meets(required_version) {
            log.info(format!(
                "PawnIO {} is already installed and registered; skipping driver setup.",
                existing
                    .version_string
                    .as_deref()
                    .unwrap_or("(unknown version)")
            ));
            return Ok((true, false, false));
        }
        log.info(format!(
            "Existing PawnIO {} (service_present={}) needs replacement with bundled {}; removing old registration first.",
            existing
                .version_string
                .as_deref()
                .unwrap_or("(unknown version)"),
            existing.service_present,
            required_version
        ));
        let uninstaller = installed_admin_uninstaller();
        let uninstall_reboot = run_pawnio_uninstall_exe(
            uninstaller.as_deref().unwrap_or(verified_setup),
            log,
        )?;
        if uninstall_reboot || service_pending_delete() {
            log.warn(
                "Previous PawnIO driver removal requires a Windows restart before installing the updated driver.",
            );
            return Ok((true, false, true));
        }
    } else {
        log.info(format!(
            "Installing PawnIO {required_version} (silent) because no driver was detected."
        ));
    }

    let output = run_hidden(verified_setup, ["-install", "-silent"])
        .with_context(|| format!("run PawnIO installer {}", verified_setup.display()))?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    log.info(format!(
        "PawnIO installer exited with code {code}. stdout: {} stderr: {}",
        stdout.trim(),
        stderr.trim()
    ));
    match classify_exit_code(code) {
        Ok(reboot_required) => Ok((preexisting.is_some(), true, reboot_required)),
        Err(code) => {
            let detail = format!("{stdout} {stderr}");
            let detail = detail.trim();
            if detail.is_empty() {
                bail!(
                    "PawnIO driver setup failed with exit code {code}. Try running Airglow Setup as administrator."
                )
            } else {
                bail!(
                    "PawnIO driver setup failed with exit code {code}: {}",
                    detail.lines().last().unwrap_or(detail)
                )
            }
        }
    }
}

/// Ensures PawnIO is installed by staging & SHA-256-verifying `PawnIO_setup.exe` from
/// `payload_dir` into an admin-only temp folder first.
pub fn ensure(payload_dir: &Path, required_version: &str, log: &Log) -> Result<(bool, bool, bool)> {
    let staging = create_admin_staging_dir()?;
    let result = (|| {
        let verified = copy_payload_verified(payload_dir, PayloadKind::PawnIo, &staging)?;
        ensure_from_verified(&verified, required_version, log)
    })();
    let _ = crate::zip_extract::remove_dir_all_retry(&staging, 3);
    result
}

fn run_pawnio_uninstall_exe(setup: &Path, log: &Log) -> Result<bool> {
    log.info(format!("Uninstalling PawnIO with {}", setup.display()));
    let output = run_hidden(setup, ["-uninstall", "-silent"])
        .with_context(|| format!("run PawnIO uninstaller {}", setup.display()))?;
    let code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    log.info(format!(
        "PawnIO uninstaller exited with code {code}. stdout: {} stderr: {}",
        stdout.trim(),
        stderr.trim()
    ));
    match classify_exit_code(code) {
        Ok(reboot_required) => Ok(reboot_required),
        Err(code) => {
            let detail = format!("{stdout} {stderr}");
            let detail = detail.trim();
            if detail.is_empty() {
                bail!("PawnIO uninstall failed with exit code {code}")
            } else {
                bail!("PawnIO uninstall failed (exit code {code}): {detail}")
            }
        }
    }
}

/// Uninstalls PawnIO cleanly, returning `Ok(true)` when a Windows restart is required
/// (`3010`/`1641`) and `Ok(false)` when completed immediately.
///
/// Prefers the admin-protected installed `%ProgramFiles%\PawnIO\uninstall.exe` (or HKLM
/// `InstallLocation` verified under `%ProgramFiles%`). Only falls back to
/// `payload_dir\PawnIO_setup.exe` after copying and SHA-256-verifying it against
/// `payload.lock.json` inside an admin-only staging folder.
pub fn uninstall(payload_dir: Option<&Path>, log: &Log) -> Result<bool> {
    if let Some(installed) = installed_admin_uninstaller() {
        return run_pawnio_uninstall_exe(&installed, log);
    }
    if let Some(dir) = payload_dir
        && dir.join(crate::PAWNIO_ASSET).is_file()
    {
        let staging = create_admin_staging_dir()?;
        let result = (|| {
            let verified = copy_payload_verified(dir, PayloadKind::PawnIo, &staging)?;
            run_pawnio_uninstall_exe(&verified, log)
        })();
        let _ = crate::zip_extract::remove_dir_all_retry(&staging, 3);
        return result;
    }
    log.warn("PawnIO uninstaller not found; driver left installed.");
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_dir_ends_with_pawnio() {
        assert_eq!(
            install_dir().file_name().and_then(|s| s.to_str()),
            Some("PawnIO")
        );
    }

    #[test]
    fn pawnio_meets_requires_service_and_minimum_version() {
        let healthy = PawnioInstall {
            version: Some((2, 2, 0, 0)),
            version_string: Some("2.2.0".to_string()),
            marker_path: PathBuf::from(r"C:\Program Files\PawnIO\uninstall.exe"),
            service_present: true,
        };
        assert!(healthy.meets("2.2.0"));
        assert!(healthy.meets("2.1.0"));
        assert!(!healthy.meets("2.2.1"));

        let older = PawnioInstall {
            version: Some((2, 1, 0, 0)),
            version_string: Some("2.1.0".to_string()),
            ..healthy.clone()
        };
        assert!(!older.meets("2.2.0"));

        let missing_service = PawnioInstall {
            service_present: false,
            ..healthy
        };
        assert!(!missing_service.meets("2.2.0"));
    }

    #[test]
    fn exit_code_classification_handles_success_reboot_and_errors() {
        assert_eq!(classify_exit_code(0), Ok(false));
        assert_eq!(classify_exit_code(3010), Ok(true));
        assert_eq!(classify_exit_code(1641), Ok(true));
        assert_eq!(classify_exit_code(1), Err(1));
        assert_eq!(classify_exit_code(5), Err(5));
        assert_eq!(classify_exit_code(-1), Err(-1));
    }

    #[test]
    fn service_is_active_rejects_pending_delete_flag() {
        assert!(service_is_active(true, None));
        assert!(service_is_active(true, Some(0)));
        assert!(!service_is_active(true, Some(1)));
        assert!(!service_is_active(false, None));
        assert!(!service_is_active(false, Some(0)));
    }

    #[test]
    fn pawnio_keeps_fourth_version_component_and_respects_prerelease() {
        assert_eq!(format_version_tuple((2, 2, 0, 0)), "2.2.0");
        assert_eq!(format_version_tuple((2, 2, 0, 4)), "2.2.0.4");

        let rev_install = PawnioInstall {
            version: Some((2, 2, 0, 4)),
            version_string: Some(format_version_tuple((2, 2, 0, 4))),
            marker_path: PathBuf::from(r"C:\Program Files\PawnIO\uninstall.exe"),
            service_present: true,
        };
        assert!(rev_install.meets("2.2.0"));
        assert!(rev_install.meets("2.2.0.4"));
        assert!(!rev_install.meets("2.2.0.5"));

        let prerelease = PawnioInstall {
            version: Some((2, 2, 0, 0)),
            version_string: Some("2.2.0-rc.1".to_string()),
            marker_path: PathBuf::from(r"C:\Program Files\PawnIO\uninstall.exe"),
            service_present: true,
        };
        assert!(!prerelease.meets("2.2.0"));
    }
}
