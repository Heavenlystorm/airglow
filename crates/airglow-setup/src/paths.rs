//! Canonical paths shared by the helper and Airglow itself.

use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};

use crate::{
    BACKEND_MANIFEST_NAME, HELPER_PACK_ASSET, LHM_DIR_NAME, OPENRGB_DIR_NAME,
    args::Args,
    win::{
        create_admin_only_temp_dir, current_token_user_name, current_user_sid,
        expand_system_root_vars, final_path_of_existing_dir, has_any_reparse_point,
        has_forbidden_device_prefix, is_elevated, is_reparse_point, known_local_app_data_dir,
        known_program_data_dir, known_roaming_app_data_dir, normalize_windows_path,
        profile_image_path_for_sid, program_files_dir, program_files_x86_dir, read_hklm_string,
        reject_reparse_points_for_write, resolve_deepest_existing_final_path, resolve_user_sid,
        system_drive_prefix, windows_directory,
    },
};

/// Canonical `%ProgramFiles%\Airglow` directory (backed by HKLM `ProgramFilesDir` on
/// Windows, never overridden by user environment variables).
pub fn program_files_airglow_dir() -> PathBuf {
    program_files_dir().join("Airglow")
}

/// Canonical `%ProgramFiles%\Airglow\Backend` folder (ignoring `AIRGLOW_BACKEND_DIR`).
pub fn canonical_default_backend_dir() -> PathBuf {
    program_files_airglow_dir().join("Backend")
}

/// Overridable managed-backend folder. The default is machine-wide so the elevated
/// sign-in tasks never execute binaries from a user-writable directory.
pub fn default_backend_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("AIRGLOW_BACKEND_DIR") {
        let dir = PathBuf::from(dir);
        if !dir.as_os_str().is_empty() {
            return dir;
        }
    }
    canonical_default_backend_dir()
}

/// Resolve every dry-run destination before even an early payload error can write
/// to the installed app's setup log or result file. Never inherit AIRGLOW_BACKEND_DIR.
pub fn prepare_dry_run_outputs(args: &mut Args) -> Result<Option<PathBuf>> {
    if !args.dry_run {
        return Ok(None);
    }

    let outputs = [
        args.backend_dir.as_deref(),
        args.log_file.as_deref(),
        args.result_file.as_deref(),
        args.summary_file.as_deref(),
    ];
    for path in outputs.into_iter().flatten() {
        validate_dry_run_output(path)?;
    }
    if outputs.iter().all(Option::is_some) {
        return Ok(None);
    }

    if !is_elevated() {
        validate_dry_run_output(&std::env::temp_dir())?;
    }
    let root = create_admin_only_temp_dir("airglow-dry-run")?;
    args.backend_dir.get_or_insert_with(|| root.join("backend"));
    args.log_file.get_or_insert_with(|| root.join("setup.log"));
    args.result_file
        .get_or_insert_with(|| root.join("setup-result.json"));
    args.summary_file
        .get_or_insert_with(|| root.join("summary.txt"));
    Ok(Some(root))
}

/// Real backends, including custom ones, live under Program Files\Airglow.
/// Check the resolved ancestor too so Windows short names cannot alias that tree.
fn validate_dry_run_output(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty() {
        bail!("A dry-run output path cannot be empty.");
    }
    let absolute = std::path::absolute(path)?;
    reject_reparse_points_for_write(&absolute)?;
    let Some(resolved) = resolve_deepest_existing_final_path(&absolute) else {
        bail!("Could not verify dry-run output path {}.", path.display());
    };
    let mut protected = vec![program_files_airglow_dir()];
    if let Some(dir) = final_path_of_existing_dir(&program_files_dir()) {
        protected.push(dir.join("Airglow"));
    }
    for candidate in [path, &absolute, &resolved] {
        let normalized = normalize_windows_path(&candidate.to_string_lossy());
        if path_is_within_forbidden_roots(&normalized, &protected).is_some() {
            bail!(
                "Choose a dry-run output outside the managed Airglow folder: {}",
                path.display()
            );
        }
    }
    Ok(())
}

/// Returns true when `path` is lexically inside the HKLM-authoritative Program Files
/// directories with no `.` / `..` traversal components.
pub fn is_under_program_files(path: &Path) -> bool {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return false;
    }
    let norm = normalize_windows_path(&path.to_string_lossy());
    let mut roots = vec![program_files_dir()];
    if let Some(x86) = program_files_x86_dir() {
        roots.push(x86);
    }
    roots.into_iter().any(|root| {
        let r = normalize_windows_path(&root.to_string_lossy());
        !r.is_empty() && norm.starts_with(&format!("{r}\\"))
    })
}

