//! Install, uninstall, stop and status operations for the managed backend.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::args::Components;
use crate::autostart;
use crate::config_xml::merge_lhm_config;
use crate::log::Log;
use crate::manifest::{
    BackendManifest, InstalledComponent, InstalledComponents, InstalledPawnio, InstalledTasks,
};
use crate::paths::{
    backend_manifest_path, current_exe_dir, default_backend_dir, validate_elevated_backend_dir,
    validate_uninstall_backend_dir,
};
use crate::payload::{PayloadKind, copy_payload_verified, lock_for};
use crate::result::{ComponentStatus, SetupResult, SetupStatus, TaskStatus, now_unix};
use crate::tasks::{
    TaskSpec, delete_task, install_task_in_dir, run_task, stop_task, task_exists,
};
use crate::vcredist;
use crate::win::{
    account_is_local_admin, http_ready, is_elevated, kill_processes, process_snapshot,
    processes_running, random_hex, resolve_user_sid, run_hidden, schtasks_exe, tcp_ready,
    wait_for_backends,
};
use crate::zip_extract::{extract_zip, find_file, remove_dir_all_retry, rename_retry};
use crate::{
    LHM_CONFIG_FILE, LHM_DIR_NAME, LHM_EXE, LHM_PORT, LHM_TASK_NAME, LHM_URL, OPENRGB_DIR_NAME,
    OPENRGB_EXE, OPENRGB_PORT, OPENRGB_SERVER_ARGS, OPENRGB_TASK_NAME, VERSION,
};

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub backend_dir: PathBuf,
    pub payload_dir: PathBuf,
    pub app_dir: Option<PathBuf>,
    pub user: String,
    pub components: Components,
    pub dry_run: bool,
    pub no_stop_existing: bool,
}

#[derive(Debug, Clone)]
pub struct InstallOutcome {
    pub result: SetupResult,
    pub manifest: BackendManifest,
}

#[derive(Debug, Clone)]
pub struct UninstallOptions {
    pub backend_dir: PathBuf,
    pub payload_dir: Option<PathBuf>,
    pub remove_pawnio: bool,
}

/// Removes a temporary staging directory when dropped so errors never leave leftovers.
struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = remove_dir_all_retry(&self.0, 3);
    }
}

#[derive(Debug, Clone)]
struct PreservedComponent {
    component: InstalledComponent,
    task_name: Option<String>,
}

fn resolve_preserved_component(
    selected: bool,
    old_comp: Option<&InstalledComponent>,
    old_task: Option<&str>,
    expected_exe: &Path,
) -> Option<PreservedComponent> {
    if selected || !expected_exe.is_file() {
        return None;
    }
    old_comp.map(|component| PreservedComponent {
        component: component.clone(),
        task_name: old_task.map(str::to_string),
    })
}

fn rollback_manifest_file(manifest_path: &Path, old_manifest_raw: Option<&[u8]>) {
    match old_manifest_raw {
        Some(bytes) => {
            let _ = std::fs::write(manifest_path, bytes);
        }
        None => {
            let _ = std::fs::remove_file(manifest_path);
        }
    }
}

/// Reverts newly created Task Scheduler entries, freshly started backend processes, and
/// `backend.json` if an installation fails before Step 6 verification succeeds.
struct InstallRollbackGuard<'a> {
    backend_dir: &'a Path,
    manifest_path: &'a Path,
    log: &'a Log,
    old_manifest_raw: Option<Vec<u8>>,
    manifest_written: bool,
    had_lhm_task: bool,
    had_openrgb_task: bool,
    registered_lhm: bool,
    registered_openrgb: bool,
    started_lhm: bool,
    started_openrgb: bool,
    committed: bool,
}

impl Drop for InstallRollbackGuard<'_> {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        if self.registered_lhm && !self.had_lhm_task {
            stop_task(LHM_TASK_NAME);
            let _ = delete_task(LHM_TASK_NAME);
        }
        if self.registered_openrgb && !self.had_openrgb_task {
            stop_task(OPENRGB_TASK_NAME);
            let _ = delete_task(OPENRGB_TASK_NAME);
        }
        let mut stop_names = Vec::new();
        if self.started_lhm && !self.had_lhm_task {
            stop_names.push(LHM_EXE);
        }
        if self.started_openrgb && !self.had_openrgb_task {
            stop_names.push(OPENRGB_EXE);
        }
        if !stop_names.is_empty() {
            kill_processes(&stop_names, Some(self.backend_dir), self.log);
        }
        if self.manifest_written {
            rollback_manifest_file(self.manifest_path, self.old_manifest_raw.as_deref());
        }
    }
}

fn lhm_dir(backend_dir: &Path) -> PathBuf {
    backend_dir.join(LHM_DIR_NAME)
}

fn openrgb_dir(backend_dir: &Path) -> PathBuf {
    backend_dir.join(OPENRGB_DIR_NAME)
}

fn spawn_direct(exe: &Path, args: &[&str], dir: &Path) -> Result<()> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::win::CREATE_NO_WINDOW);
    }
    cmd.spawn()
        .with_context(|| format!("start {}", exe.display()))?;
    Ok(())
}

/// Atomically swaps `source_dir` into `target` by moving an existing `target` aside to
/// `backup` first, renaming `source_dir -> target` with retries, rolling back on error,
/// and removing `backup` only after the new copy is in place.
fn swap_directory_atomic(source_dir: &Path, target: &Path, backup: &Path) -> Result<()> {
    let mut moved_to_backup = false;
    if target.exists() {
        let _ = remove_dir_all_retry(backup, 2);
        if rename_retry(target, backup, 6).is_ok() {
            moved_to_backup = true;
        } else {
            remove_dir_all_retry(target, 8)
                .with_context(|| format!("replace {}", target.display()))?;
        }
    }
    if let Err(e) = rename_retry(source_dir, target, 8) {
        if moved_to_backup {
            let _ = rename_retry(backup, target, 4);
        }
        return Err(e.context(format!("move into {}", target.display())));
    }
    if moved_to_backup {
        let _ = remove_dir_all_retry(backup, 4);
    }
    Ok(())
}

