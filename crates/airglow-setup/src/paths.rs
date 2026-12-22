//! Canonical paths shared by the helper and Airglow itself.

use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};

use crate::{
    BACKEND_MANIFEST_NAME, HELPER_PACK_ASSET, LHM_DIR_NAME, OPENRGB_DIR_NAME,
    win::{
        has_any_reparse_point, has_forbidden_device_prefix, normalize_windows_path,
        program_files_dir, program_files_x86_dir, resolve_deepest_existing_final_path,
        windows_directory,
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

/// Validates `--log-file` and `--result-file` paths in elevated non-dry-run mode so a
/// caller cannot direct elevated writes or rotations into Windows, Program Files, device
/// namespaces, or 8.3 short-name aliases of forbidden roots.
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
    if has_any_reparse_point(path) {
        bail!(
            "Refusing elevated output file path involving a symlink/junction: {}",
            path.display()
        );
    }
    let mut forbidden = vec![windows_directory(), program_files_dir()];
    if let Some(x86) = program_files_x86_dir() {
        forbidden.push(x86);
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
    // Windows 8.3 short names (e.g. C:\PROGRA~1\...) and redirected volumes.
    let Some(final_path) = resolve_deepest_existing_final_path(path) else {
        bail!(
            "Refusing elevated output file path whose ancestor could not be verified: {}",
            path.display()
        );
    };
    let final_norm = normalize_windows_path(&final_path.to_string_lossy());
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
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"))
}

pub fn app_data() -> PathBuf {
    std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Public"))
}

/// `%LOCALAPPDATA%\Airglow` — logs, result files and the portable helper-pack cache.
pub fn user_airglow_dir() -> PathBuf {
    local_app_data().join("Airglow")
}

pub fn default_log_file() -> PathBuf {
    user_airglow_dir().join("setup.log")
}

pub fn default_result_file() -> PathBuf {
    user_airglow_dir().join("setup-result.json")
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

/// Account passed to the sign-in tasks. `USERDOMAIN\USERNAME` is the form Task
/// Scheduler expects and works for both local and domain accounts.
pub fn default_user() -> String {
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
    fn manifest_path_is_inside_backend() {
        let p = backend_manifest_path(Path::new(r"C:\Program Files\Airglow\Backend"));
        assert_eq!(
            p,
            Path::new(r"C:\Program Files\Airglow\Backend\backend.json")
        );
    }

    #[test]
    fn default_user_has_domain_separator_when_available() {
        let user = default_user();
        assert!(!user.is_empty());
        if let (Ok(u), Ok(d)) = (std::env::var("USERNAME"), std::env::var("USERDOMAIN"))
            && !u.is_empty()
            && !d.is_empty()
        {
            assert_eq!(user, format!("{d}\\{u}"));
        }
    }

    #[test]
    fn elevated_backend_dir_containment_rejects_escape_and_user_dirs() {
        let valid = canonical_default_backend_dir();
        assert!(validate_elevated_backend_dir(&valid).is_ok());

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
        assert!(validate_elevated_output_file(&default_log_file()).is_ok());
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
}