/// Validates that an elevated backend directory resolves strictly inside
/// `%ProgramFiles%\Airglow` without `..` traversal or NTFS reparse points.
pub fn validate_elevated_backend_dir(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute() {
        bail!(
            "Refusing relative backend folder in elevated mode: {}",
            path.display()
        );
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        bail!(
            "Refusing backend folder containing '.' or '..' in elevated mode: {}",
            path.display()
        );
    }
    let root = program_files_airglow_dir();
    let root_norm = normalize_windows_path(&root.to_string_lossy());
    let path_norm = normalize_windows_path(&path.to_string_lossy());
    if !path_norm.starts_with(&format!("{root_norm}\\")) {
        bail!(
            "Refusing elevated backend folder outside {}: {} (use --dry-run for custom paths)",
            root.display(),
            path.display()
        );
    }
    if has_any_reparse_point(&root) || has_any_reparse_point(path) {
        bail!(
            "Refusing elevated backend folder involving a symlink/junction: {}",
            path.display()
        );
    }
    Ok(path.to_path_buf())
}

fn path_is_within_forbidden_roots<'a>(norm: &str, forbidden: &'a [PathBuf]) -> Option<&'a PathBuf> {
    forbidden.iter().find(|root| {
        let r = normalize_windows_path(&root.to_string_lossy());
        !r.is_empty() && (norm == r || norm.starts_with(&format!("{r}\\")))
    })
}

/// Collects all candidate `%ProgramData%` directories (from HKLM `ProfileList`,
/// `SHGetKnownFolderPath(FOLDERID_ProgramData)`, `%ProgramData%`, and `<SystemDrive>\ProgramData`).
pub fn program_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if !p.as_os_str().is_empty() && p.is_absolute() {
            let n = normalize_windows_path(&p.to_string_lossy());
            if !n.is_empty()
                && !dirs
                    .iter()
                    .any(|existing: &PathBuf| normalize_windows_path(&existing.to_string_lossy()) == n)
            {
                dirs.push(p);
            }
        }
    };
    if let Some(raw) = read_hklm_string(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList",
        "ProgramData",
        false,
    ) {
        let expanded = expand_system_root_vars(raw.trim());
        if !expanded.is_empty() {
            push_unique(PathBuf::from(expanded));
        }
    }
    if let Some(known) = known_program_data_dir() {
        push_unique(known);
    }
    for var in ["ProgramData", "ALLUSERSPROFILE"] {
        if let Some(p) = env_path(var) {
            push_unique(p);
        }
    }
    push_unique(PathBuf::from(format!("{}\\ProgramData", system_drive_prefix())));
    push_unique(PathBuf::from(r"C:\ProgramData"));
    dirs
}

/// Returns true when `path` is a drive/UNC root itself (e.g. `C:\`, `\\server\share`) or
/// a file placed directly in a drive/UNC root with no subdirectory (e.g. `C:\evil.log`).
fn is_drive_root_or_direct_root_file(path: &Path) -> bool {
    let normal_count = path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    normal_count < 2
}

/// Validates `--log-file` and `--result-file` paths in elevated non-dry-run mode so a
/// caller cannot direct elevated writes or rotations into Windows, Program Files,
/// ProgramData, drive roots, device namespaces, or 8.3 short-name aliases of forbidden roots.
pub fn validate_elevated_output_file(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        bail!(
            "Refusing relative output file path in elevated mode: {}",
            path.display()
        );
    }
    if has_forbidden_device_prefix(path) {
        bail!(
            "Refusing device or verbatim namespace output file path in elevated mode: {}",
            path.display()
        );
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        bail!(
            "Refusing output file path containing '.' or '..' in elevated mode: {}",
            path.display()
        );
    }
    if is_drive_root_or_direct_root_file(path) {
        bail!(
            "Refusing elevated output file path at drive or share root: {}",
            path.display()
        );
    }
    reject_reparse_points_for_write(path)?;

    let mut base_forbidden = vec![windows_directory(), program_files_dir()];
    if let Some(x86) = program_files_x86_dir() {
        base_forbidden.push(x86);
    }
    base_forbidden.extend(program_data_dirs());
    let mut forbidden = Vec::with_capacity(base_forbidden.len() * 2);
    for dir in base_forbidden {
        if let Some(fin) = final_path_of_existing_dir(&dir) {
            forbidden.push(fin);
        }
        forbidden.push(dir);
    }

    let norm = normalize_windows_path(&path.to_string_lossy());
    if let Some(root) = path_is_within_forbidden_roots(&norm, &forbidden) {
        bail!(
            "Refusing elevated output file path inside system directory {}: {}",
            root.display(),
            path.display()
        );
    }
    // Resolve the deepest existing ancestor via GetFinalPathNameByHandleW to catch
    // Windows 8.3 short names (e.g. C:\PROGRA~1\..., C:\PROGRA~3\...) and redirected volumes.
    let Some(final_path) = resolve_deepest_existing_final_path(path) else {
        bail!(
            "Refusing elevated output file path whose ancestor could not be verified: {}",
            path.display()
        );
    };
    let final_norm = normalize_windows_path(&final_path.to_string_lossy());
    if is_drive_root_or_direct_root_file(&final_path) {
        bail!(
            "Refusing elevated output file path resolving to drive or share root: {}",
            path.display()
        );
    }
    if let Some(root) = path_is_within_forbidden_roots(&final_norm, &forbidden) {
        bail!(
            "Refusing elevated output file path resolving inside system directory {}: {}",
            root.display(),
            path.display()
        );
    }
    Ok(())
}