fn extract_lhm(zip: &Path, backend_dir: &Path, log: &Log) -> Result<PathBuf> {
    let tag = format!("{}-{}", std::process::id(), random_hex(8));
    let staging = backend_dir.join(format!(".staging-lhm-{tag}"));
    let backup = backend_dir.join(format!(".backup-lhm-{tag}"));
    let _guard = StagingGuard(staging.clone());
    let _ = remove_dir_all_retry(&staging, 2);
    extract_zip(zip, &staging).with_context(|| format!("extract {}", zip.display()))?;
    let staging_exe = find_file(&staging, LHM_EXE).ok_or_else(|| {
        anyhow::anyhow!(
            "{} did not contain {}; the helper pack may be corrupted.",
            zip.display(),
            LHM_EXE
        )
    })?;
    let source_dir = staging_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("LibreHardwareMonitor.exe has no parent folder"))?
        .to_path_buf();
    let target = lhm_dir(backend_dir);
    let old_config = std::fs::read_to_string(target.join(LHM_CONFIG_FILE)).ok();
    swap_directory_atomic(&source_dir, &target, &backup)?;
    let exe = target.join(LHM_EXE);
    if !exe.is_file() {
        bail!(
            "{} is missing after extraction; the helper pack may be corrupted.",
            exe.display()
        );
    }
    let config = merge_lhm_config(old_config.as_deref(), LHM_PORT);
    let config_path = target.join(LHM_CONFIG_FILE);
    std::fs::write(&config_path, config)
        .with_context(|| format!("write {}", config_path.display()))?;
    log.info(format!(
        "Installed LibreHardwareMonitor {} to {}",
        lock_for(PayloadKind::Lhm).version,
        target.display()
    ));
    Ok(exe)
}

fn extract_openrgb(zip: &Path, backend_dir: &Path, log: &Log) -> Result<PathBuf> {
    let tag = format!("{}-{}", std::process::id(), random_hex(8));
    let staging = backend_dir.join(format!(".staging-openrgb-{tag}"));
    let backup = backend_dir.join(format!(".backup-openrgb-{tag}"));
    let _guard = StagingGuard(staging.clone());
    let _ = remove_dir_all_retry(&staging, 2);
    extract_zip(zip, &staging).with_context(|| format!("extract {}", zip.display()))?;
    let staging_exe = find_file(&staging, OPENRGB_EXE).ok_or_else(|| {
        anyhow::anyhow!(
            "{} did not contain {}; the helper pack may be corrupted.",
            zip.display(),
            OPENRGB_EXE
        )
    })?;
    let source_dir = staging_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("OpenRGB.exe has no parent folder"))?
        .to_path_buf();
    let target = openrgb_dir(backend_dir);
    swap_directory_atomic(&source_dir, &target, &backup)?;
    let exe = target.join(OPENRGB_EXE);
    if !exe.is_file() {
        bail!(
            "{} is missing after extraction; the helper pack may be corrupted.",
            exe.display()
        );
    }
    log.info(format!(
        "Installed OpenRGB {} to {}",
        lock_for(PayloadKind::OpenRgb).version,
        target.display()
    ));
    Ok(exe)
}

fn sensor_task(backend_dir: &Path, exe: &Path, user: &str) -> TaskSpec {
    TaskSpec {
        name: LHM_TASK_NAME.to_string(),
        command: exe.to_path_buf(),
        arguments: String::new(),
        working_dir: exe.parent().unwrap_or(backend_dir).to_path_buf(),
        user: user.to_string(),
        delay_secs: 5,
        description: "Starts LibreHardwareMonitor for Airglow sensor and fan control.".to_string(),
    }
}

fn openrgb_task(backend_dir: &Path, exe: &Path, user: &str) -> TaskSpec {
    TaskSpec {
        name: OPENRGB_TASK_NAME.to_string(),
        command: exe.to_path_buf(),
        arguments: OPENRGB_SERVER_ARGS.join(" "),
        working_dir: exe.parent().unwrap_or(backend_dir).to_path_buf(),
        user: user.to_string(),
        delay_secs: 8,
        description: "Starts the loopback OpenRGB SDK server for Airglow lighting.".to_string(),
    }
}

/// Whether the bundled OpenRGB can load its Visual C++ runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenRgbRuntime {
    Ready,
    /// The runtime was installed but files in use are replaced at the next restart:
    /// register the sign-in task, but don't start OpenRGB before the restart.
    PendingReboot,
    /// The runtime is still missing: don't register or start OpenRGB, so Windows does
    /// not show a "DLL was not found" error at every sign-in.
    Missing,
}

fn openrgb_runtime_after(
    outcome: &vcredist::EnsureOutcome,
    warnings: &mut Vec<String>,
    log: &Log,
) -> OpenRgbRuntime {
    if outcome.check.ok() {
        return OpenRgbRuntime::Ready;
    }
    if outcome.reboot_required {
        let note = "Restart Windows to finish installing the Visual C++ runtime that OpenRGB needs. OpenRGB starts at the next sign-in.".to_string();
        log.warn(&note);
        warnings.push(note);
        return OpenRgbRuntime::PendingReboot;
    }
    let reason = match outcome.exit_code {
        None => "its installer could not be started".to_string(),
        Some(code) if !outcome.ran_ok => format!("its installer exited with code {code}"),
        Some(_) => outcome.check.problems.join("; "),
    };
    let note = format!(
        "OpenRGB needs the Microsoft Visual C++ runtime {} or newer, which could not be installed ({reason}). OpenRGB stays off until it is; click Repair full install to try again.",
        crate::VCRUNTIME_MIN
    );
    log.warn(&note);
    warnings.push(note);
    OpenRgbRuntime::Missing
}

