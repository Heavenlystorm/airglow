//! Install, uninstall, stop and status operations for the managed backend.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::args::Components;
use crate::autostart;
use crate::config_xml::{decode_config_bytes, fresh_lhm_config, merge_existing_lhm_config};
use crate::log::Log;
use crate::manifest::{
    BackendManifest, InstalledComponent, InstalledComponents, InstalledPawnio, InstalledTasks,
};
use crate::openrgb::{probe, seed_managed_profile, server};
use crate::paths::{
    backend_manifest_path, current_exe_dir, default_backend_dir, validate_elevated_backend_dir,
    validate_uninstall_backend_dir,
};
use crate::payload::{PayloadKind, copy_payload_verified, lock_for};
use crate::result::{ComponentStatus, SetupResult, SetupStatus, TaskStatus, now_unix};
use crate::tasks::{
    TaskQueryState, TaskSpec, delete_task, install_task_in_dir, run_task, stop_task,
    task_query_state,
};
use crate::vcredist;
use crate::win::{
    LhmStatus, account_is_local_admin, http_ready, is_elevated, kill_processes, process_snapshot,
    processes_running, random_hex, read_hklm_dword, resolve_user_sid, run_hidden, schtasks_exe,
    wait_for_backend_pair,
};
use crate::zip_extract::{extract_zip, find_file, remove_dir_all_retry, rename_retry};
use crate::{
    LHM_CONFIG_FILE, LHM_DIR_NAME, LHM_EXE, LHM_PORT, LHM_TASK_NAME, LHM_URL, OPENRGB_DIR_NAME,
    OPENRGB_EXE, OPENRGB_PORT, OPENRGB_TASK_NAME, VERSION,
};

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub backend_dir: PathBuf,
    pub payload_dir: PathBuf,
    pub app_dir: Option<PathBuf>,
    pub user: String,
    /// Optional pre-elevation SID (`S-1-5-21-...`) captured before UAC, reliable for
    /// Entra ID / AzureAD / Microsoft Accounts and non-ASCII usernames.
    pub user_sid: Option<String>,
    pub components: Components,
    pub dry_run: bool,
    pub no_stop_existing: bool,
    pub force_vcredist: bool,
    pub target_standard_user: bool,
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

#[derive(Debug, Clone)]
struct DirSwapRecord {
    target: PathBuf,
    backup: Option<PathBuf>,
}

fn should_delete_omitted_task(has_preserved: bool, exe_exists: bool, task_present: bool) -> bool {
    !has_preserved && !(exe_exists && task_present)
}

fn find_xml_encoding_attr(prolog: &str) -> Option<(usize, usize)> {
    let lower = prolog.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find("encoding") {
        let start = search_from + rel;
        let preceded_by_ws = start > 0 && prolog.as_bytes()[start - 1].is_ascii_whitespace();
        let after_kw = start + "encoding".len();
        search_from = after_kw;
        if !preceded_by_ws {
            continue;
        }
        let Some(after_eq) = prolog[after_kw..].trim_start().strip_prefix('=') else {
            continue;
        };
        let mut chars = after_eq.trim_start().chars();
        let Some(quote @ ('"' | '\'')) = chars.next() else {
            continue;
        };
        let value_rest = chars.as_str();
        let Some(close_rel) = value_rest.find(quote) else {
            continue;
        };
        let attr_end = prolog.len() - value_rest.len() + close_rel + 1;
        return Some((start, attr_end - start));
    }
    None
}