/// Validates a backend directory before elevated recursive deletion on `--uninstall`.
/// Requires containment under `%ProgramFiles%\Airglow` AND either the canonical default
/// path or recognizable Airglow backend contents (`backend.json`, LHM, or OpenRGB).
pub fn validate_uninstall_backend_dir(path: &Path) -> Result<()> {
    validate_elevated_backend_dir(path)?;
    if !path.exists() {
        return Ok(());
    }
    let default_norm = normalize_windows_path(&canonical_default_backend_dir().to_string_lossy());
    let path_norm = normalize_windows_path(&path.to_string_lossy());
    if path_norm == default_norm {
        return Ok(());
    }
    let has_marker = backend_manifest_path(path).is_file()
        || path.join(LHM_DIR_NAME).is_dir()
        || path.join(OPENRGB_DIR_NAME).is_dir();
    if !has_marker {
        bail!(
            "Refusing to delete {} because it does not look like an Airglow managed backend folder.",
            path.display()
        );
    }
    Ok(())
}

pub fn local_app_data() -> PathBuf {
    env_path("LOCALAPPDATA")
        .or_else(known_local_app_data_dir)
        .or_else(|| {
            current_user_sid()
                .and_then(|sid| profile_image_path_for_sid(&sid))
                .map(|p| p.join("AppData").join("Local"))
        })
        .or_else(|| env_path("USERPROFILE").map(|p| p.join("AppData").join("Local")))
        .unwrap_or_else(|| windows_directory().join("Temp"))
}

pub fn app_data() -> PathBuf {
    env_path("APPDATA")
        .or_else(known_roaming_app_data_dir)
        .or_else(|| {
            current_user_sid()
                .and_then(|sid| profile_image_path_for_sid(&sid))
                .map(|p| p.join("AppData").join("Roaming"))
        })
        .or_else(|| env_path("USERPROFILE").map(|p| p.join("AppData").join("Roaming")))
        .unwrap_or_else(|| windows_directory().join("Temp"))
}

/// `%LOCALAPPDATA%\Airglow` — logs, result files and the portable helper-pack cache.
pub fn user_airglow_dir() -> PathBuf {
    local_app_data().join("Airglow")
}

/// Resolves `<ProfileImagePath>\AppData\Local\Airglow` for `target_sid` when running
/// elevated under a different user token (Over-The-Shoulder UAC / `runas`) and that
/// `Airglow` directory already exists cleanly on disk; otherwise returns [`user_airglow_dir`].
pub fn user_airglow_dir_for_sid(target_sid: Option<&str>) -> PathBuf {
    if is_elevated()
        && let Some(raw_sid) = target_sid
        && let Some(resolved_sid) = resolve_user_sid(raw_sid)
        && current_user_sid()
            .as_deref()
            .is_none_or(|cur| !cur.eq_ignore_ascii_case(&resolved_sid))
        && let Some(profile) = profile_image_path_for_sid(&resolved_sid)
    {
        let candidate = profile.join("AppData").join("Local").join("Airglow");
        if candidate.is_dir() && !is_reparse_point(&candidate) {
            return candidate;
        }
    }
    user_airglow_dir()
}

pub fn default_log_file() -> PathBuf {
    user_airglow_dir().join("setup.log")
}

pub fn default_log_file_for_sid(target_sid: Option<&str>) -> PathBuf {
    user_airglow_dir_for_sid(target_sid).join("setup.log")
}

pub fn default_result_file() -> PathBuf {
    user_airglow_dir().join("setup-result.json")
}

pub fn default_result_file_for_sid(target_sid: Option<&str>) -> PathBuf {
    user_airglow_dir_for_sid(target_sid).join("setup-result.json")
}