/// Installs or repairs the managed backend. In `dry_run` mode the payloads are verified
/// and extracted and the manifest is written, but no driver, tasks, processes or ports
/// are touched.
pub fn install_backend(opts: &InstallOptions, log: &Log) -> Result<InstallOutcome> {
    if !opts.components.any() {
        bail!("No components selected");
    }
    if !opts.dry_run {
        validate_elevated_backend_dir(&opts.backend_dir)?;
    }
    let lhm_pin = lock_for(PayloadKind::Lhm);
    let openrgb_pin = lock_for(PayloadKind::OpenRgb);
    let pawnio_pin = lock_for(PayloadKind::PawnIo);

    std::fs::create_dir_all(&opts.backend_dir)
        .with_context(|| format!("create backend folder {}", opts.backend_dir.display()))?;

    // Copy and SHA-256-verify every needed payload into a fresh staging directory inside
    // the admin-owned backend folder BEFORE stopping processes, running PawnIO, or
    // extracting archives. This eliminates TOCTOU windows against user-writable payload dirs.
    let staging_root = opts
        .backend_dir
        .join(format!(".staging-setup-{}-{}", std::process::id(), random_hex(12)));
    std::fs::create_dir_all(&staging_root)
        .with_context(|| format!("create staging folder {}", staging_root.display()))?;
    let _staging_guard = StagingGuard(staging_root.clone());

    let lhm_zip = if opts.components.lhm {
        Some(copy_payload_verified(
            &opts.payload_dir,
            PayloadKind::Lhm,
            &staging_root,
        )?)
    } else {
        None
    };
    let openrgb_zip = if opts.components.openrgb {
        Some(copy_payload_verified(
            &opts.payload_dir,
            PayloadKind::OpenRgb,
            &staging_root,
        )?)
    } else {
        None
    };
    let pawnio_setup = copy_payload_verified(&opts.payload_dir, PayloadKind::PawnIo, &staging_root)?;

    // OpenRGB needs the Microsoft Visual C++ runtime. Check the DLLs first and stage the
    // bundled redistributable only when it will run (dry runs always verify it).
    let vc_before = opts.components.openrgb.then(vcredist::detect);
    if let Some(check) = &vc_before {
        log.info(check.describe());
    }
    let vc_needed = vc_before
        .as_ref()
        .is_some_and(|check| !check.ok() || vcredist::forced());
    let vcredist_setup = if vc_needed || (opts.dry_run && opts.components.openrgb) {
        Some(copy_payload_verified(
            &opts.payload_dir,
            PayloadKind::VcRedist,
            &staging_root,
        )?)
    } else {
        None
    };
    log.info(format!(
        "Staged and verified payloads: PawnIO {}, LibreHardwareMonitor {}, OpenRGB {}, Visual C++ runtime {}",
        pawnio_pin.version,
        if opts.components.lhm {
            &lhm_pin.version
        } else {
            "(skipped)"
        },
        if opts.components.openrgb {
            &openrgb_pin.version
        } else {
            "(skipped)"
        },
        if vcredist_setup.is_some() {
            &lock_for(PayloadKind::VcRedist).version
        } else {
            "(not needed)"
        }
    ));

    let manifest_path = backend_manifest_path(&opts.backend_dir);
    let old_manifest_raw = std::fs::read(&manifest_path).ok();
    let old_manifest = BackendManifest::load(&manifest_path).unwrap_or_else(|e| {
        log.warn(format!("Existing backend manifest could not be read: {e}"));
        None
    });

    let mut warnings: Vec<String> = Vec::new();

    // Resolve target user SID (reliable for Microsoft Accounts / Entra ID) and check
    // whether the target account is a standard (non-admin) user.
    let task_user = if opts.dry_run {
        opts.user.clone()
    } else {
        match resolve_user_sid(&opts.user) {
            Some(sid) => {
                log.info(format!("Resolved task account {} to SID {sid}", opts.user));
                sid
            }
            None => opts.user.clone(),
        }
    };
    let target_is_standard_user =
        !opts.dry_run && account_is_local_admin(&task_user) == Some(false);
    if target_is_standard_user {
        let note = format!(
            "The Windows account \"{}\" is a standard (non-administrator) account; InteractiveToken sign-in tasks cannot automatically elevate LibreHardwareMonitor at login.",
            opts.user
        );
        log.warn(&note);
        warnings.push(note);
    }

    // 1. Stop tasks and processes that would hold files, loopback ports, or PawnIO driver
    //    handles BEFORE upgrading PawnIO or unpacking backends.
    let pawnio_needs_change = !opts.dry_run
        && crate::pawnio::detect().is_none_or(|existing| !existing.meets(&pawnio_pin.version));
    if !opts.dry_run && !opts.no_stop_existing {
        let mut names: Vec<&str> = Vec::new();
        if opts.components.lhm || pawnio_needs_change {
            stop_task(LHM_TASK_NAME);
            names.push(LHM_EXE);
        }
        if opts.components.openrgb || pawnio_needs_change {
            stop_task(OPENRGB_TASK_NAME);
            names.push(OPENRGB_EXE);
        }
        let killed = kill_processes(&names, None, log);
        if !killed.is_empty() {
            let mut unique = killed.clone();
            unique.sort();
            unique.dedup();
            warnings.push(format!(
                "Stopped running {} so the managed backend could start.",
                unique.join(", ")
            ));
        }
    }

    // 2. Driver. Both LibreHardwareMonitor and OpenRGB use PawnIO for low-level access.
    let (pawnio_preexisting, pawnio_installed_now, reboot_required) = if opts.dry_run {
        let detected = crate::pawnio::detect();
        if detected.is_some() {
            log.info("Dry run: PawnIO already installed; not running driver setup.");
        } else {
            log.info("Dry run: PawnIO is not installed; a real run would install it.");
        }
        (detected.is_some(), false, false)
    } else {
        crate::pawnio::ensure_from_verified(&pawnio_setup, &pawnio_pin.version, log)?
    };
    let pawnio_uninstall_reboot = pawnio_preexisting && !pawnio_installed_now && reboot_required;
    if pawnio_uninstall_reboot {
        let note = format!(
            "Restart Windows to finish removing the previous PawnIO driver, then run Repair full install to install PawnIO {}.",
            pawnio_pin.version
        );
        log.warn(&note);
        warnings.push(note);
    }

    // 2b. Microsoft Visual C++ runtime for OpenRGB. A failure here never blocks the
    //     sensor backend; OpenRGB just stays off until a repair installs the runtime.
    let mut vc_reboot = false;
    let openrgb_runtime = match (&vc_before, &vcredist_setup) {
        (None, _) => OpenRgbRuntime::Ready,
        (Some(check), _) if opts.dry_run => {
            if vc_needed {
                log.info(format!(
                    "Dry run: a real run would install the bundled Visual C++ runtime {}.",
                    lock_for(PayloadKind::VcRedist).version
                ));
            } else {
                log.info(format!(
                    "Dry run: Visual C++ runtime already present ({}).",
                    check.lowest.as_deref().unwrap_or("?")
                ));
            }
            OpenRgbRuntime::Ready
        }
        (Some(_), Some(setup)) if vc_needed => {
            let log_dir = log
                .path()
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| opts.backend_dir.clone());
            let outcome = vcredist::ensure_from_verified(setup, &log_dir, log);
            vc_reboot = outcome.reboot_required;
            openrgb_runtime_after(&outcome, &mut warnings, log)
        }
        (Some(_), _) => OpenRgbRuntime::Ready,
    };

    // 3. Unpack the selected components from the admin-staged verified archives.
    let installed_lhm_exe = if let Some(zip) = &lhm_zip {
        Some(extract_lhm(zip, &opts.backend_dir, log)?)
    } else {
        None
    };
    let installed_openrgb_exe = if let Some(zip) = &openrgb_zip {
        Some(extract_openrgb(zip, &opts.backend_dir, log)?)
    } else {
        None
    };
    let preserved_lhm = resolve_preserved_component(
        opts.components.lhm,
        old_manifest.as_ref().and_then(|m| m.components.lhm.as_ref()),
        old_manifest.as_ref().and_then(|m| m.tasks.sensors.as_deref()),
        &lhm_dir(&opts.backend_dir).join(LHM_EXE),
    );
    let preserved_openrgb = resolve_preserved_component(
        opts.components.openrgb,
        old_manifest
            .as_ref()
            .and_then(|m| m.components.openrgb.as_ref()),
        old_manifest.as_ref().and_then(|m| m.tasks.openrgb.as_deref()),
        &openrgb_dir(&opts.backend_dir).join(OPENRGB_EXE),
    );

    let mut rollback = InstallRollbackGuard {
        backend_dir: &opts.backend_dir,
        manifest_path: &manifest_path,
        log,
        old_manifest_raw,
        manifest_written: false,
        had_lhm_task: !opts.dry_run && task_exists(LHM_TASK_NAME),
        had_openrgb_task: !opts.dry_run && task_exists(OPENRGB_TASK_NAME),
        registered_lhm: false,
        registered_openrgb: false,
        started_lhm: false,
        started_openrgb: false,
        committed: opts.dry_run,
    };

    // 4. Register (or remove) sign-in tasks using the admin-only staging folder for XML.
    //    Omitted components on a partial `--components` install preserve their existing task
    //    when still installed on disk.
    let mut tasks = InstalledTasks::default();
    if !opts.dry_run {
        if let Some(exe) = &installed_lhm_exe {
            install_task_in_dir(
                &sensor_task(&opts.backend_dir, exe, &task_user),
                Some(&staging_root),
            )?;
            rollback.registered_lhm = true;
            log.info(format!(
                "Registered sign-in task \"{LHM_TASK_NAME}\" for {} ({task_user})",
                opts.user
            ));
            tasks.sensors = Some(LHM_TASK_NAME.to_string());
        } else if let Some(prev) = &preserved_lhm {
            tasks.sensors = prev.task_name.clone();
        } else {
            delete_task(LHM_TASK_NAME)?;
        }
        match &installed_openrgb_exe {
            Some(exe) if openrgb_runtime != OpenRgbRuntime::Missing => {
                install_task_in_dir(
                    &openrgb_task(&opts.backend_dir, exe, &task_user),
                    Some(&staging_root),
                )?;
                rollback.registered_openrgb = true;
                log.info(format!(
                    "Registered sign-in task \"{OPENRGB_TASK_NAME}\" for {} ({task_user})",
                    opts.user
                ));
                tasks.openrgb = Some(OPENRGB_TASK_NAME.to_string());
            }
            Some(_) => {
                stop_task(OPENRGB_TASK_NAME);
                delete_task(OPENRGB_TASK_NAME)?;
                log.warn(format!(
                    "Did not register \"{OPENRGB_TASK_NAME}\" because the Visual C++ runtime is missing."
                ));
            }
            None => {
                if let Some(prev) = &preserved_openrgb {
                    tasks.openrgb = prev.task_name.clone();
                } else {
                    delete_task(OPENRGB_TASK_NAME)?;
                }
            }
        }
    } else {
        tasks.sensors = installed_lhm_exe
            .as_ref()
            .map(|_| LHM_TASK_NAME.to_string())
            .or_else(|| preserved_lhm.as_ref().and_then(|p| p.task_name.clone()));
        tasks.openrgb = installed_openrgb_exe
            .as_ref()
            .map(|_| OPENRGB_TASK_NAME.to_string())
            .or_else(|| preserved_openrgb.as_ref().and_then(|p| p.task_name.clone()));
        log.info("Dry run: skipped task registration.");
    }

    let previous_disabled = old_manifest
        .as_ref()
        .map(|m| m.disabled_autostarts.clone())
        .unwrap_or_default();

    // 5. Write the manifest before starting, so a crash still leaves a repair anchor
    //    (rolled back by `InstallRollbackGuard` if Step 6 verification fails).
    let app_dir = opts
        .app_dir
        .clone()
        .or_else(current_exe_dir)
        .map(|p| p.display().to_string());
    let mut manifest = BackendManifest {
        schema: crate::manifest::MANIFEST_SCHEMA,
        app_version: VERSION.to_string(),
        helper_version: VERSION.to_string(),
        installed_at_unix: now_unix(),
        backend_dir: opts.backend_dir.display().to_string(),
        user: opts.user.clone(),
        app_dir,
        payload_dir: opts.payload_dir.display().to_string(),
        components: InstalledComponents {
            lhm: installed_lhm_exe
                .as_ref()
                .map(|exe| InstalledComponent {
                    version: lhm_pin.version.clone(),
                    path: exe.display().to_string(),
                    sha256: lhm_pin.sha256.clone(),
                })
                .or_else(|| preserved_lhm.as_ref().map(|p| p.component.clone())),
            openrgb: installed_openrgb_exe
                .as_ref()
                .map(|exe| InstalledComponent {
                    version: openrgb_pin.version.clone(),
                    path: exe.display().to_string(),
                    sha256: openrgb_pin.sha256.clone(),
                })
                .or_else(|| preserved_openrgb.as_ref().map(|p| p.component.clone())),
            pawnio: if pawnio_uninstall_reboot {
                None
            } else {
                Some(InstalledPawnio {
                    version: pawnio_pin.version.clone(),
                    preexisting: pawnio_preexisting,
                    installed_now: pawnio_installed_now,
                    reboot_required,
                })
            },
        },
        tasks: tasks.clone(),
        lhm_url: LHM_URL.to_string(),
        openrgb_endpoint: format!("127.0.0.1:{OPENRGB_PORT}"),
        disabled_autostarts: previous_disabled.clone(),
    };
    manifest
        .save(&manifest_path)
        .with_context(|| format!("write {}", manifest_path.display()))?;
    rollback.manifest_written = true;

    // 6. Start the backends and verify both loopback servers. OpenRGB only starts now when
    //    its Visual C++ runtime is ready.
    let openrgb_start = installed_openrgb_exe
        .as_ref()
        .filter(|_| openrgb_runtime == OpenRgbRuntime::Ready);
    let mut lhm_ready = installed_lhm_exe.is_none();
    let mut openrgb_ready = openrgb_start.is_none();
    if !opts.dry_run {
        let mut start_notes = Vec::new();
        if installed_lhm_exe.is_some() {
            rollback.started_lhm = true;
            if let Err(e) = run_task(LHM_TASK_NAME) {
                start_notes.push(format!(
                    "Could not launch \"{LHM_TASK_NAME}\" via Task Scheduler: {e}"
                ));
            }
        } else if pawnio_needs_change
            && preserved_lhm.as_ref().is_some_and(|p| p.task_name.is_some())
        {
            let _ = run_task(LHM_TASK_NAME);
        }
        if openrgb_start.is_some() {
            rollback.started_openrgb = true;
            if let Err(e) = run_task(OPENRGB_TASK_NAME) {
                start_notes.push(format!(
                    "Could not launch \"{OPENRGB_TASK_NAME}\" via Task Scheduler: {e}"
                ));
            }
        } else if pawnio_needs_change
            && preserved_openrgb
                .as_ref()
                .is_some_and(|p| p.task_name.is_some())
        {
            let _ = run_task(OPENRGB_TASK_NAME);
        }
        for note in &start_notes {
            log.warn(note);
            warnings.push(note.clone());
        }

        let (lr, or) = wait_for_backends(
            installed_lhm_exe.is_some(),
            openrgb_start.is_some(),
            Duration::from_secs(25),
        );
        lhm_ready = lr;
        openrgb_ready = or;

        // If a backend process did not even start, try a direct spawn as a fallback
        // (useful when Task Scheduler is restricted on a managed PC). Never use this
        // fallback for a standard (non-admin) user account, because spawning under the
        // UAC admin token would hide the fact that sign-in tasks cannot elevate at login.
        let mut lhm_fallback = false;
        let mut openrgb_fallback = false;
        if !target_is_standard_user {
            if let Some(exe) = &installed_lhm_exe
                && !lhm_ready
                && !processes_running(&[LHM_EXE], Some(&opts.backend_dir))
            {
                let dir = exe.parent().unwrap_or(&opts.backend_dir);
                match spawn_direct(exe, &[], dir) {
                    Ok(()) => {
                        rollback.started_lhm = true;
                        lhm_fallback = true;
                        warnings.push(
                            "LibreHardwareMonitor was started directly because Task Scheduler did not launch it."
                                .to_string(),
                        );
                    }
                    Err(e) => return Err(e.context("LibreHardwareMonitor did not start")),
                }
            }
            if let Some(exe) = &openrgb_start
                && !openrgb_ready
                && !processes_running(&[OPENRGB_EXE], Some(&opts.backend_dir))
            {
                if let Err(e) = spawn_direct(
                    exe,
                    OPENRGB_SERVER_ARGS,
                    exe.parent().unwrap_or(&opts.backend_dir),
                ) {
                    let note = format!("OpenRGB did not start: {e}");
                    log.warn(&note);
                    warnings.push(note);
                } else {
                    rollback.started_openrgb = true;
                    openrgb_fallback = true;
                    warnings.push(
                        "OpenRGB was started directly because Task Scheduler did not launch it."
                            .to_string(),
                    );
                }
            }
            if lhm_fallback || openrgb_fallback {
                let (lr, or) = wait_for_backends(
                    installed_lhm_exe.is_some() && !lhm_ready,
                    openrgb_start.is_some() && !openrgb_ready,
                    Duration::from_secs(15),
                );
                lhm_ready |= lr;
                openrgb_ready |= or;
            }
        }

        if installed_lhm_exe.is_some() && !lhm_ready {
            if target_is_standard_user {
                bail!(
                    "The Windows account \"{}\" is a standard (non-administrator) account, so sign-in tasks cannot automatically elevate LibreHardwareMonitor at login. Sign in with an administrator account (or grant administrator rights) to use automatic sensors and fan control.",
                    opts.user
                );
            }
            let running = processes_running(&[LHM_EXE], Some(&opts.backend_dir));
            if running {
                let note = format!(
                    "LibreHardwareMonitor is running but its web server was not ready yet ({}). Airglow will keep retrying.",
                    LHM_URL
                );
                log.warn(&note);
                warnings.push(note);
            } else if reboot_required {
                let note = "LibreHardwareMonitor could not start yet because Windows needs a restart to finish updating the PawnIO driver."
                    .to_string();
                log.warn(&note);
                warnings.push(note);
            } else {
                bail!(
                    "LibreHardwareMonitor did not stay running. Check {} for details, then run setup again.",
                    log.path().display()
                );
            }
        }
        if let Some(_exe) = &openrgb_start
            && !openrgb_ready
        {
            let running = processes_running(&[OPENRGB_EXE], Some(&opts.backend_dir));
            let note = if running {
                format!(
                    "OpenRGB is running but its SDK server was not ready yet on 127.0.0.1:{OPENRGB_PORT}. Airglow will keep retrying."
                )
            } else {
                format!(
                    "OpenRGB did not start. Airglow can still use direct USB lighting and sensors; re-run setup or check {}.",
                    log.path().display()
                )
            };
            log.warn(&note);
            warnings.push(note);
        }
    } else {
        warnings.push("Dry run: no driver, tasks or processes were changed.".to_string());
    }

    // Verification succeeded: commit the install and only now turn off competing
    // start-with-Windows entries so a failed install always leaves the user's setup untouched.
    rollback.committed = true;

    let mut newly_disabled = Vec::new();
    if opts.no_stop_existing {
        log.info("Leaving other LibreHardwareMonitor/OpenRGB start-with-Windows entries alone (--no-stop-existing).");
    } else {
        let programs = autostart::programs_for(tasks.sensors.is_some(), tasks.openrgb.is_some());
        let user_sid = resolve_user_sid(&opts.user);
        if user_sid.is_none() {
            log.warn(format!(
                "Could not resolve {} to a SID; only machine-wide start-with-Windows entries are checked.",
                opts.user
            ));
        }
        for entry in autostart::scan(&programs, &opts.backend_dir, user_sid.as_deref(), log) {
            if opts.dry_run {
                log.info(format!(
                    "Dry run: would turn off {:?} \"{}\" ({}), which starts another copy of {}.",
                    entry.kind, entry.name, entry.command, entry.program
                ));
                continue;
            }
            match autostart::disable(&entry) {
                Ok(done) => {
                    let note = autostart::describe_disabled(&done);
                    log.info(&note);
                    warnings.push(note);
                    newly_disabled.push(done);
                }
                Err(e) => {
                    let note = format!(
                        "Could not turn off \"{}\", which starts another copy of {}: {e:#}. Both copies may start at sign-in.",
                        entry.name.trim_start_matches('\\'),
                        entry.program
                    );
                    log.warn(&note);
                    warnings.push(note);
                }
            }
        }
    }
    if !newly_disabled.is_empty() {
        manifest.disabled_autostarts = autostart::merge(&previous_disabled, newly_disabled);
        manifest
            .save(&manifest_path)
            .with_context(|| format!("write {}", manifest_path.display()))?;
    }

    let mut message = if opts.dry_run {
        format!(
            "Dry run complete: bundled payloads verified and extracted to {}.",
            opts.backend_dir.display()
        )
    } else {
        let mut text = String::from("Airglow full install finished.");
        if installed_lhm_exe.is_some() {
            text.push_str(if lhm_ready {
                " Sensors and fan control are running."
            } else {
                " LibreHardwareMonitor is installed and starting."
            });
        }
        if installed_openrgb_exe.is_some() {
            text.push_str(match openrgb_runtime {
                OpenRgbRuntime::Missing => {
                    " OpenRGB is installed but stays off until the Visual C++ runtime is installed."
                }
                OpenRgbRuntime::PendingReboot => " OpenRGB starts after Windows restarts.",
                OpenRgbRuntime::Ready if openrgb_ready => " OpenRGB is running.",
                OpenRgbRuntime::Ready => " OpenRGB is installed and starting.",
            });
        }
        text
    };
    if pawnio_uninstall_reboot {
        message.push_str(&format!(
            " Restart Windows to finish removing the previous PawnIO driver, then run Repair full install to install PawnIO {}.",
            pawnio_pin.version
        ));
    } else if reboot_required {
        message.push_str(" Restart Windows to finish activating PawnIO.");
    } else if vc_reboot {
        message.push_str(" Restart Windows to finish installing the Visual C++ runtime.");
    }
    let any_reboot = reboot_required || vc_reboot;
    let exit_code = if any_reboot { 3010 } else { 0 };
    let mut result = SetupResult::ok(message, exit_code);
    result.reboot_required = any_reboot;
    result.warnings = warnings;
    result.backend_dir = Some(opts.backend_dir.display().to_string());
    Ok(InstallOutcome { result, manifest })
}

