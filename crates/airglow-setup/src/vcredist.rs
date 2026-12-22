//! Detection and silent installation of the Microsoft Visual C++ v14 runtime that the
//! bundled OpenRGB and its Qt libraries load from System32.
//!
//! The check looks at the DLL files the loader will actually use rather than only at the
//! registry, so a half-removed or very old runtime is caught too.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::VCRUNTIME_MIN;
use crate::log::Log;
use crate::win::{
    file_version, read_hklm_string, reject_reparse_points_for_write, run_hidden,
    system_directory, version_at_least, write_atomic_no_reparse,
};

/// Runtime DLLs that OpenRGB 1.1 and its Qt libraries import and do not ship themselves.
pub const RUNTIME_DLLS: &[&str] = &[
    "msvcp140.dll",
    "msvcp140_1.dll",
    "msvcp140_2.dll",
    "msvcp140_codecvt_ids.dll",
    "vcruntime140.dll",
    "vcruntime140_1.dll",
];

const RUNTIMES_SUBKEY: &str = r"SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64";

/// Set to `1` to run the bundled redistributable even when the runtime is already
/// present. Used by the installer smoke test, which runs on a machine that has it.
pub const FORCE_ENV: &str = "AIRGLOW_SETUP_FORCE_VCREDIST";

pub fn forced() -> bool {
    std::env::var(FORCE_ENV).is_ok_and(|v| v.trim() == "1")
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeCheck {
    /// One line per DLL that is missing or older than [`VCRUNTIME_MIN`].
    pub problems: Vec<String>,
    /// Lowest file version among the runtime DLLs that were found.
    pub lowest: Option<String>,
    /// Version the Visual C++ runtime registry key reports (log only).
    pub registry_version: Option<String>,
}

impl RuntimeCheck {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }

    /// Short description for the setup log.
    pub fn describe(&self) -> String {
        let registry = self.registry_version.as_deref().unwrap_or("not registered");
        if self.ok() {
            format!(
                "Visual C++ runtime {} is present (registry: {registry}).",
                self.lowest.as_deref().unwrap_or("?")
            )
        } else {
            format!(
                "Visual C++ runtime {VCRUNTIME_MIN} or newer is missing (registry: {registry}): {}",
                self.problems.join("; ")
            )
        }
    }
}

/// A file version: major, minor, build, revision.
pub type FileVersion = (u16, u16, u16, u16);

fn version_string(v: FileVersion) -> String {
    format!("{}.{}.{}.{}", v.0, v.1, v.2, v.3)
}

/// Judges a list of `(dll name, file version)` pairs against `min`. Pure, for tests.
pub fn evaluate(found: &[(&str, Option<FileVersion>)], min: &str) -> RuntimeCheck {
    let mut problems = Vec::new();
    let mut lowest: Option<FileVersion> = None;
    for (name, version) in found {
        match version {
            None => problems.push(format!("{name} is missing")),
            Some(v) => {
                lowest = Some(lowest.map_or(*v, |low| low.min(*v)));
                let text = version_string(*v);
                if !version_at_least(&text, min) {
                    problems.push(format!("{name} is {text}"));
                }
            }
        }
    }
    RuntimeCheck {
        problems,
        lowest: lowest.map(version_string),
        registry_version: None,
    }
}