/// Folder where the downloaded helper pack is unpacked and run from.
pub fn helper_pack_dir() -> PathBuf {
    user_airglow_dir().join("helper-pack")
}

/// Folder where the downloaded helper-pack zip is cached.
pub fn helper_pack_cache_dir() -> PathBuf {
    user_airglow_dir().join("setup-cache")
}

pub fn helper_pack_zip_path() -> PathBuf {
    helper_pack_cache_dir().join(HELPER_PACK_ASSET)
}

pub fn backend_manifest_path(backend_dir: &Path) -> PathBuf {
    backend_dir.join(BACKEND_MANIFEST_NAME)
}

pub fn current_exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Account passed to the sign-in tasks. Resolves `DOMAIN\User` directly from the current
/// process token (`LookupAccountSidW` on `TokenUser`, falling back to `GetUserNameW` and
/// environment variables) so it cannot be spoofed or drop to `"."` when `USERNAME` is unset.
pub fn default_user() -> String {
    if let Some((domain, user)) = current_token_user_name()
        && !user.is_empty()
    {
        return match domain {
            Some(d) if !d.is_empty() => format!("{d}\\{user}"),
            _ => user,
        };
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    if user.is_empty() {
        return ".".to_string();
    }
    if domain.is_empty() {
        user
    } else {
        format!("{domain}\\{user}")
    }
}

pub fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dry_run_uses_one_fresh_directory_per_check() {
        let mut previous = None;
        for _ in 0..2 {
            let mut args = Args::parse(["--install", "--dry-run"]).unwrap();
            let root = prepare_dry_run_outputs(&mut args).unwrap().unwrap();
            assert_ne!(previous.as_ref(), Some(&root));
            assert_eq!(args.backend_dir, Some(root.join("backend")));
            assert_eq!(args.log_file, Some(root.join("setup.log")));
            assert_eq!(args.result_file, Some(root.join("setup-result.json")));
            assert_eq!(args.summary_file, Some(root.join("summary.txt")));
            // Only the fresh, empty test folder exists. No backend has run.
            std::fs::remove_dir(&root).unwrap();
            previous = Some(root);
        }
    }

    #[test]
    fn dry_run_preserves_explicit_outputs_and_isolates_the_rest() {
        let scratch = std::env::temp_dir().join("airglow-explicit-check");
        let mut args = Args::parse(["--install", "--dry-run", "--no-elevate"]).unwrap();
        args.backend_dir = Some(scratch.join("custom-backend"));
        args.log_file = Some(scratch.join("custom.log"));
        let root = prepare_dry_run_outputs(&mut args).unwrap().unwrap();
        assert_eq!(args.backend_dir, Some(scratch.join("custom-backend")));
        assert_eq!(args.log_file, Some(scratch.join("custom.log")));
        assert_eq!(args.result_file, Some(root.join("setup-result.json")));
        assert_eq!(args.summary_file, Some(root.join("summary.txt")));
        std::fs::remove_dir(&root).unwrap();

        args.result_file = Some(scratch.join("custom.json"));
        args.summary_file = Some(scratch.join("custom.txt"));
        assert!(prepare_dry_run_outputs(&mut args).unwrap().is_none());
        assert_eq!(args.result_file, Some(scratch.join("custom.json")));
        assert_eq!(args.summary_file, Some(scratch.join("custom.txt")));
    }

    #[test]
    fn dry_run_rejects_managed_paths_before_creating_any_outputs() {
        let managed = canonical_default_backend_dir();
        let mut args = Args::parse(["--install", "--dry-run"]).unwrap();
        for path in [
            managed.clone(),
            managed.join("OpenRGB"),
            program_files_airglow_dir(),
            program_files_dir().join("AIRGLOW").join("backend"),
        ] {
            args.backend_dir = Some(path);
            assert!(prepare_dry_run_outputs(&mut args).is_err());
            assert!(args.log_file.is_none());
        }
        for flag in ["--log-file", "--result-file", "--summary-file"] {
            let output = managed.join("backend.json");
            let mut args =
                Args::parse(["--install", "--dry-run", flag, &output.to_string_lossy()]).unwrap();
            assert!(prepare_dry_run_outputs(&mut args).is_err());
            assert!(args.backend_dir.is_none());
        }
    }

    #[test]
    fn real_install_keeps_its_normal_paths() {
        let mut args = Args::parse(["--install"]).unwrap();
        assert!(prepare_dry_run_outputs(&mut args).unwrap().is_none());
        assert!(args.backend_dir.is_none());
        assert!(args.log_file.is_none());
        assert!(args.result_file.is_none());
        assert!(args.summary_file.is_none());
    }

    #[test]
    fn manifest_path_is_inside_backend() {
        let backend = std::env::temp_dir().join("Airglow").join("Backend");
        let path = backend_manifest_path(&backend);
        assert_eq!(path.parent(), Some(backend.as_path()));
        assert_eq!(path.file_name().unwrap(), "backend.json");
    }

    #[cfg(windows)]
    #[test]
    fn default_user_has_domain_separator_when_available() {
        let user = default_user();
        assert!(!user.is_empty());
        assert_ne!(user, ".");
        if let Some((Some(d), u)) = current_token_user_name() {
            assert_eq!(user, format!("{d}\\{u}"));
        }
    }

    #[test]
    fn elevated_backend_dir_containment_rejects_escape_and_user_dirs() {
        // Only a Windows host can resolve an authoritative Program Files path.
        #[cfg(windows)]
        assert!(validate_elevated_backend_dir(&canonical_default_backend_dir()).is_ok());
        #[cfg(not(windows))]
        assert!(validate_elevated_backend_dir(&std::env::temp_dir().join("Backend")).is_err());

        // Reject user-writable paths, parent folder itself, traversal, and relative paths.
        assert!(validate_elevated_backend_dir(&program_files_airglow_dir()).is_err());
        assert!(validate_elevated_backend_dir(Path::new(r"C:\Users\Public\Airglow")).is_err());
        assert!(
            validate_elevated_backend_dir(&program_files_airglow_dir().join("..").join("Other"))
                .is_err()
        );
        assert!(validate_elevated_backend_dir(Path::new("Backend")).is_err());
    }

    #[test]
    fn elevated_output_file_rejects_system_roots_and_traversal() {
        #[cfg(windows)]
        assert!(validate_elevated_output_file(&default_log_file()).is_ok());
        #[cfg(not(windows))]
        assert!(validate_elevated_output_file(&std::env::temp_dir().join("..").join("evil.log")).is_err());
        assert!(validate_elevated_output_file(&windows_directory().join("System32\\evil.log")).is_err());
        assert!(validate_elevated_output_file(&program_files_dir().join("evil.json")).is_err());
        assert!(validate_elevated_output_file(Path::new("relative.log")).is_err());
        assert!(
            validate_elevated_output_file(&user_airglow_dir().join("..").join("evil.log")).is_err()
        );
        assert!(validate_elevated_output_file(Path::new(r"\\.\C:\Windows\sub\x.log")).is_err());
        assert!(validate_elevated_output_file(Path::new("//./C:/Windows/sub/x.log")).is_err());
        assert!(
            validate_elevated_output_file(Path::new(
                r"\\?\GLOBALROOT\Device\HarddiskVolume3\Windows\x.log"
            ))
            .is_err()
        );
        assert!(
            validate_elevated_output_file(Path::new(
                r"\\?\Volume{00000000-0000-0000-0000-000000000000}\Windows\sub\x.log"
            ))
            .is_err()
        );
        assert!(
            validate_elevated_output_file(Path::new(r"\\?\UNC\localhost\C$\Windows\sub\x.log"))
                .is_err()
        );
        if Path::new(r"C:\PROGRA~1").exists() {
            assert!(
                validate_elevated_output_file(Path::new(r"C:\PROGRA~1\airglow-nonexistent\x.log"))
                    .is_err()
            );
        }
    }

    #[test]
    fn elevated_output_file_rejects_program_data_and_drive_roots() {
        for pd in program_data_dirs() {
            assert!(validate_elevated_output_file(&pd.join("Airglow\\setup.log")).is_err());
        }
        if Path::new(r"C:\PROGRA~3").exists() {
            assert!(
                validate_elevated_output_file(Path::new(r"C:\PROGRA~3\Airglow\setup.log")).is_err()
            );
        }
        assert!(validate_elevated_output_file(Path::new(r"C:\")).is_err());
        assert!(validate_elevated_output_file(Path::new(r"C:\evil.log")).is_err());
        assert!(validate_elevated_output_file(Path::new(r"\\localhost\C$\evil.log")).is_err());
        assert!(
            validate_elevated_output_file(&std::env::temp_dir().join("airglow-backend-summary.txt"))
                .is_ok()
        );
    }

    #[test]
    fn local_and_roaming_app_data_never_fallback_to_users_public() {
        let public = normalize_windows_path(r"C:\Users\Public");
        assert_ne!(
            normalize_windows_path(&local_app_data().to_string_lossy()),
            public
        );
        assert_ne!(
            normalize_windows_path(&app_data().to_string_lossy()),
            public
        );
    }
}