/// Removes sign-in tasks, stops the managed backends and deletes the backend folder.
/// The PawnIO driver is left installed unless `remove_pawnio` is set, because other
/// hardware tools may rely on it.
pub fn uninstall_backend(opts: &UninstallOptions, log: &Log) -> Result<SetupResult> {
    validate_uninstall_backend_dir(&opts.backend_dir)?;
    let mut warnings = Vec::new();
    // Read the list of turned-off autostart entries before the backend folder (and the
    // manifest in it) is deleted.
    let to_restore = match BackendManifest::load(&backend_manifest_path(&opts.backend_dir)) {
        Ok(Some(manifest)) => manifest.disabled_autostarts,
        Ok(None) => Vec::new(),
        Err(e) => {
            let note = format!(
                "Could not read the backend manifest, so start-with-Windows entries setup turned off can't be turned back on automatically: {e:#}"
            );
            log.warn(&note);
            warnings.push(note);
            Vec::new()
        }
    };
    for task in [LHM_TASK_NAME, OPENRGB_TASK_NAME] {
        stop_task(task);
        if let Err(e) = delete_task(task) {
            let note = format!("Could not remove task \"{task}\": {e}");
            log.warn(&note);
            warnings.push(note);
        }
    }
    kill_processes(&[LHM_EXE, OPENRGB_EXE], Some(&opts.backend_dir), log);
    let mut restored = Vec::new();
    for entry in &to_restore {
        match autostart::restore(entry, log) {
            Ok(true) => restored.push(entry.name.trim_start_matches('\\').to_string()),
            Ok(false) => {}
            Err(e) => {
                let note = format!(
                    "Could not turn \"{}\" ({}) back on: {e:#}. Turn it on in Task Manager > Startup apps or Task Scheduler.",
                    entry.name.trim_start_matches('\\'),
                    entry.program
                );
                log.warn(&note);
                warnings.push(note);
            }
        }
    }
    if opts.backend_dir.exists() {
        remove_dir_all_retry(&opts.backend_dir, 10)
            .with_context(|| format!("remove {}", opts.backend_dir.display()))?;
        log.info(format!(
            "Removed backend folder {}",
            opts.backend_dir.display()
        ));
    } else {
        log.info(format!(
            "Backend folder {} was already absent.",
            opts.backend_dir.display()
        ));
    }
    // Clean up an empty `%ProgramFiles%\Airglow` parent directory so uninstall leaves no orphan folder.
    if let Some(parent) = opts.backend_dir.parent()
        && parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("Airglow"))
        && std::fs::remove_dir(parent).is_ok()
    {
        log.info(format!("Removed empty parent folder {}", parent.display()));
    }

    let mut text = String::from("Airglow's managed sensors and lighting backends were removed.");
    if !restored.is_empty() {
        text.push_str(&format!(
            " Turned these start-with-Windows entries back on: {}.",
            restored.join(", ")
        ));
    }
    let mut reboot_required = false;
    if opts.remove_pawnio {
        match crate::pawnio::uninstall(opts.payload_dir.as_deref(), log) {
            Ok(needs_reboot) => {
                reboot_required = needs_reboot;
                if needs_reboot {
                    text.push_str(" Restart Windows to finish uninstalling PawnIO.");
                } else {
                    text.push_str(" The PawnIO driver was uninstalled.");
                }
            }
            Err(e) => {
                let note = format!("PawnIO could not be uninstalled: {e}");
                log.warn(&note);
                warnings.push(note);
            }
        }
    } else {
        text.push_str(
            " The PawnIO driver was left installed because other hardware tools can share it.",
        );
    }
    let exit_code = if reboot_required { 3010 } else { 0 };
    let mut result = SetupResult::ok(text, exit_code);
    result.reboot_required = reboot_required;
    result.warnings = warnings;
    result.backend_dir = Some(opts.backend_dir.display().to_string());
    Ok(result)
}