fn normalize_task_xml_utf16le(raw: &[u8]) -> Vec<u8> {
    if raw.starts_with(&[0xFF, 0xFE]) {
        return raw.to_vec();
    }
    if raw.len() >= 2 && raw[0] == b'<' && raw[1] == 0 {
        let mut out = Vec::with_capacity(2 + raw.len());
        out.extend_from_slice(&[0xFF, 0xFE]);
        out.extend_from_slice(raw);
        return out;
    }
    let raw = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let mut text = String::from_utf8_lossy(raw).into_owned();
    if text.starts_with("<?xml")
        && let Some(end) = text.find("?>")
        && let Some((start, len)) = find_xml_encoding_attr(&text[..end])
    {
        text.replace_range(start..start + len, "encoding=\"UTF-16\"");
    }
    let mut out = Vec::with_capacity(2 + text.len() * 2);
    out.extend_from_slice(&[0xFF, 0xFE]);
    for unit in text.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn query_task_xml(name: &str) -> Option<Vec<u8>> {
    // Prefer the exact UTF-16LE task definition file from System32\Tasks when readable
    // (elevated) so non-ASCII characters are never transcoded through the console codepage.
    let task_file = crate::win::system_directory().join("Tasks").join(name);
    if let Ok(bytes) = std::fs::read(&task_file)
        && !bytes.is_empty()
    {
        return Some(normalize_task_xml_utf16le(&bytes));
    }
    let output = run_hidden(schtasks_exe(), ["/Query", "/TN", name, "/XML"]).ok()?;
    if output.status.success() && !output.stdout.is_empty() {
        Some(normalize_task_xml_utf16le(&output.stdout))
    } else {
        None
    }
}

/// A name or an old manifest alone does not establish ownership. Preserve the
/// original XML for rollback only when its sole action matches this backend.
#[derive(Debug, PartialEq, Eq)]
enum ExistingTask {
    Missing,
    Managed(Vec<u8>),
    Foreign,
    Unverified,
}

impl ExistingTask {
    fn normalized_command(bytes: &[u8]) -> Option<String> {
        let xml = autostart::decode_task_xml(bytes);
        let command = autostart::single_task_command(&xml)?;
        // Older XML exports may quote an executable containing spaces.
        let command = command
            .strip_prefix('"')
            .and_then(|raw| raw.strip_suffix('"'))
            .unwrap_or(&command);
        (!command.trim().is_empty()).then(|| crate::win::normalize_windows_path(command))
    }

    fn inspect(name: &str, backend: &Path, xml_bytes: Option<Vec<u8>>) -> Self {
        let Some(bytes) = xml_bytes else {
            return Self::Unverified;
        };
        let Some(command) = Self::normalized_command(&bytes) else {
            // An unreadable or multi-action definition may still reference
            // this backend. Never remove its files without a clear owner.
            return Self::Unverified;
        };
        let matches =
            |path: PathBuf| command == crate::win::normalize_windows_path(&path.to_string_lossy());
        let owned = match name {
            LHM_TASK_NAME => matches(lhm_dir(backend).join(LHM_EXE)),
            // Previous releases scheduled OpenRGB.exe directly.
            OPENRGB_TASK_NAME => [server::LAUNCHER, OPENRGB_EXE]
                .iter()
                .any(|exe| matches(openrgb_dir(backend).join(exe))),
            _ => false,
        };
        if owned {
            Self::Managed(bytes)
        } else {
            Self::Foreign
        }
    }

    fn lookup(name: &str, backend: &Path, dry_run: bool) -> Self {
        if dry_run || task_query_state(name) == TaskQueryState::Missing {
            Self::Missing
        } else {
            Self::inspect(name, backend, query_task_xml(name))
        }
    }

    fn reserved(&self) -> bool {
        matches!(self, Self::Foreign | Self::Unverified)
    }

    fn into_managed_xml(self) -> Option<Vec<u8>> {
        match self {
            Self::Managed(xml) => Some(xml),
            _ => None,
        }
    }

    fn check_sensor_install(&self, selected: bool) -> Result<()> {
        if selected && self.reserved() {
            bail!(
                "Setup could not verify ownership of the task \"{LHM_TASK_NAME}\". It was left unchanged. Check this task in Task Scheduler before retrying hardware setup."
            );
        }
        Ok(())
    }
}

/// Carry the old launcher's provenance across a sensors-only repair. Any
/// replacement or uncertainty leaves the receipt requirement in force.
fn record_openrgb_launcher(
    record: &mut BackendManifest,
    preserved: bool,
    previous: Option<&BackendManifest>,
    task_xml: Option<&[u8]>,
) {
    record.legacy_openrgb_helper_version = None;
    record.openrgb_session_required = record.components.openrgb.is_some();
    if !preserved {
        return;
    }
    let (Some(old), Some(xml)) = (previous, task_xml) else {
        return;
    };
    let Some(version) = old.legacy_openrgb_version() else {
        return;
    };
    let normalize = crate::win::normalize_windows_path;
    let dir = openrgb_dir(Path::new(&record.backend_dir));
    let launcher = dir.join(server::LAUNCHER);
    let exe = dir.join(OPENRGB_EXE);
    let Some(component) = &record.components.openrgb else {
        return;
    };
    if record.backend_dir.is_empty()
        || normalize(&record.backend_dir) != normalize(&old.backend_dir)
        || record.openrgb_endpoint != old.openrgb_endpoint
        || record.components.openrgb != old.components.openrgb
        || normalize(&component.path) != normalize(&exe.to_string_lossy())
        || record.tasks.openrgb != old.tasks.openrgb
        || ExistingTask::normalized_command(xml) != Some(normalize(&launcher.to_string_lossy()))
        || !launcher.is_file()
        || crate::win::has_any_reparse_point(&launcher)
    {
        return;
    }
    record.legacy_openrgb_helper_version = Some(version.to_owned());
    record.openrgb_session_required = false;
}

fn restore_task_xml(name: &str, xml_bytes: &[u8], staging_dir: &Path) -> Result<()> {
    let safe_name: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let path = staging_dir.join(format!(
        "airglow-restore-{}-{}-{safe_name}.xml",
        std::process::id(),
        random_hex(12)
    ));
    crate::win::write_atomic_no_reparse(&path, xml_bytes)
        .with_context(|| format!("write restore XML {}", path.display()))?;
    let path_str = path.to_string_lossy().into_owned();
    let result = run_hidden(
        schtasks_exe(),
        ["/Create", "/TN", name, "/XML", path_str.as_str(), "/F"],
    );
    let _ = std::fs::remove_file(&path);
    let output = result.with_context(|| format!("run schtasks /Create restoring \"{name}\""))?;
    if !output.status.success() {
        bail!(
            "schtasks /Create failed restoring \"{name}\": {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

fn restore_swapped_dir(record: DirSwapRecord, backend_dir: &Path, log: &Log) -> bool {
    match record.backup {
        Some(backup) => {
            if record.target.exists() {
                let failed = backend_dir.join(format!(
                    ".failed-{}-{}",
                    std::process::id(),
                    random_hex(6)
                ));
                if let Err(e) = rename_retry(&record.target, &failed, 6) {
                    log.warn(format!(
                        "Could not move failed {} aside during rollback (backup kept at {}): {e}",
                        record.target.display(),
                        backup.display()
                    ));
                    return false;
                }
                match rename_retry(&backup, &record.target, 6) {
                    Ok(()) => {
                        let _ = remove_dir_all_retry(&failed, 4);
                        true
                    }
                    Err(e) => {
                        let _ = rename_retry(&failed, &record.target, 4);
                        log.warn(format!(
                            "Could not restore previous {} during rollback (backup kept at {}): {e}",
                            record.target.display(),
                            backup.display()
                        ));
                        false
                    }
                }
            } else {
                match rename_retry(&backup, &record.target, 6) {
                    Ok(()) => true,
                    Err(e) => {
                        log.warn(format!(
                            "Could not restore previous {} during rollback (backup kept at {}): {e}",
                            record.target.display(),
                            backup.display()
                        ));
                        false
                    }
                }
            }
        }
        None => {
            if record.target.exists()
                && let Err(e) = remove_dir_all_retry(&record.target, 6)
            {
                log.warn(format!(
                    "Could not remove newly extracted {} during rollback: {e}",
                    record.target.display()
                ));
                return false;
            }
            true
        }
    }
}

fn rollback_manifest_file(manifest_path: &Path, old_manifest_raw: Option<&[u8]>) {
    match old_manifest_raw {
        Some(bytes) => {
            let _ = crate::win::write_atomic_no_reparse(manifest_path, bytes);
        }
        None => {
            let _ = std::fs::remove_file(manifest_path);
        }
    }
}

/// Reverts swapped/fresh component directories, Task Scheduler entries, processes, and
/// `backend.json` if an installation fails before Step 6 verification succeeds.
struct InstallRollbackGuard<'a> {
    backend_dir: &'a Path,
    staging_root: &'a Path,
    manifest_path: &'a Path,
    log: &'a Log,
    old_manifest_raw: Option<Vec<u8>>,
    manifest_written: bool,
    had_lhm_task: bool,
    had_openrgb_task: bool,
    prev_lhm_task_xml: Option<Vec<u8>>,
    prev_openrgb_task_xml: Option<Vec<u8>>,
    touched_lhm_task: bool,
    touched_openrgb_task: bool,
    started_lhm: bool,
    started_openrgb: bool,
    stopped_lhm: bool,
    stopped_openrgb: bool,
    pawnio_uninstall_reboot: bool,
    swapped_dirs: Vec<DirSwapRecord>,
    committed: bool,
}

impl InstallRollbackGuard<'_> {
    fn cleanup_backups(&mut self) {
        for record in self.swapped_dirs.drain(..) {
            if let Some(backup) = record.backup {
                let _ = remove_dir_all_retry(&backup, 4);
            }
        }
    }

    fn commit(&mut self) {
        self.committed = true;
        self.cleanup_backups();
    }
}

impl Drop for InstallRollbackGuard<'_> {
    fn drop(&mut self) {
        if self.committed {
            self.cleanup_backups();
            return;
        }
        let mut stop_names = Vec::new();
        let lhm_swapped = self
            .swapped_dirs
            .iter()
            .any(|r| r.target == lhm_dir(self.backend_dir));
        let openrgb_swapped = self
            .swapped_dirs
            .iter()
            .any(|r| r.target == openrgb_dir(self.backend_dir));
        if self.touched_lhm_task || self.started_lhm || lhm_swapped {
            if self.had_lhm_task || self.touched_lhm_task {
                stop_task(LHM_TASK_NAME);
            }
            stop_names.push(LHM_EXE);
            if self.had_lhm_task {
                self.stopped_lhm = true;
            }
        }
        if self.touched_openrgb_task || self.started_openrgb || openrgb_swapped {
            if self.had_openrgb_task || self.touched_openrgb_task {
                stop_task(OPENRGB_TASK_NAME);
            }
            stop_names.push(OPENRGB_EXE);
            stop_names.push(server::LAUNCHER);
            if self.had_openrgb_task {
                self.stopped_openrgb = true;
            }
        }
        if !stop_names.is_empty() {
            kill_processes(&stop_names, Some(self.backend_dir), self.log);
        }
        let mut lhm_dir_ok = true;
        let mut openrgb_dir_ok = true;
        let lhm_target = lhm_dir(self.backend_dir);
        let openrgb_target = openrgb_dir(self.backend_dir);
        for record in self.swapped_dirs.drain(..).rev() {
            let is_lhm = record.target == lhm_target;
            let is_openrgb = record.target == openrgb_target;
            let ok = restore_swapped_dir(record, self.backend_dir, self.log);
            if is_lhm {
                lhm_dir_ok = ok;
            }
            if is_openrgb {
                openrgb_dir_ok = ok;
            }
        }
        let mut lhm_task_restored = false;
        if self.touched_lhm_task {
            if let Some(xml) = &self.prev_lhm_task_xml {
                match restore_task_xml(LHM_TASK_NAME, xml, self.staging_root) {
                    Ok(()) => lhm_task_restored = true,
                    Err(e) => self.log.warn(format!(
                        "Could not restore previous task \"{LHM_TASK_NAME}\" during rollback: {e:#}"
                    )),
                }
            } else if !self.had_lhm_task {
                let _ = delete_task(LHM_TASK_NAME);
            } else {
                self.log.warn(format!(
                    "Previous task \"{LHM_TASK_NAME}\" had no XML snapshot; leaving it as-is."
                ));
            }
        }
        let mut openrgb_task_restored = false;
        if self.touched_openrgb_task {
            if let Some(xml) = &self.prev_openrgb_task_xml {
                match restore_task_xml(OPENRGB_TASK_NAME, xml, self.staging_root) {
                    Ok(()) => openrgb_task_restored = true,
                    Err(e) => self.log.warn(format!(
                        "Could not restore previous task \"{OPENRGB_TASK_NAME}\" during rollback: {e:#}"
                    )),
                }
            } else if !self.had_openrgb_task {
                let _ = delete_task(OPENRGB_TASK_NAME);
            } else {
                self.log.warn(format!(
                    "Previous task \"{OPENRGB_TASK_NAME}\" had no XML snapshot; leaving it as-is."
                ));
            }
        }
        if self.manifest_written {
            rollback_manifest_file(self.manifest_path, self.old_manifest_raw.as_deref());
        }
        if should_restart_task_after_rollback(
            self.pawnio_uninstall_reboot,
            lhm_dir_ok,
            self.had_lhm_task,
            self.stopped_lhm,
            self.touched_lhm_task,
            lhm_task_restored,
        ) && let Err(e) = run_task(LHM_TASK_NAME)
        {
            self.log.warn(format!(
                "Could not restart \"{LHM_TASK_NAME}\" after rollback: {e:#}"
            ));
        }
        if should_restart_task_after_rollback(
            self.pawnio_uninstall_reboot,
            openrgb_dir_ok,
            self.had_openrgb_task,
            self.stopped_openrgb,
            self.touched_openrgb_task,
            openrgb_task_restored,
        ) && let Err(e) = run_task(OPENRGB_TASK_NAME)
        {
            self.log.warn(format!(
                "Could not restart \"{OPENRGB_TASK_NAME}\" after rollback: {e:#}"
            ));
        }
    }
}

fn should_restart_task_after_rollback(
    pawnio_uninstall_reboot: bool,
    dir_ok: bool,
    had_task: bool,
    stopped_task: bool,
    touched_task: bool,
    task_restored: bool,
) -> bool {
    !pawnio_uninstall_reboot
        && dir_ok
        && had_task
        && ((stopped_task && !touched_task) || task_restored)
}

fn lhm_dir(backend_dir: &Path) -> PathBuf {
    backend_dir.join(LHM_DIR_NAME)
}

fn openrgb_dir(backend_dir: &Path) -> PathBuf {
    backend_dir.join(OPENRGB_DIR_NAME)
}

fn competing_startup_programs(
    no_stop_existing: bool,
    sensor_task: Option<&str>,
    sensor_status: LhmStatus,
) -> Vec<&'static str> {
    let confirmed = sensor_task == Some(LHM_TASK_NAME) && sensor_status == LhmStatus::Ready;
    autostart::programs_for(!no_stop_existing && confirmed, false)
}

fn endpoint_note(endpoint: probe::Endpoint) -> Option<String> {
    match endpoint {
        probe::Endpoint::Offline => None,
        probe::Endpoint::Ready(count) => Some(format!(
            "Your OpenRGB server reported {count} controllers. Its settings and startup entries were left in place. To switch to the included server, close yours and run Repair full install."
        )),
        probe::Endpoint::Occupied => Some(
            "Port 6742 is in use but did not answer the OpenRGB SDK check. The included server was left off. Free the port and run Repair full install.".into(),
        ),
    }
}