fn registry_version() -> Option<String> {
    [false, true]
        .into_iter()
        .find_map(|wow64_32| read_hklm_string(RUNTIMES_SUBKEY, "Version", wow64_32))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Checks the runtime DLLs in System32.
pub fn detect() -> RuntimeCheck {
    let dir = system_directory();
    let found: Vec<(&str, Option<FileVersion>)> = RUNTIME_DLLS
        .iter()
        .map(|name| {
            let path = dir.join(name);
            (*name, path.is_file().then(|| file_version(&path)).flatten())
        })
        .collect();
    let mut check = evaluate(&found, VCRUNTIME_MIN);
    check.registry_version = registry_version();
    check
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitClass {
    /// Installed, or the same or a newer version was already there.
    Done,
    /// Installed, but Windows must restart to replace files that were in use.
    DoneRebootRequired,
    /// Blocked without installing because Windows already has a pending restart (350 = ERROR_FAIL_NOACTION_REBOOT).
    BlockedByPendingReboot,
    /// Another Windows Installer setup is running (1618); worth retrying.
    Busy,
    Failed(i32),
}

/// Maps `vc_redist.x64.exe` exit codes.
pub fn classify_exit_code(code: i32) -> ExitClass {
    match code {
        0 | 1638 => ExitClass::Done,
        3010 | 1641 => ExitClass::DoneRebootRequired,
        350 => ExitClass::BlockedByPendingReboot,
        1618 => ExitClass::Busy,
        other => ExitClass::Failed(other),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureOutcome {
    /// The redistributable ran and reported success.
    pub ran_ok: bool,
    pub reboot_required: bool,
    /// Last exit code from the redistributable, when it ran.
    pub exit_code: Option<i32>,
    /// Runtime state after the run.
    pub check: RuntimeCheck,
}

fn outcome_from_class(
    class: ExitClass,
    exit_code: Option<i32>,
    check: RuntimeCheck,
) -> EnsureOutcome {
    EnsureOutcome {
        ran_ok: matches!(class, ExitClass::Done | ExitClass::DoneRebootRequired),
        reboot_required: matches!(
            class,
            ExitClass::DoneRebootRequired | ExitClass::BlockedByPendingReboot
        ),
        exit_code,
        check,
    }
}
fn copy_log_no_reparse(staged_log: &Path, dest_log: &Path) -> std::io::Result<()> {
    reject_reparse_points_for_write(dest_log).map_err(std::io::Error::other)?;
    let bytes = std::fs::read(staged_log)?;
    write_atomic_no_reparse(dest_log, &bytes).map_err(std::io::Error::other)
}

/// Runs an already admin-staged, SHA-256-verified `vc_redist.x64.exe` silently, retrying
/// while another installer holds the Windows Installer lock, then checks the DLLs again.
///
/// The elevated redistributable logs into the admin-owned directory containing `setup` when
/// available, then copies `vcredist.log` back into `log_dir` through `write_atomic_no_reparse` so
/// elevated execution never opens a writable user-dir path directly.
pub fn ensure_from_verified(setup: &Path, log_dir: &Path, log: &Log) -> EnsureOutcome {
    let dest_log = log_dir.join("vcredist.log");
    let staging_dir = setup.parent().filter(|p| !p.as_os_str().is_empty());
    let staged_log: Option<PathBuf> = staging_dir.map(|dir| dir.join("vcredist.log"));
    let exec_log_path: Option<&Path> = match staged_log.as_deref() {
        Some(path) => Some(path),
        None => reject_reparse_points_for_write(&dest_log)
            .ok()
            .map(|_| dest_log.as_path()),
    };
    let mut exit_code = None;
    let mut class = ExitClass::Failed(-1);
    for attempt in 0..3 {
        if attempt > 0 {
            log.info("Another installer is running; trying the Visual C++ runtime again in 10 seconds.");
            std::thread::sleep(Duration::from_secs(10));
        }
        let outcome = match exec_log_path {
            Some(path) => {
                let log_arg = path.display().to_string();
                run_hidden(setup, ["/install", "/quiet", "/norestart", "/log", log_arg.as_str()])
            }
            None => {
                log.warn(format!(
                    "Refusing unsafe vcredist log path {}; running without /log.",
                    dest_log.display()
                ));
                run_hidden(setup, ["/install", "/quiet", "/norestart"])
            }
        };
        match outcome {
            Ok(output) => {
                let code = output.status.code().unwrap_or(-1);
                log.info(format!(
                    "Visual C++ runtime setup exited with code {code} (log: {}).",
                    dest_log.display()
                ));
                exit_code = Some(code);
                class = classify_exit_code(code);
            }
            Err(e) => {
                log.warn(format!("Could not run {}: {e}", setup.display()));
                class = ExitClass::Failed(-1);
                break;
            }
        }
        if class != ExitClass::Busy {
            break;
        }
    }
    if let Some(staged) = staged_log.as_deref()
        && staged.is_file()
        && let Err(e) = copy_log_no_reparse(staged, &dest_log)
    {
        log.warn(format!(
            "Could not copy Visual C++ runtime log to {}: {e}",
            dest_log.display()
        ));
    }
    let check = detect();
    log.info(check.describe());
    outcome_from_class(class, exit_code, check)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_exit_codes() {
        assert_eq!(classify_exit_code(0), ExitClass::Done);
        assert_eq!(classify_exit_code(1638), ExitClass::Done);
        assert_eq!(classify_exit_code(350), ExitClass::BlockedByPendingReboot);
        assert_eq!(classify_exit_code(3010), ExitClass::DoneRebootRequired);
        assert_eq!(classify_exit_code(1641), ExitClass::DoneRebootRequired);
        assert_eq!(classify_exit_code(1618), ExitClass::Busy);
        assert_eq!(classify_exit_code(1603), ExitClass::Failed(1603));
        assert_eq!(classify_exit_code(-1), ExitClass::Failed(-1));
    }

    #[test]
    fn current_runtime_passes() {
        let check = evaluate(
            &[
                ("msvcp140.dll", Some((14, 52, 37025, 0))),
                ("vcruntime140_1.dll", Some((14, 44, 35211, 0))),
            ],
            "14.44",
        );
        assert!(check.ok(), "{check:?}");
        assert_eq!(check.lowest.as_deref(), Some("14.44.35211.0"));
    }

    #[test]
    fn missing_or_old_dlls_fail() {
        let check = evaluate(
            &[
                ("msvcp140.dll", Some((14, 29, 30133, 0))),
                ("msvcp140_codecvt_ids.dll", None),
                ("vcruntime140.dll", Some((14, 50, 1, 0))),
            ],
            "14.44",
        );
        assert!(!check.ok());
        assert_eq!(
            check.problems,
            vec![
                "msvcp140.dll is 14.29.30133.0".to_string(),
                "msvcp140_codecvt_ids.dll is missing".to_string(),
            ]
        );
        assert_eq!(check.lowest.as_deref(), Some("14.29.30133.0"));
        assert!(check.describe().contains("14.44 or newer is missing"));
    }

    #[test]
    fn nothing_installed_fails() {
        let check = evaluate(&[("msvcp140.dll", None)], "14.44");
        assert!(!check.ok());
        assert_eq!(check.lowest, None);
    }

    #[cfg(windows)]
    #[test]
    fn detect_runs_on_this_machine() {
        // Only checks that detection completes and lists every DLL it could not judge.
        let check = detect();
        assert!(check.problems.len() <= RUNTIME_DLLS.len());
    }

    #[test]
    fn copy_log_no_reparse_transfers_staged_log() {
        let root = std::env::temp_dir().join(format!(
            "airglow_vc_log_test_{}_{}",
            std::process::id(),
            crate::win::random_hex(6)
        ));
        let staged = root.join("staging").join("vcredist.log");
        let dest = root.join("user").join("vcredist.log");
        std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
        std::fs::write(&staged, b"vc log payload\n").unwrap();

        copy_log_no_reparse(&staged, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"vc log payload\n");

        // Replacing an existing regular log works atomically.
        std::fs::write(&staged, b"updated log\n").unwrap();
        copy_log_no_reparse(&staged, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"updated log\n");

        // Reject device/verbatim bypass paths before creating parent directories.
        let bad = Path::new(r"\\.\C:\airglow_should_not_exist\vcredist.log");
        assert!(copy_log_no_reparse(&staged, bad).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn exit_code_350_sets_ran_ok_false_and_reboot_required_true() {
        let missing = evaluate(&[("msvcp140.dll", None)], "14.44");
        let blocked = outcome_from_class(classify_exit_code(350), Some(350), missing.clone());
        assert!(!blocked.ran_ok);
        assert!(blocked.reboot_required);
        assert_eq!(blocked.exit_code, Some(350));

        let installed_reboot =
            outcome_from_class(classify_exit_code(3010), Some(3010), missing.clone());
        assert!(installed_reboot.ran_ok);
        assert!(installed_reboot.reboot_required);

        let installed_ok = outcome_from_class(classify_exit_code(1638), Some(1638), missing);
        assert!(installed_ok.ran_ok);
        assert!(!installed_ok.reboot_required);
    }
}