/// Stops Airglow processes under `app_dir`. Used by the installer before replacing files.
pub fn stop_app(app_dir: &Path, log: &Log) -> SetupResult {
    let killed = kill_processes(&["Airglow.exe"], Some(app_dir), log);
    let message = if killed.is_empty() {
        "Airglow was not running.".to_string()
    } else {
        format!("Stopped {}.", killed.join(", "))
    };
    let mut result = SetupResult::ok(message, 0);
    result.backend_dir = Some(app_dir.display().to_string());
    result
}

/// Builds a non-elevated diagnostic snapshot for the backend.
pub fn backend_status(backend_dir: &Path, log: &Log) -> SetupStatus {
    let manifest = BackendManifest::load(&backend_manifest_path(backend_dir)).unwrap_or_else(|e| {
        log.warn(format!("Could not read backend manifest: {e}"));
        None
    });
    let lhm_path = lhm_dir(backend_dir).join(LHM_EXE);
    let openrgb_path = openrgb_dir(backend_dir).join(OPENRGB_EXE);
    let pawnio = crate::pawnio::detect();
    let lhm_running = processes_running(&[LHM_EXE], Some(backend_dir));
    let openrgb_running = processes_running(&[OPENRGB_EXE], Some(backend_dir));
    let lhm_ready = http_ready(
        "127.0.0.1",
        LHM_PORT,
        "/data.json",
        Duration::from_millis(700),
    );
    let openrgb_ready = tcp_ready("127.0.0.1", OPENRGB_PORT, Duration::from_millis(700));
    SetupStatus {
        schema: crate::result::RESULT_SCHEMA,
        backend_dir: backend_dir.display().to_string(),
        backend_installed: manifest.is_some() || lhm_path.is_file() || openrgb_path.is_file(),
        helper_version: VERSION.to_string(),
        elevated: is_elevated(),
        lhm: ComponentStatus {
            installed: lhm_path.is_file(),
            version: manifest
                .as_ref()
                .and_then(|m| m.components.lhm.as_ref())
                .map(|c| c.version.clone()),
            path: lhm_path.is_file().then(|| lhm_path.display().to_string()),
            running: lhm_running,
            ready: lhm_ready,
        },
        openrgb: ComponentStatus {
            installed: openrgb_path.is_file(),
            version: manifest
                .as_ref()
                .and_then(|m| m.components.openrgb.as_ref())
                .map(|c| c.version.clone()),
            path: openrgb_path
                .is_file()
                .then(|| openrgb_path.display().to_string()),
            running: openrgb_running,
            ready: openrgb_ready,
        },
        pawnio: ComponentStatus {
            installed: pawnio.is_some(),
            version: pawnio.as_ref().and_then(|p| p.version_string.clone()),
            path: pawnio.as_ref().map(|p| p.marker_path.display().to_string()),
            running: pawnio.as_ref().is_some_and(|p| p.service_present),
            ready: pawnio
                .as_ref()
                .is_some_and(|p| p.service_present && p.marker_path.is_file()),
        },
        tasks: TaskStatus {
            sensors: task_exists(LHM_TASK_NAME),
            openrgb: task_exists(OPENRGB_TASK_NAME),
        },
        manifest,
    }
}