/// A pre-upgrade helper may have disabled the very copy the user now runs.
/// A saved record is history, not proof the entry is still disabled or safe
/// to re-enable. Keep the existing uninstall records and let the user choose.
fn previous_openrgb_startup_note(
    endpoint: probe::Endpoint,
    previous: &[crate::DisabledAutostart],
    task_user: &str,
) -> Option<&'static str> {
    endpoint.count()?;
    previous
        .iter()
        .any(|entry| {
            entry.program.eq_ignore_ascii_case("OpenRGB")
                && entry
                    .user_sid
                    .as_deref()
                    .is_none_or(|sid| sid.eq_ignore_ascii_case(task_user))
        })
        .then_some(
            "An earlier Airglow install disabled an OpenRGB startup entry. To keep using your server after sign-in, check your preferred entry in Task Manager > Startup apps or Task Scheduler and enable it if needed.",
        )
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
/// `backup` first and renaming `source_dir -> target` with retries, rolling back on error.
/// Returns `Some(backup)` when a previous `target` was preserved so the caller can keep it
/// until commit (never destructively deletes `target` if backing it up fails).
fn swap_directory_atomic(
    source_dir: &Path,
    target: &Path,
    backup: &Path,
) -> Result<Option<PathBuf>> {
    let mut moved_to_backup = false;
    if target.exists() {
        let _ = remove_dir_all_retry(backup, 2);
        rename_retry(target, backup, 6)
            .with_context(|| format!("back up {} before replacing", target.display()))?;
        moved_to_backup = true;
    }
    if let Err(e) = rename_retry(source_dir, target, 8) {
        if moved_to_backup {
            let _ = rename_retry(backup, target, 4);
        }
        return Err(e.context(format!("move into {}", target.display())));
    }
    Ok(moved_to_backup.then(|| backup.to_path_buf()))
}

fn read_lhm_settings(path: &Path) -> Result<Option<Vec<u8>>> {
    crate::win::reject_reparse_points_for_write(path)?;
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => bail!("Could not read {}. The existing settings were left intact. {e}", path.display()),
    }
}

/// Prepare the replacement before moving the old directory. A failed read,
/// merge backup or verification must leave the original settings in place.
fn stage_lhm_settings(current: &Path, staged: &Path) -> Result<Option<String>> {
    let backup_name = format!("{LHM_CONFIG_FILE}.bak");
    let backup_path = current.join(&backup_name);
    let mut backup = read_lhm_settings(&backup_path)?;
    let mut warning = None;
    let mut config = match read_lhm_settings(&current.join(LHM_CONFIG_FILE))? {
        None => fresh_lhm_config(LHM_PORT),
        Some(raw) => match decode_config_bytes(&raw)
            .ok()
            .and_then(|text| merge_existing_lhm_config(&text, LHM_PORT))
        {
            Some(merged) => merged,
            None => {
                if backup.as_ref().is_some_and(|prior| prior != &raw) {
                    bail!(
                        "Could not read {LHM_CONFIG_FILE}. Move the earlier backup {} to a safe location before retrying. Both files were left intact.",
                        backup_path.display()
                    );
                }
                backup = Some(raw);
                warning = Some(format!(
                    "The damaged {LHM_CONFIG_FILE} was backed up to {}. Check your settings and authentication in LibreHardwareMonitor before using the fresh configuration.",
                    backup_path.display()
                ));
                fresh_lhm_config(LHM_PORT)
            }
        },
    };
    if let Some(raw) = backup {
        let dest = staged.join(&backup_name);
        std::fs::write(&dest, &raw)
            .with_context(|| format!("Could not preserve {backup_name}. Original files left intact."))?;
        if std::fs::read(&dest).as_deref().ok() != Some(raw.as_slice()) {
            bail!("Could not verify {backup_name}. Original files left intact.");
        }
    }

    // The merged document is written as UTF-8 even for a UTF-16 input file.
    if config.starts_with("<?xml")
        && let Some(end) = config.find("?>")
        && let Some((start, len)) = find_xml_encoding_attr(&config[..end])
    {
        config.replace_range(start..start + len, "encoding=\"utf-8\"");
    }
    std::fs::write(staged.join(LHM_CONFIG_FILE), config)
        .with_context(|| format!("Could not write {LHM_CONFIG_FILE}. Original files left intact."))?;
    Ok(warning)
}

fn extract_lhm(
    zip: &Path,
    backend_dir: &Path,
    swapped_dirs: &mut Vec<DirSwapRecord>,
    warnings: &mut Vec<String>,
    log: &Log,
) -> Result<PathBuf> {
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
    let warning = stage_lhm_settings(&target, &source_dir)?;
    let backup_opt = swap_directory_atomic(&source_dir, &target, &backup)?;
    swapped_dirs.push(DirSwapRecord {
        target: target.clone(),
        backup: backup_opt,
    });
    let exe = target.join(LHM_EXE);
    if !exe.is_file() {
        bail!(
            "{} is missing after extraction; Windows Defender or antivirus software may have quarantined it, or the helper pack may be corrupted.",
            exe.display()
        );
    }
    if let Some(note) = warning {
        log.warn(&note);
        warnings.push(note);
    }
    log.info(format!(
        "Installed LibreHardwareMonitor {} to {}",
        lock_for(PayloadKind::Lhm).version,
        target.display()
    ));
    Ok(exe)
}