/// Local helper for callers that only need a default backend folder.
pub fn default_backend() -> PathBuf {
    default_backend_dir()
}

/// Returns true when a user-facing helper executable is present next to Airglow.
pub fn helper_in_app_dir(app_dir: &Path) -> bool {
    app_dir.join(crate::SETUP_EXE_NAME).is_file()
}

/// Waits briefly and reports whether a known process image is running anywhere.
pub fn any_process_named(exe_name: &str) -> bool {
    process_snapshot()
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(exe_name))
}

/// Runs the bundled PawnIO installer for an explicit repair request. Kept public for
/// the release/verification tooling; the normal install path calls `pawnio::ensure_from_verified`.
pub fn install_pawnio(payload_dir: &Path, log: &Log) -> Result<bool> {
    let pin = lock_for(PayloadKind::PawnIo);
    let (_preexisting, _installed_now, reboot) =
        crate::pawnio::ensure(payload_dir, &pin.version, log)?;
    Ok(reboot)
}

/// Best-effort helper used by tests: returns true when a task command runs without
/// relying on a registered task.
pub fn direct_launch_for_tests(exe: &Path, args: &[&str], dir: &Path) -> Result<()> {
    spawn_direct(exe, args, dir)
}

/// Reports whether a stale managed process is still alive after a bounded wait.
pub fn wait_for_no_process(names: &[&str], path_prefix: Option<&Path>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !processes_running(names, path_prefix) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    !processes_running(names, path_prefix)
}

/// Used by status/repair diagnostics to avoid an unused import warning for `run_hidden`.
#[allow(dead_code)]
pub(crate) fn _probe_schtasks() -> bool {
    run_hidden(schtasks_exe(), ["/?"]).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swap_directory_atomic_replaces_and_rolls_back_on_failure() {
        let root = std::env::temp_dir().join(format!(
            "airglow_swap_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let target = root.join("LibreHardwareMonitor");
        let source = root.join(".staging");
        let backup = root.join(".backup");

        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("ver.txt"), b"old").unwrap();
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("ver.txt"), b"new").unwrap();

        swap_directory_atomic(&source, &target, &backup).unwrap();
        assert_eq!(std::fs::read(target.join("ver.txt")).unwrap(), b"new");
        assert!(!backup.exists());

        // Missing source triggers rollback restoring `target`.
        let missing = root.join(".does-not-exist");
        assert!(swap_directory_atomic(&missing, &target, &backup).is_err());
        assert_eq!(std::fs::read(target.join("ver.txt")).unwrap(), b"new");
        assert!(!backup.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn uninstall_rejects_non_program_files_backend_dir() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_uninstall_guard_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sentinel = dir.join("keep.txt");
        std::fs::write(&sentinel, b"must remain").unwrap();

        let log = Log::new(dir.join("test.log"));
        let opts = UninstallOptions {
            backend_dir: dir.clone(),
            payload_dir: None,
            remove_pawnio: false,
        };
        let err = uninstall_backend(&opts, &log).unwrap_err().to_string();
        assert!(err.contains("outside"), "{err}");
        assert!(sentinel.is_file());

        drop(log);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_components_preserves_omitted_component_when_on_disk() {
        let root = std::env::temp_dir().join(format!(
            "airglow_partial_comp_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let exe = root.join(OPENRGB_DIR_NAME).join(OPENRGB_EXE);
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"exe").unwrap();

        let comp = InstalledComponent {
            version: "1.1".to_string(),
            path: exe.display().to_string(),
            sha256: "abc".to_string(),
        };

        // Omitted + present on disk + in old manifest => preserved
        let kept =
            resolve_preserved_component(false, Some(&comp), Some(OPENRGB_TASK_NAME), &exe).unwrap();
        assert_eq!(kept.component, comp);
        assert_eq!(kept.task_name.as_deref(), Some(OPENRGB_TASK_NAME));

        // Selected => not preserved (being replaced)
        assert!(resolve_preserved_component(true, Some(&comp), Some(OPENRGB_TASK_NAME), &exe).is_none());

        // Missing on disk => not preserved
        std::fs::remove_file(&exe).unwrap();
        assert!(
            resolve_preserved_component(false, Some(&comp), Some(OPENRGB_TASK_NAME), &exe)
                .is_none()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rollback_manifest_file_restores_or_removes() {
        let root = std::env::temp_dir().join(format!(
            "airglow_rollback_manifest_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let manifest_path = root.join("backend.json");

        std::fs::write(&manifest_path, b"new").unwrap();
        rollback_manifest_file(&manifest_path, Some(b"old"));
        assert_eq!(std::fs::read(&manifest_path).unwrap(), b"old");

        rollback_manifest_file(&manifest_path, None);
        assert!(!manifest_path.exists());

        let _ = std::fs::remove_dir_all(&root);
    }
}