fn extract_openrgb(
    zip: &Path,
    backend_dir: &Path,
    swapped_dirs: &mut Vec<DirSwapRecord>,
    log: &Log,
) -> Result<PathBuf> {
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
    #[cfg(windows)]
    {
        use std::io::Write;
        // Stage the embedded launcher before the directory swap. A repair or
        // rollback replaces both binaries together. No user-supplied path.
        let launcher = source_dir.join(server::LAUNCHER);
        let mut file = crate::win::open_file_no_reparse(&launcher, true, false)?;
        file.write_all(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/AirglowOpenRGB.exe"
        )))?;
        file.sync_all()?;
    }
    let target = openrgb_dir(backend_dir);
    let backup_opt = swap_directory_atomic(&source_dir, &target, &backup)?;
    swapped_dirs.push(DirSwapRecord {
        target: target.clone(),
        backup: backup_opt,
    });
    let exe = target.join(OPENRGB_EXE);
    if !exe.is_file() {
        bail!(
            "{} is missing after extraction; Windows Defender or antivirus software may have quarantined it, or the helper pack may be corrupted.",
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
        command: exe.with_file_name(server::LAUNCHER),
        arguments: String::new(),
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
    if outcome.ran_ok && outcome.reboot_required {
        let note = "Restart Windows to finish installing the Visual C++ runtime that OpenRGB needs. OpenRGB starts at the next sign-in.".to_string();
        log.warn(&note);
        warnings.push(note);
        return OpenRgbRuntime::PendingReboot;
    }
    if !outcome.ran_ok && outcome.reboot_required {
        let code_note = outcome
            .exit_code
            .map(|c| format!(" (exit code {c})"))
            .unwrap_or_default();
        let note = format!(
            "A pending Windows restart blocked the Microsoft Visual C++ runtime installer{code_note}. Restart Windows, then open Airglow and choose Finish setup."
        );
        log.warn(&note);
        warnings.push(note);
        return OpenRgbRuntime::Missing;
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

/// A completed install that needs Windows to activate files is different from
/// an interrupted prerequisite install that still needs a second setup pass.
fn resume_message(
    pawnio_removal_pending: bool,
    vc_reboot: bool,
    runtime: OpenRgbRuntime,
) -> Option<&'static str> {
    match (
        pawnio_removal_pending,
        vc_reboot && runtime == OpenRgbRuntime::Missing,
    ) {
        (true, true) => Some(
            "PawnIO and the Visual C++ runtime still need to be installed. Restart Windows, then open Airglow and choose Finish setup.",
        ),
        (true, false) => Some(
            "Windows needs to finish removing the previous PawnIO driver. Restart Windows, then open Airglow and choose Finish setup.",
        ),
        (false, true) => Some(
            "The Visual C++ runtime for OpenRGB still needs to be installed. Restart Windows, then open Airglow and choose Finish setup.",
        ),
        (false, false) => None,
    }
}

const DOTNET_NDP_V4_FULL_SUBKEY: &str = r"SOFTWARE\Microsoft\NET Framework Setup\NDP\v4\Full";
/// Minimum `.NET Framework 4.7.2` release DWORD required by LibreHardwareMonitor 0.9.6.
const DOTNET_472_MIN_RELEASE: u32 = 461_808;

/// Returns `true` when the `.NET Framework 4.x` registry `Release` DWORD meets 4.7.2+.
pub fn dotnet_472_release_ok(release: Option<u32>) -> bool {
    release.is_some_and(|r| r >= DOTNET_472_MIN_RELEASE)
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
        if opts.components.lhm {
            let release = read_hklm_dword(DOTNET_NDP_V4_FULL_SUBKEY, "Release", false);
            if !dotnet_472_release_ok(release) {
                bail!(
                    "Microsoft .NET Framework 4.7.2 or newer is required for LibreHardwareMonitor sensors and fan control (detected registry Release: {:?}). Install Windows updates or the .NET Framework 4.8 Runtime, then run Airglow setup again.",
                    release
                );
            }
        }
    }
    let mut warnings: Vec<String> = Vec::new();

    // Resolve target user SID (prefer pre-elevation SID captured before UAC for Entra ID /
    // Microsoft Accounts / non-ASCII usernames) and check whether the target account is a
    // standard (non-admin) user BEFORE creating `%ProgramFiles%\Airglow\Backend` or touching
    // running processes, PawnIO, or VC++ so bailing never leaves an empty backend folder.
    let task_user = if opts.dry_run {
        opts.user.clone()
    } else if let Some(sid) = opts.user_sid.as_deref().and_then(resolve_user_sid) {
        log.info(format!(
            "Using verified pre-elevation SID {sid} for task account {}",
            opts.user
        ));
        sid
    } else {
        match resolve_user_sid(&opts.user) {
            Some(sid) => {
                log.info(format!("Resolved task account {} to SID {sid}", opts.user));
                sid
            }
            None => opts.user.clone(),
        }
    };
    let target_is_standard_user = !opts.dry_run
        && (opts.target_standard_user || account_is_local_admin(&task_user) == Some(false));
    if target_is_standard_user {
        if opts.components.lhm {
            bail!(
                "The Windows account \"{}\" is a standard (non-administrator) account, so sign-in tasks cannot automatically elevate LibreHardwareMonitor at login. Sign in with an administrator account (or grant administrator rights) to install automatic sensors and fan control.",
                opts.user
            );
        }
        let note = format!(
            "The Windows account \"{}\" is a standard (non-administrator) account; sign-in tasks run without elevation at login.",
            opts.user
        );
        log.warn(&note);
        warnings.push(note);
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
        .is_some_and(|check| !check.ok() || opts.force_vcredist || vcredist::forced());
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

    // Snapshot existing task state and create the rollback guard before stopping tasks,
    // upgrading PawnIO, or swapping component directories. Declared after `_staging_guard`
    // so rollback drops first while `staging_root` is still available for task XML restore.
    let sensor_task_state = ExistingTask::lookup(LHM_TASK_NAME, &opts.backend_dir, opts.dry_run);
    sensor_task_state.check_sensor_install(opts.components.lhm)?;
    let reserved_sensors = sensor_task_state.reserved();
    let prev_lhm_task_xml = sensor_task_state.into_managed_xml();
    let had_lhm_task = prev_lhm_task_xml.is_some();
    let rgb_task_state = ExistingTask::lookup(OPENRGB_TASK_NAME, &opts.backend_dir, opts.dry_run);
    let reserved_task_name = rgb_task_state.reserved();
    let prev_openrgb_task_xml = rgb_task_state.into_managed_xml();
    let had_openrgb_task = prev_openrgb_task_xml.is_some();
    if reserved_task_name && opts.components.openrgb {
        let note = format!(
            "Setup could not verify ownership of the task \"{OPENRGB_TASK_NAME}\". It was left unchanged. To use the bundled server, check this task in Task Scheduler and run Repair full install."
        );
        log.warn(&note);
        warnings.push(note);
    }
    let mut rollback = InstallRollbackGuard {
        backend_dir: &opts.backend_dir,
        staging_root: &staging_root,
        manifest_path: &manifest_path,
        log,
        old_manifest_raw,
        manifest_written: false,
        had_lhm_task,
        had_openrgb_task,
        prev_lhm_task_xml,
        prev_openrgb_task_xml,
        touched_lhm_task: false,
        touched_openrgb_task: false,
        started_lhm: false,
        started_openrgb: false,
        stopped_lhm: false,
        stopped_openrgb: false,
        pawnio_uninstall_reboot: false,
        swapped_dirs: Vec::new(),
        committed: opts.dry_run,
    };

    // 1. Stop tasks and processes that would hold files, loopback ports, or PawnIO driver
    //    handles BEFORE upgrading PawnIO or unpacking backends. When `--no-stop-existing`
    //    is set, leave external copies and tasks alone, stopping ONLY managed binaries
    //    inside `opts.backend_dir` so `swap_directory_atomic` can replace their folders.
    let pawnio_needs_change = !opts.dry_run
        && crate::pawnio::detect().is_none_or(|existing| !existing.meets(&pawnio_pin.version));
    if !opts.dry_run {
        let mut names: Vec<&str> = Vec::new();
        if (opts.components.lhm || pawnio_needs_change) && !reserved_sensors {
            if !opts.no_stop_existing && rollback.had_lhm_task {
                rollback.stopped_lhm = true;
                stop_task(LHM_TASK_NAME);
            }
            names.push(LHM_EXE);
        }
        if opts.components.openrgb || pawnio_needs_change {
            if !opts.no_stop_existing && rollback.had_openrgb_task {
                rollback.stopped_openrgb = true;
                stop_task(OPENRGB_TASK_NAME);
            }
            // External OpenRGB installations belong to the user. Restrict
            // upgrades, driver maintenance and rollback to Airglow's copies.
            let stopped = kill_processes(
                &[OPENRGB_EXE, server::LAUNCHER],
                Some(&opts.backend_dir),
                log,
            );
            rollback.stopped_openrgb |= !stopped.is_empty() && rollback.had_openrgb_task;
        }
        if !opts.no_stop_existing {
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
        } else if opts.backend_dir.exists() {
            let killed = kill_processes(&names, Some(&opts.backend_dir), log);
            if killed.iter().any(|n| n.eq_ignore_ascii_case(LHM_EXE)) && rollback.had_lhm_task {
                rollback.stopped_lhm = true;
            }
        }
    }

    if opts.components.openrgb && !opts.dry_run {
        let profile = opts
            .backend_dir
            .join(server::PROFILE_ROOT)
            .join(OPENRGB_DIR_NAME);
        seed_managed_profile(&profile).context("Prepare the private OpenRGB profile")?;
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
    rollback.pawnio_uninstall_reboot = pawnio_uninstall_reboot;
    if pawnio_uninstall_reboot {
        let note = format!(
            "The previous driver must be removed before PawnIO {} can be installed. Restart Windows, then open Airglow and choose Finish setup.",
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

    let resume = resume_message(pawnio_uninstall_reboot, vc_reboot, openrgb_runtime);

    // 3. Unpack the selected components from the admin-staged verified archives.
    let installed_lhm_exe = if let Some(zip) = &lhm_zip {
        Some(extract_lhm(
            zip,
            &opts.backend_dir,
            &mut rollback.swapped_dirs,
            &mut warnings,
            log,
        )?)
    } else {
        None
    };
    let installed_openrgb_exe = if let Some(zip) = &openrgb_zip {
        Some(extract_openrgb(
            zip,
            &opts.backend_dir,
            &mut rollback.swapped_dirs,
            log,
        )?)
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

    // Probe only after the previous managed instance has stopped. A server
    // still answering on 6742 must be left alone, including its startup entry.
    let existing_endpoint = if !opts.dry_run && installed_openrgb_exe.is_some() {
        probe::status(Duration::from_millis(700))
    } else {
        probe::Endpoint::Offline
    };
    let manage_openrgb = !reserved_task_name && existing_endpoint == probe::Endpoint::Offline;
    if let Some(note) = endpoint_note(existing_endpoint) {
        log.info(&note);
        warnings.push(note);
    }

    // 4. Register (or remove) sign-in tasks using the admin-only staging folder for XML.
    //    Omitted components on a partial `--components` install preserve their existing task
    //    when still installed on disk (even if backend.json was missing or corrupt).
    let mut tasks = InstalledTasks::default();
    if !opts.dry_run {
        if let Some(exe) = &installed_lhm_exe {
            rollback.touched_lhm_task = true;
            install_task_in_dir(
                &sensor_task(&opts.backend_dir, exe, &task_user),
                Some(&staging_root),
            )?;
            log.info(format!(
                "Registered sign-in task \"{LHM_TASK_NAME}\" for {} ({task_user})",
                opts.user
            ));
            tasks.sensors = Some(LHM_TASK_NAME.to_string());
        } else if !rollback.had_lhm_task {
            // A stale manifest must never restart an unrelated sign-in task
            // during a lighting-only repair or driver upgrade.
            tasks.sensors = None;
        } else if preserved_lhm.is_some() {
            tasks.sensors = Some(LHM_TASK_NAME.to_string());
        } else if !should_delete_omitted_task(
            false,
            lhm_dir(&opts.backend_dir).join(LHM_EXE).is_file(),
            rollback.had_lhm_task,
        ) {
            tasks.sensors = Some(LHM_TASK_NAME.to_string());
            log.warn(format!(
                "Keeping existing sign-in task \"{LHM_TASK_NAME}\" because the backend manifest was missing or unreadable."
            ));
        } else {
            rollback.touched_lhm_task = true;
            delete_task(LHM_TASK_NAME)?;
        }
        match &installed_openrgb_exe {
            Some(exe) if manage_openrgb && openrgb_runtime != OpenRgbRuntime::Missing => {
                rollback.touched_openrgb_task = true;
                install_task_in_dir(
                    &openrgb_task(&opts.backend_dir, exe, &task_user),
                    Some(&staging_root),
                )?;
                log.info(format!(
                    "Registered sign-in task \"{OPENRGB_TASK_NAME}\" for {} ({task_user})",
                    opts.user
                ));
                tasks.openrgb = Some(OPENRGB_TASK_NAME.to_string());
            }
            Some(_) => {
                if rollback.had_openrgb_task {
                    if !opts.no_stop_existing {
                        stop_task(OPENRGB_TASK_NAME);
                        rollback.stopped_openrgb = true;
                    }
                    rollback.touched_openrgb_task = true;
                    delete_task(OPENRGB_TASK_NAME)?;
                }
                if manage_openrgb {
                    log.warn(format!(
                        "Did not register \"{OPENRGB_TASK_NAME}\" because the Visual C++ runtime is missing."
                    ));
                }
            }
            None if !rollback.had_openrgb_task => {}
            None => {
                if preserved_openrgb.is_some() {
                    tasks.openrgb = Some(OPENRGB_TASK_NAME.to_string());
                } else if !should_delete_omitted_task(
                    false,
                    openrgb_dir(&opts.backend_dir).join(OPENRGB_EXE).is_file(),
                    rollback.had_openrgb_task,
                ) {
                    tasks.openrgb = Some(OPENRGB_TASK_NAME.to_string());
                    log.warn(format!(
                        "Keeping existing sign-in task \"{OPENRGB_TASK_NAME}\" because the backend manifest was missing or unreadable."
                    ));
                } else {
                    rollback.touched_openrgb_task = true;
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
    if let Some(note) =
        previous_openrgb_startup_note(existing_endpoint, &previous_disabled, &task_user)
    {
        log.warn(note);
        warnings.push(note.to_string());
    }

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
        resume_after_restart: resume.is_some(),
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
        openrgb_session_required: true,
        legacy_openrgb_helper_version: None,
        disabled_autostarts: previous_disabled.clone(),
    };
    record_openrgb_launcher(
        &mut manifest,
        preserved_openrgb.is_some(),
        old_manifest.as_ref(),
        rollback.prev_openrgb_task_xml.as_deref(),
    );
    manifest
        .save(&manifest_path)
        .with_context(|| format!("write {}", manifest_path.display()))?;
    rollback.manifest_written = true;

    // 6. Start the backends and verify both loopback servers. OpenRGB only starts now when
    //    its Visual C++ runtime is ready, and neither starts while a prior PawnIO driver
    //    removal is still awaiting a Windows restart.
    let lhm_start = installed_lhm_exe
        .as_ref()
        .filter(|_| !pawnio_uninstall_reboot);
    let openrgb_start = installed_openrgb_exe.as_ref().filter(|_| {
        manage_openrgb && openrgb_runtime == OpenRgbRuntime::Ready && !pawnio_uninstall_reboot
    });
    let mut sensor_status = LhmStatus::Unavailable;
    let mut openrgb_ready = false;
    if !opts.dry_run && !pawnio_uninstall_reboot {
        let mut start_notes = Vec::new();
        if lhm_start.is_some() {
            rollback.started_lhm = true;
            if let Err(e) = run_task(LHM_TASK_NAME) {
                start_notes.push(format!(
                    "Could not launch \"{LHM_TASK_NAME}\" via Task Scheduler: {e}"
                ));
            }
        } else if pawnio_needs_change
            && tasks.sensors.is_some()
            && let Err(e) = run_task(LHM_TASK_NAME)
        {
            start_notes.push(format!(
                "Could not restart \"{LHM_TASK_NAME}\" via Task Scheduler: {e}"
            ));
        }
        if openrgb_start.is_some() {
            rollback.started_openrgb = true;
            if let Err(e) = run_task(OPENRGB_TASK_NAME) {
                start_notes.push(format!(
                    "Could not launch \"{OPENRGB_TASK_NAME}\" via Task Scheduler: {e}"
                ));
            }
        } else if pawnio_needs_change
            && tasks.openrgb.is_some()
            && let Err(e) = run_task(OPENRGB_TASK_NAME)
        {
            start_notes.push(format!(
                "Could not restart \"{OPENRGB_TASK_NAME}\" via Task Scheduler: {e}"
            ));
        }
        for note in &start_notes {
            log.warn(note);
            warnings.push(note.clone());
        }

        let sensor_dir = lhm_dir(&opts.backend_dir);
        let (lr, or) = wait_for_backend_pair(
            lhm_start.is_some(),
            openrgb_start.is_some(),
            Some(&sensor_dir),
            Some(&opts.backend_dir),
            Duration::from_secs(25),
        );
        sensor_status = lr;
        openrgb_ready = openrgb_start.is_some() && or;

        // If a backend process did not even start, try a direct spawn as a fallback
        // (useful when Task Scheduler is restricted on a managed PC). Never use this
        // fallback for a standard (non-admin) user account, because spawning under the
        // UAC admin token would hide the fact that sign-in tasks cannot elevate at login.
        let mut lhm_fallback = false;
        let mut openrgb_fallback = false;
        if !target_is_standard_user && !reboot_required {
            if let Some(exe) = lhm_start
                && sensor_status != LhmStatus::Ready
                && !processes_running(&[LHM_EXE], Some(&sensor_dir))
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
            if openrgb_start.is_some()
                && !openrgb_ready
                && !processes_running(&[OPENRGB_EXE, server::LAUNCHER], Some(&opts.backend_dir))
                && server::port_is_free()
            {
                let launch = server::start(&opts.backend_dir);
                if let Err(e) = launch {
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
                let retry_lhm = lhm_start.is_some() && sensor_status != LhmStatus::Ready;
                let retry_openrgb = openrgb_start.is_some() && !openrgb_ready;
                let (lr, or) = wait_for_backend_pair(
                    retry_lhm,
                    retry_openrgb,
                    Some(&sensor_dir),
                    Some(&opts.backend_dir),
                    Duration::from_secs(15),
                );
                if retry_lhm {
                    sensor_status = lr;
                }
                openrgb_ready |= retry_openrgb && or;
            }
        }

        if lhm_start.is_some() && sensor_status != LhmStatus::Ready {
            if target_is_standard_user {
                bail!(
                    "The Windows account \"{}\" is a standard (non-administrator) account, so sign-in tasks cannot automatically elevate LibreHardwareMonitor at login. Sign in with an administrator account (or grant administrator rights) to use automatic sensors and fan control.",
                    opts.user
                );
            }
            let running = processes_running(&[LHM_EXE], Some(&sensor_dir));
            if running {
                let note = if sensor_status == LhmStatus::AuthenticationRequired {
                    format!(
                        "{LHM_URL} requested authentication. Check your LibreHardwareMonitor credentials in Airglow."
                    )
                } else {
                    format!(
                        "LibreHardwareMonitor is running, but Airglow could not verify sensor data at {LHM_URL}. Airglow will retry. If this continues, check whether another app is using port {LHM_PORT}."
                    )
                };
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
        if let Some(_exe) = openrgb_start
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
    } else if opts.dry_run {
        warnings.push("Dry run: no driver, tasks or processes were changed.".to_string());
    } else {
        log.info("Skipping backend launch until Windows restarts to finish removing the previous PawnIO driver.");
    }

    // Installation can finish with the sensor service offline, waiting for
    // credentials or pending a reboot. Only verified data permits a new
    // startup change. The manifest retains previous records for uninstall.
    rollback.commit();

    let programs = competing_startup_programs(
        opts.no_stop_existing,
        tasks.sensors.as_deref(),
        sensor_status,
    );
    let mut newly_disabled = Vec::new();
    if opts.no_stop_existing {
        log.info("Leaving other LibreHardwareMonitor/OpenRGB start-with-Windows entries alone (--no-stop-existing).");
    } else if programs.is_empty() {
        log.info("No verified replacement sensor service. Other startup entries were left unchanged.");
    } else {
        let user_sid = opts
            .user_sid
            .as_deref()
            .and_then(resolve_user_sid)
            .or_else(|| resolve_user_sid(&opts.user));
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
                    manifest.disabled_autostarts =
                        autostart::merge(&previous_disabled, newly_disabled.clone());
                    if let Err(e) = manifest.save(&manifest_path) {
                        let save_note = format!(
                            "Could not save {} after turning off \"{}\": {e:#}. Stopping further autostart changes.",
                            manifest_path.display(),
                            entry.name.trim_start_matches('\\')
                        );
                        log.warn(&save_note);
                        warnings.push(save_note);
                        break;
                    }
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

    let mut message = if opts.dry_run {
        format!(
            "Dry run complete: bundled payloads verified and extracted to {}.",
            opts.backend_dir.display()
        )
    } else if let Some(pending) = resume {
        pending.to_string()
    } else {
        let mut text = String::from("Airglow full install finished.");
        if installed_lhm_exe.is_some() {
            text.push_str(match sensor_status {
                LhmStatus::Ready => " LibreHardwareMonitor is providing sensor data.",
                LhmStatus::AuthenticationRequired => " The sensor server requested authentication.",
                LhmStatus::Unavailable => " LibreHardwareMonitor is installed. Sensor data is not yet available.",
            });
        }
        if existing_endpoint.count().is_some() {
            text.push_str(" Airglow will use your existing OpenRGB server.");
        } else if existing_endpoint == probe::Endpoint::Occupied {
            text.push_str(" The included OpenRGB server is installed but port 6742 is busy.");
        } else if reserved_task_name && installed_openrgb_exe.is_some() {
            text.push_str(
                " OpenRGB is installed. Check the existing sign-in task before starting it.",
            );
        } else if installed_openrgb_exe.is_some() {
            text.push_str(match openrgb_runtime {
                OpenRgbRuntime::Missing => {
                    " OpenRGB is installed but stays off until the Visual C++ runtime is installed."
                }
                OpenRgbRuntime::PendingReboot => " OpenRGB starts after Windows restarts.",
                OpenRgbRuntime::Ready if openrgb_ready => " OpenRGB is running.",
                OpenRgbRuntime::Ready => " OpenRGB is installed. Its server is not yet available.",
            });
        }
        text
    };
    if resume.is_none() {
        if reboot_required {
            message.push_str(" Restart Windows to finish activating PawnIO.");
        }
        if vc_reboot {
            message.push_str(" Restart Windows to finish installing the Visual C++ runtime.");
        }
    }
    let any_reboot = reboot_required || vc_reboot;
    let exit_code = if any_reboot { 3010 } else { 0 };
    let mut result = SetupResult::ok(message, exit_code);
    result.reboot_required = any_reboot;
    result.resume_after_restart = manifest.resume_after_restart;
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
    // Verify both slots first. An unreadable task must not leave the other
    // backend without its genuine sign-in task on a cancelled removal.
    let mut owned_tasks = Vec::new();
    for task in [LHM_TASK_NAME, OPENRGB_TASK_NAME] {
        match ExistingTask::lookup(task, &opts.backend_dir, false) {
            ExistingTask::Missing => {}
            ExistingTask::Managed(_) => owned_tasks.push(task),
            ExistingTask::Unverified => {
                bail!(
                    "Could not verify ownership of task \"{task}\". Sign-in tasks and backend files were left intact for retry."
                );
            }
            ExistingTask::Foreign => {
                let note = format!(
                    "Left task \"{task}\" unchanged because its command is not managed by this installation."
                );
                log.warn(&note);
                warnings.push(note);
            }
        }
    }
    let mut task_errors: Vec<String> = Vec::new();
    for task in owned_tasks {
        stop_task(task);
        if let Err(e) = delete_task(task) {
            let note = format!("Could not remove task \"{task}\": {e}");
            log.error(&note);
            task_errors.push(note);
        }
    }
    if !task_errors.is_empty() {
        bail!(
            "Failed to remove Airglow sign-in tasks so backend files were left intact for retry: {}",
            task_errors.join("; ")
        );
    }
    kill_processes(
        &[LHM_EXE, OPENRGB_EXE, server::LAUNCHER],
        Some(&opts.backend_dir),
        log,
    );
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
    if processes_running(&["Airglow.exe"], Some(app_dir)) {
        let message = format!(
            "Airglow is still running under {} (it may be running as Administrator) and could not be stopped.",
            app_dir.display()
        );
        log.warn(&message);
        let mut result = SetupResult::error(message, 1);
        result.backend_dir = Some(app_dir.display().to_string());
        return result;
    }
    let message = if killed.is_empty() {
        "Airglow was not running.".to_string()
    } else {
        format!("Stopped {}.", killed.join(", "))
    };
    let mut result = SetupResult::ok(message, 0);
    result.backend_dir = Some(app_dir.display().to_string());
    result
}

/// Read-only snapshot of the standard local SDK address. A count of zero
/// means the server responded successfully before any devices were found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenRgbService {
    pub managed_running: bool,
    pub controller_count: Option<u32>,
    pub port_conflict: bool,
}

impl OpenRgbService {
    pub fn external(self) -> bool {
        !self.managed_running && self.controller_count.is_some()
    }
}

/// Shared by the diagnostic CLI and the app's asynchronous setup check.
pub fn openrgb_service(backend_dir: &Path) -> OpenRgbService {
    let endpoint = probe::status(Duration::from_millis(700));
    OpenRgbService {
        managed_running: processes_running(&[OPENRGB_EXE], Some(backend_dir)),
        controller_count: endpoint.count(),
        port_conflict: endpoint == probe::Endpoint::Occupied,
    }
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
    let lhm_running = processes_running(&[LHM_EXE], Some(&lhm_dir(backend_dir)));
    let lhm_ready = lhm_running && http_ready(
        "127.0.0.1",
        LHM_PORT,
        "/data.json",
        Duration::from_millis(700),
    );
    let service = openrgb_service(backend_dir);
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
            running: service.managed_running,
            ready: service.controller_count.is_some(),
        },
        openrgb_controller_count: service.controller_count,
        openrgb_external: service.external(),
        openrgb_port_conflict: service.port_conflict,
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
            sensors: matches!(
                ExistingTask::lookup(LHM_TASK_NAME, backend_dir, false),
                ExistingTask::Managed(_)
            ),
            openrgb: matches!(
                ExistingTask::lookup(OPENRGB_TASK_NAME, backend_dir, false),
                ExistingTask::Managed(_)
            ),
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
    fn competing_lhm_startup_requires_confirmed_data_and_permission() {
        let task = Some(LHM_TASK_NAME);
        assert!(competing_startup_programs(false, task, LhmStatus::Unavailable).is_empty());
        assert!(competing_startup_programs(false, task, LhmStatus::AuthenticationRequired).is_empty());
        assert!(competing_startup_programs(false, None, LhmStatus::Ready).is_empty());
        assert!(competing_startup_programs(true, task, LhmStatus::Ready).is_empty());
        assert_eq!(competing_startup_programs(false, task, LhmStatus::Ready), [LHM_EXE]);
    }

    #[test]
    fn existing_sdk_and_busy_ports_are_explained_without_stopping_their_owners() {
        assert!(endpoint_note(probe::Endpoint::Offline).is_none());
        let empty = endpoint_note(probe::Endpoint::Ready(0)).unwrap();
        assert!(empty.contains("0 controllers"));
        assert!(empty.contains("left in place"));
        let occupied = endpoint_note(probe::Endpoint::Occupied).unwrap();
        assert!(occupied.contains("6742"));
        assert!(occupied.contains("Repair"));
    }

    #[test]
    fn previous_openrgb_disabled_entries_warn_only_for_an_external_server_and_its_user() {
        let prior = crate::DisabledAutostart {
            kind: crate::AutostartKind::StartupShortcut,
            name: "OpenRGB.lnk".into(),
            program: "OpenRGB".into(),
            command: String::new(),
            user_sid: Some("S-1-5-21-1701".into()),
            approved_key: Some("StartupFolder".into()),
            previous_approved: None,
            written_approved: Some("0300".into()),
        };
        let user = "S-1-5-21-1701";
        let ready = probe::Endpoint::Ready(0);
        let entries = std::slice::from_ref(&prior);
        let note = previous_openrgb_startup_note(ready, entries, user).unwrap();
        assert!(note.contains("Startup apps") && note.contains("Task Scheduler"));
        assert!(previous_openrgb_startup_note(ready, entries, "S-1-5-21-1702").is_none());
        assert!(previous_openrgb_startup_note(ready, &[], user).is_none());
        for endpoint in [probe::Endpoint::Offline, probe::Endpoint::Occupied] {
            assert!(previous_openrgb_startup_note(endpoint, entries, user).is_none());
        }
        let mut machine = prior;
        machine.kind = crate::AutostartKind::Task;
        machine.user_sid = None;
        assert!(
            previous_openrgb_startup_note(
                probe::Endpoint::Ready(3),
                std::slice::from_ref(&machine),
                user
            )
            .is_some()
        );
        machine.program = "LibreHardwareMonitor".into();
        assert!(previous_openrgb_startup_note(ready, &[machine], user).is_none());
    }

    #[test]
    fn managed_task_uses_a_fixed_adjacent_launcher_without_shell_arguments() {
        let backend = Path::new(r"C:\Program Files\Airglow\Backend & Test");
        let exe = openrgb_dir(backend).join(OPENRGB_EXE);
        let spec = openrgb_task(backend, &exe, "DOMAIN\\user");
        assert_eq!(spec.command, openrgb_dir(backend).join(server::LAUNCHER));
        assert_eq!(spec.working_dir, openrgb_dir(backend));
        assert!(spec.arguments.is_empty());
        let xml = crate::tasks::build_task_xml(&spec).unwrap();
        assert!(xml.contains("Backend &amp; Test"));
        assert!(xml.contains("AirglowOpenRGB.exe</Command>"));
        assert!(!xml.contains("<Arguments>"));
        assert!(!xml.contains("cmd.exe"));
        assert!(!xml.contains("powershell"));
        let owned = |xml| {
            matches!(
                ExistingTask::inspect(OPENRGB_TASK_NAME, backend, Some(xml)),
                ExistingTask::Managed(_)
            )
        };
        assert!(owned(xml.as_bytes().to_vec()));
        let legacy = xml.replace(server::LAUNCHER, OPENRGB_EXE);
        assert!(owned(normalize_task_xml_utf16le(legacy.as_bytes())));
    }

    #[test]
    fn a_matching_task_name_cannot_claim_external_or_multi_action_tasks() {
        let backend = Path::new(r"C:\Testü\Airglow\Backend");
        let exe = openrgb_dir(backend).join(OPENRGB_EXE);
        let action = format!("<Exec><Command>{}</Command></Exec>", exe.display());
        let task = |body: &str| format!("<Task><Actions>{body}</Actions></Task>");
        let owned = |body: &str| {
            matches!(
                ExistingTask::inspect(OPENRGB_TASK_NAME, backend, Some(task(body).into_bytes())),
                ExistingTask::Managed(_)
            )
        };
        assert!(owned(&action));
        assert!(!owned(&action.replace("Backend", "Backend-old")));
        assert!(!owned(&action.replace("Backend", "%APPDATA%")));
        assert!(!owned(&action.replace("OpenRGB.exe", "other.exe")));
        assert!(!owned(&format!("{action}{action}")));
        assert!(!owned(&format!("{action}<ComHandler>custom</ComHandler>")));
        assert!(!owned(&format!("<!-- {action} -->")));
        assert!(!owned("<Exec><Command>OpenRGB.exe</Command></Exec>"));
        assert_eq!(
            ExistingTask::inspect(OPENRGB_TASK_NAME, backend, Some(b"invalid".to_vec())),
            ExistingTask::Unverified
        );
    }

    #[test]
    fn sensor_setup_recognizes_managed_actions_and_preserves_original_rollback_xml() {
        let backend = Path::new(r"C:\Program Files\Airglow\Backend & Test");
        let exe = lhm_dir(backend).join(LHM_EXE);
        let spec = sensor_task(backend, &exe, "DOMAIN\\user");
        let xml = crate::tasks::build_task_xml(&spec).unwrap();
        let quoted = xml
            .replace("<Command>", "<Command>&quot;")
            .replace("</Command>", "&quot;</Command>");
        for bytes in [
            xml.as_bytes().to_vec(),
            normalize_task_xml_utf16le(xml.as_bytes()),
            quoted.into_bytes(),
            xml.replace(LHM_EXE, "librehardwaremonitor.EXE")
                .into_bytes(),
        ] {
            let owner = ExistingTask::inspect(LHM_TASK_NAME, backend, Some(bytes.clone()));
            assert!(!owner.reserved());
            assert!(owner.check_sensor_install(true).is_ok());
            assert_eq!(owner.into_managed_xml(), Some(bytes));
        }
        assert!(ExistingTask::Missing.check_sensor_install(true).is_ok());
        assert!(ExistingTask::Missing.into_managed_xml().is_none());
    }

    #[test]
    fn sensor_task_collisions_never_authorize_stop_replacement_or_removal() {
        let backend = Path::new(r"C:\Program Files\Airglow\Backend");
        let action = |command: &str| format!("<Exec><Command>{command}</Command></Exec>");
        let check = |actions: &str| {
            let xml = format!("<Task><Actions>{actions}</Actions></Task>");
            ExistingTask::inspect(LHM_TASK_NAME, backend, Some(xml.into_bytes()))
        };
        let managed = action(&lhm_dir(backend).join(LHM_EXE).to_string_lossy());
        let foreign = action(r"C:\Other\LibreHardwareMonitor.exe");
        for owner in [
            check(&foreign),
            check(&managed.replace("Backend", "Backend.old")),
            check(&managed.replace(LHM_EXE, "Other.exe")),
            check(&action(r"%APPDATA%\LibreHardwareMonitor.exe")),
            check(&action(
                &openrgb_dir(backend).join(OPENRGB_EXE).to_string_lossy(),
            )),
            check(&action(LHM_EXE)),
        ] {
            assert_eq!(owner, ExistingTask::Foreign);
            assert!(owner.check_sensor_install(true).is_err());
            assert!(owner.check_sensor_install(false).is_ok());
            assert!(owner.into_managed_xml().is_none());
        }
        for owner in [
            ExistingTask::inspect(LHM_TASK_NAME, backend, None),
            check(&action(" ")),
            check(&format!("{foreign}{managed}")),
            check(&format!("<!-- {managed} -->")),
            check(&format!("{managed}<ComHandler>custom</ComHandler>")),
        ] {
            assert_eq!(owner, ExistingTask::Unverified);
            assert!(owner.check_sensor_install(true).is_err());
            assert!(owner.into_managed_xml().is_none());
        }
    }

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

        let kept_backup = swap_directory_atomic(&source, &target, &backup)
            .unwrap()
            .expect("existing target should be kept in backup until commit");
        assert_eq!(std::fs::read(target.join("ver.txt")).unwrap(), b"new");
        assert_eq!(std::fs::read(kept_backup.join("ver.txt")).unwrap(), b"old");

        // Rollback restores the old directory from backup.
        let log = Log::new(root.join("rollback.log"));
        assert!(restore_swapped_dir(
            DirSwapRecord {
                target: target.clone(),
                backup: Some(kept_backup),
            },
            &root,
            &log
        ));
        assert_eq!(std::fs::read(target.join("ver.txt")).unwrap(), b"old");
        assert!(!backup.exists());

        // Fresh install rollback removes the newly extracted directory.
        assert!(restore_swapped_dir(
            DirSwapRecord {
                target: target.clone(),
                backup: None,
            },
            &root,
            &log
        ));
        assert!(!target.exists());

        // Recreate target and verify missing source triggers rollback restoring `target`.
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("ver.txt"), b"stay").unwrap();
        let missing = root.join(".does-not-exist");
        assert!(swap_directory_atomic(&missing, &target, &backup).is_err());
        assert_eq!(std::fs::read(target.join("ver.txt")).unwrap(), b"stay");
        assert!(!backup.exists());

        drop(log);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn should_delete_omitted_task_keeps_existing_when_manifest_missing() {
        assert!(!should_delete_omitted_task(true, true, true));
        assert!(!should_delete_omitted_task(false, true, true));
        assert!(should_delete_omitted_task(false, false, true));
        assert!(should_delete_omitted_task(false, true, false));
    }

    #[test]
    fn normalize_task_xml_utf16le_converts_piped_utf8_and_preserves_utf16_bom() {
        let piped = br#"<?xml version="1.0" encoding="UTF-16"?><Task/>"#;
        let out = normalize_task_xml_utf16le(piped);
        assert_eq!(&out[..2], &[0xFF, 0xFE]);
        let decoded = crate::autostart::decode_task_xml(&out);
        assert_eq!(decoded, r#"<?xml version="1.0" encoding="UTF-16"?><Task/>"#);
        // Existing UTF-16LE with BOM is returned unchanged.
        assert_eq!(normalize_task_xml_utf16le(&out), out);
        // UTF-8 prolog gets switched to UTF-16 when re-encoded.
        let utf8 = br#"<?xml version="1.0" encoding="UTF-8"?><Task/>"#;
        let out2 = normalize_task_xml_utf16le(utf8);
        assert!(crate::autostart::decode_task_xml(&out2).contains("encoding=\"UTF-16\""));
        // UTF-8 BOM is stripped so no double BOM is emitted, and encoding= is case-insensitive.
        let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
        utf8_bom.extend_from_slice(br#"<?xml version="1.0" encoding='utf-8'?><Task/>"#);
        let out3 = normalize_task_xml_utf16le(&utf8_bom);
        assert_eq!(&out3[..2], &[0xFF, 0xFE]);
        assert_ne!(&out3[2..4], &[0xFF, 0xFE]);
        assert_eq!(
            crate::autostart::decode_task_xml(&out3),
            r#"<?xml version="1.0" encoding="UTF-16"?><Task/>"#
        );
    }

    #[test]
    fn should_restart_task_after_rollback_handles_step1_stops_and_guards() {
        // Selected component stopped in Step 1, failed before Step 4.
        assert!(should_restart_task_after_rollback(
            false, true, true, true, false, false
        ));
        // Touched in Step 4 and restored.
        assert!(should_restart_task_after_rollback(
            false, true, true, true, true, true
        ));
        // Touched in Step 4, restore failed.
        assert!(!should_restart_task_after_rollback(
            false, true, true, true, true, false
        ));
        // PawnIO uninstall reboot, broken dir, missing task, or never stopped.
        assert!(!should_restart_task_after_rollback(
            true, true, true, true, false, false
        ));
        assert!(!should_restart_task_after_rollback(
            false, false, true, true, false, false
        ));
        assert!(!should_restart_task_after_rollback(
            false, true, false, true, false, false
        ));
        assert!(!should_restart_task_after_rollback(
            false, true, true, false, false, false
        ));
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
    fn sensors_only_upgrade_preserves_only_the_unchanged_legacy_launcher() {
        let root = std::env::temp_dir().join(format!("airglow_launcher_{}", random_hex(8)));
        let dir = openrgb_dir(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let _cleanup = StagingGuard(root.clone());
        let exe = dir.join(OPENRGB_EXE);
        let launcher = dir.join(server::LAUNCHER);
        std::fs::write(&exe, b"fixture").unwrap();
        std::fs::write(&launcher, b"launcher fixture").unwrap();
        let xml = crate::tasks::build_task_xml(&openrgb_task(&root, &exe, "tester")).unwrap();
        let task = normalize_task_xml_utf16le(xml.as_bytes());
        let old: BackendManifest = serde_json::from_value(serde_json::json!({
            "schema": 1,
            "helper_version": "3.4.1",
            "backend_dir": root,
            "tasks": {"openrgb": OPENRGB_TASK_NAME},
            "components": {"openrgb": {"version": "1.1", "path": exe, "sha256": "abc"}}
        }))
        .unwrap();
        let repair = |prior: &BackendManifest, selected, version: &str, action: Option<&[u8]>| {
            let retained = resolve_preserved_component(
                selected,
                prior.components.openrgb.as_ref(),
                prior.tasks.openrgb.as_deref(),
                &exe,
            );
            let mut next = BackendManifest {
                helper_version: version.into(),
                ..prior.clone()
            };
            record_openrgb_launcher(&mut next, retained.is_some(), Some(prior), action);
            serde_json::from_slice::<BackendManifest>(&serde_json::to_vec(&next).unwrap()).unwrap()
        };
        let beta = repair(&old, false, "3.5.0-beta.1", Some(&task));
        let stable = repair(&beta, false, "3.5.0", Some(&task));
        assert_eq!(stable.helper_version, "3.5.0");
        for updated in [&beta, &stable] {
            assert!(!updated.openrgb_session_required);
            assert_eq!(updated.legacy_openrgb_version(), Some("3.4.1"));
        }

        // A full repair installs a new launcher even if the OpenRGB pin is unchanged.
        let replaced = repair(&stable, true, "3.5.1", Some(&task));
        let direct = xml.replace(server::LAUNCHER, OPENRGB_EXE);
        let mut unknown = old.clone();
        unknown.helper_version = "3.4.10".into();
        let mut changed = old.clone();
        changed.components.openrgb.as_mut().unwrap().path = "other.exe".into();
        for protected in [
            repair(&replaced, false, "3.5.2", Some(&task)),
            replaced,
            repair(&stable, false, "3.5.1", None),
            repair(&stable, false, "3.5.1", Some(direct.as_bytes())),
            repair(&unknown, false, "3.5.1", Some(&task)),
            repair(&changed, false, "3.5.1", Some(&task)),
        ] {
            assert!(protected.openrgb_session_required);
            assert_eq!(protected.legacy_openrgb_helper_version, None);
            assert!(!protected.legacy_openrgb_launcher());
        }
        std::fs::remove_file(launcher).unwrap();
        assert!(repair(&stable, false, "3.5.1", Some(&task)).openrgb_session_required);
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

    #[test]
    fn dotnet_472_release_ok_enforces_minimum_release_dword() {
        assert!(!dotnet_472_release_ok(None));
        assert!(!dotnet_472_release_ok(Some(0)));
        assert!(!dotnet_472_release_ok(Some(461_807)));
        assert!(dotnet_472_release_ok(Some(461_808)));
        assert!(dotnet_472_release_ok(Some(533_320)));
    }

    #[test]
    fn interrupted_prerequisite_installs_need_a_second_pass_without_false_success() {
        use OpenRgbRuntime::*;
        for (pawnio, vc_reboot, runtime, blocked, vc_blocked) in [
            (false, false, Ready, false, false),
            (false, true, Ready, false, false),
            (false, true, PendingReboot, false, false),
            (false, false, Missing, false, false),
            (true, false, Ready, true, false),
            (true, true, PendingReboot, true, false),
            (false, true, Missing, true, true),
            (true, true, Missing, true, true),
        ] {
            let pending = resume_message(pawnio, vc_reboot, runtime);
            assert_eq!(pending.is_some(), blocked);
            if let Some(message) = pending {
                assert_eq!(message.contains("PawnIO"), pawnio);
                assert_eq!(message.contains("Visual C++"), vc_blocked);
                assert!(
                    message.contains("Restart Windows, then open Airglow and choose Finish setup")
                );
                assert!(!message.contains("running"));
                assert!(!message.contains("finished"));
            }
        }
    }

    #[test]
    fn openrgb_runtime_after_distinguishes_350_blocked_reboot_from_3010_installed_reboot() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_vc350_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let log = Log::new(dir.join("setup.log"));
        let missing_check = vcredist::evaluate(&[("msvcp140.dll", None)], "14.44");

        // Code 350 (ERROR_FAIL_NOACTION_REBOOT): ran_ok=false, reboot_required=true => Missing!
        let mut warnings = Vec::new();
        let blocked = vcredist::EnsureOutcome {
            ran_ok: false,
            reboot_required: true,
            exit_code: Some(350),
            check: missing_check.clone(),
        };
        assert_eq!(
            openrgb_runtime_after(&blocked, &mut warnings, &log),
            OpenRgbRuntime::Missing
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("pending Windows restart"), "{}", warnings[0]);
        assert!(warnings[0].contains("350"), "{}", warnings[0]);
        assert!(warnings[0].contains("Finish setup"), "{}", warnings[0]);

        // Code 3010: ran_ok=true, reboot_required=true => PendingReboot!
        warnings.clear();
        let installed_reboot = vcredist::EnsureOutcome {
            ran_ok: true,
            reboot_required: true,
            exit_code: Some(3010),
            check: missing_check,
        };
        assert_eq!(
            openrgb_runtime_after(&installed_reboot, &mut warnings, &log),
            OpenRgbRuntime::PendingReboot
        );
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("OpenRGB starts at the next sign-in"));

        drop(log);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lhm_repair_fixture() -> (StagingGuard, PathBuf, PathBuf, Log) {
        use std::io::Write;
        let root = std::env::temp_dir().join(format!(
            "airglow_lhm_utf16_cfg_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let zip_path = root.join("lhm.zip");
        {
            let file = std::fs::File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file(LHM_EXE, options).unwrap();
            zip.write_all(b"MZ-stub").unwrap();
            zip.finish().unwrap();
        }

        let lhm_folder = lhm_dir(&root);
        std::fs::create_dir_all(&lhm_folder).unwrap();
        let log = Log::new(root.join("setup.log"));
        (StagingGuard(root), zip_path, lhm_folder, log)
    }

    #[test]
    fn extract_lhm_preserves_truncated_xml_through_another_repair() {
        let (root, zip, dir, log) = lhm_repair_fixture();
        let settings = dir.join(LHM_CONFIG_FILE);
        let backup = dir.join(format!("{LHM_CONFIG_FILE}.bak"));
        let raw = b"<configuration><appSettings><add key='authenticationPassword' value='example-only'/>";
        std::fs::write(&settings, raw).unwrap();
        let mut warnings = Vec::new();
        let mut swapped = Vec::new();
        extract_lhm(&zip, &root.0, &mut swapped, &mut warnings, &log).unwrap();
        assert!(backup.is_file(), "repair discarded the truncated settings");
        assert_eq!(std::fs::read(&backup).unwrap(), raw);
        assert_eq!(warnings.len(), 1);
        assert!(!warnings[0].contains("example-only"));
        assert!(!std::fs::read_to_string(log.path()).unwrap().contains("example-only"));
        warnings.clear();
        extract_lhm(&zip, &root.0, &mut swapped, &mut warnings, &log).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(std::fs::read(&backup).unwrap(), raw);
    }

    #[test]
    fn extract_lhm_does_not_replace_an_unreadable_config() {
        let (root, zip, dir, log) = lhm_repair_fixture();
        let settings = dir.join(LHM_CONFIG_FILE);
        std::fs::create_dir(&settings).unwrap();
        let mut swapped = Vec::new();
        let err = extract_lhm(&zip, &root.0, &mut swapped, &mut Vec::new(), &log).unwrap_err();
        assert!(err.to_string().contains(LHM_CONFIG_FILE));
        assert!(settings.is_dir() && swapped.is_empty());
    }

    #[test]
    fn extract_lhm_keeps_both_originals_if_backup_would_be_overwritten() {
        let (root, zip, dir, log) = lhm_repair_fixture();
        let settings = dir.join(LHM_CONFIG_FILE);
        let backup = dir.join(format!("{LHM_CONFIG_FILE}.bak"));
        std::fs::write(&settings, b"broken XML").unwrap();
        std::fs::write(&backup, b"earlier backup").unwrap();
        let mut swapped = Vec::new();
        let err = extract_lhm(&zip, &root.0, &mut swapped, &mut Vec::new(), &log).unwrap_err();
        assert!(err.to_string().contains(".bak"));
        assert!(swapped.is_empty());
        assert_eq!(std::fs::read(&settings).unwrap(), b"broken XML");
        assert_eq!(std::fs::read(&backup).unwrap(), b"earlier backup");
    }

    #[test]
    fn extract_lhm_merges_utf16_bom_config_and_backs_up_corrupt_config() {
        let (guard, zip_path, lhm_folder, log) = lhm_repair_fixture();
        let root = guard.0.as_path();
        // 1. Existing UTF-16LE BOM config with HTTP Basic Auth is decoded and preserved.
        let utf16_cfg = "<?xml version=\"1.0\" encoding=\"utf-16\"?>\r\n<configuration>\r\n  <appSettings>\r\n    <add key=\"authenticationEnabled\" value=\"true\" />\r\n    <add key=\"authenticationUserName\" value=\"admin\" />\r\n  </appSettings>\r\n</configuration>\r\n";
        let mut utf16_bytes = vec![0xFF, 0xFE];
        for u in utf16_cfg.encode_utf16() {
            utf16_bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(lhm_folder.join(LHM_CONFIG_FILE), &utf16_bytes).unwrap();

        let mut swapped = Vec::new();
        let mut warnings = Vec::new();
        extract_lhm(&zip_path, root, &mut swapped, &mut warnings, &log).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let merged = std::fs::read_to_string(lhm_folder.join(LHM_CONFIG_FILE)).unwrap();
        assert!(merged.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>"));
        assert!(merged.contains("authenticationEnabled\" value=\"true\""));
        assert!(merged.contains("authenticationUserName\" value=\"admin\""));
        assert!(crate::config_xml::lhm_config_is_managed(&merged, LHM_PORT));
        for rec in swapped.drain(..) {
            if let Some(b) = rec.backup {
                let _ = remove_dir_all_retry(&b, 2);
            }
        }

        // 2. Corrupt/non-XML config is backed up to `.bak` with a user-facing warning.
        let corrupt_bytes = vec![0x80, 0xFF, 0x00, 0x42];
        std::fs::write(lhm_folder.join(LHM_CONFIG_FILE), &corrupt_bytes).unwrap();
        extract_lhm(&zip_path, root, &mut swapped, &mut warnings, &log).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("backed up"), "{}", warnings[0]);
        let bak = lhm_folder.join(format!("{LHM_CONFIG_FILE}.bak"));
        assert_eq!(std::fs::read(&bak).unwrap(), corrupt_bytes);
        let fresh = std::fs::read_to_string(lhm_folder.join(LHM_CONFIG_FILE)).unwrap();
        assert!(crate::config_xml::lhm_config_is_managed(&fresh, LHM_PORT));
    }

    #[cfg(windows)]
    #[test]
    fn standard_user_preflight_bails_before_creating_backend_dir() {
        let release = read_hklm_dword(DOTNET_NDP_V4_FULL_SUBKEY, "Release", false);
        if !dotnet_472_release_ok(release) {
            return;
        }
        let non_existent_backend = crate::paths::program_files_airglow_dir().join(format!(
            "BackendStdUserCheck_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        assert!(!non_existent_backend.exists());
        let temp = std::env::temp_dir().join(format!(
            "airglow_std_preflight_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&temp).unwrap();
        let log = Log::new(temp.join("setup.log"));
        let opts = InstallOptions {
            backend_dir: non_existent_backend.clone(),
            payload_dir: temp.clone(),
            app_dir: None,
            user: r"AzureAD\StandardUser".to_string(),
            user_sid: Some("S-1-12-1-111-222-333-444".to_string()),
            components: Components::default(),
            dry_run: false,
            no_stop_existing: false,
            force_vcredist: false,
            target_standard_user: true,
        };
        let err = install_backend(&opts, &log).unwrap_err().to_string();
        assert!(err.contains("standard (non-administrator)"), "{err}");
        assert!(
            !non_existent_backend.exists(),
            "standard-user bail must happen before create_dir_all(&opts.backend_dir)"
        );
        drop(log);
        let _ = std::fs::remove_dir_all(&temp);
    }
}
