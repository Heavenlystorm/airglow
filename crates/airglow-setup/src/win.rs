//! Windows-specific plumbing: elevation, process control, version metadata,
//! registry/account queries, and loopback readiness probes.

use std::cmp::Ordering;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Structured elevation failure so callers can distinguish UAC cancellation from
/// policy/antivirus/launch errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElevationError {
    Cancelled(String),
    Failed(String),
}

impl ElevationError {
    pub fn message(&self) -> &str {
        match self {
            Self::Cancelled(msg) | Self::Failed(msg) => msg,
        }
    }

    pub fn into_message(self) -> String {
        match self {
            Self::Cancelled(msg) | Self::Failed(msg) => msg,
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled(_))
    }
}

/// Restricts subsequent dynamic DLL loads (including delay-loaded and COM DLLs) to
/// `%SystemRoot%\System32`. Combined with `/DEPENDENTLOADFLAG:0x800` for static imports,
/// this prevents DLL search-order hijacking from user-writable folders.
pub fn harden_dll_search_order() {
    #[cfg(windows)]
    {
        const LOAD_LIBRARY_SEARCH_SYSTEM32: u32 = 0x0000_0800;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetDefaultDllDirectories(directory_flags: u32) -> i32;
        }
        // SAFETY: Constant flag, no pointers; best-effort hardening called before dynamic loads.
        unsafe {
            let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
        }
    }
}

#[cfg(windows)]
fn is_redirected_file_type(file_type: u32) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_DISK, FILE_TYPE_PIPE};
    matches!(file_type, FILE_TYPE_PIPE | FILE_TYPE_DISK)
}

/// Attaches to the parent console on Windows so GUI-subsystem CLI invocations
/// (`--help`, `--version`, `--status`) still print to PowerShell / cmd.exe,
/// while preserving any pre-existing redirected pipe/file handles (`| ConvertFrom-Json`, `> out.json`).
pub fn attach_parent_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
        use windows_sys::Win32::Storage::FileSystem::GetFileType;
        use windows_sys::Win32::System::Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
            STD_OUTPUT_HANDLE, SetStdHandle,
        };

        unsafe fn redirected_std_handle(which: u32) -> Option<HANDLE> {
            // SAFETY: Standard handle query has no pointer preconditions.
            let h = unsafe { GetStdHandle(which) };
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                return None;
            }
            // SAFETY: `GetFileType` returns `FILE_TYPE_UNKNOWN` on invalid handles without UB.
            let kind = unsafe { GetFileType(h) };
            is_redirected_file_type(kind).then_some(h)
        }

        // SAFETY: Best-effort console attachment; pre-existing pipe/file handles are restored afterwards.
        unsafe {
            let saved_out = redirected_std_handle(STD_OUTPUT_HANDLE);
            let saved_err = redirected_std_handle(STD_ERROR_HANDLE);
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            if let Some(h) = saved_out {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            }
            if let Some(h) = saved_err {
                let _ = SetStdHandle(STD_ERROR_HANDLE, h);
            }
        }
    }
}

/// Resolves the Windows `System32` directory via `GetSystemDirectoryW` so elevated
/// helpers never execute search-order-hijacked system utilities from a user-writable folder.
pub fn system_directory() -> PathBuf {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
        let mut buf = vec![0u16; 260];
        // SAFETY: Buffer length matches `buf.len()`; if truncated, we resize to the required length.
        unsafe {
            let len = GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) as usize;
            if len > 0 && len < buf.len() {
                return PathBuf::from(String::from_utf16_lossy(&buf[..len]));
            }
            if len >= buf.len() {
                buf.resize(len + 1, 0);
                let len2 = GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) as usize;
                if len2 > 0 && len2 < buf.len() {
                    return PathBuf::from(String::from_utf16_lossy(&buf[..len2]));
                }
            }
        }
    }
    if let Some(root) = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR")) {
        let p = PathBuf::from(root);
        if !p.as_os_str().is_empty() {
            return p.join("System32");
        }
    }
    PathBuf::from(r"C:\Windows\System32")
}

/// Resolves the Windows directory (`C:\Windows`) from `GetSystemDirectoryW`'s parent
/// so elevated staging paths cannot be redirected via `%SystemRoot%` / `%WINDIR%`.
pub fn windows_directory() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(parent) = system_directory().parent()
            && !parent.as_os_str().is_empty()
        {
            return parent.to_path_buf();
        }
        PathBuf::from(r"C:\Windows")
    }
    #[cfg(not(windows))]
    {
        if let Some(root) = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR")) {
            let p = PathBuf::from(root);
            if !p.as_os_str().is_empty() {
                return p;
            }
        }
        PathBuf::from(r"C:\Windows")
    }
}

/// Resolves the 64-bit Program Files directory from HKLM (immune to `%ProgramFiles%`
/// env-var spoofing on Windows).
pub fn program_files_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = read_hklm_string(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion",
            "ProgramFilesDir",
            false,
        ) {
            let trimmed = dir.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        PathBuf::from(r"C:\Program Files")
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("ProgramFiles")
            .or_else(|| std::env::var_os("ProgramW6432"))
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
    }
}

/// Resolves the 32-bit Program Files (x86) directory from HKLM (immune to env-var spoofing).
pub fn program_files_x86_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        read_hklm_string(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion",
            "ProgramFilesDir (x86)",
            false,
        )
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("ProgramFiles(x86)")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
    }
}

#[cfg(windows)]
fn known_folder_path(rfid: *const windows_sys::core::GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;

    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: `rfid` points to a static KNOWNFOLDERID; `raw` is freed via `CoTaskMemFree` on success.
    unsafe {
        let hr = SHGetKnownFolderPath(rfid, 0, std::ptr::null_mut(), &mut raw);
        if hr != 0 || raw.is_null() {
            if !raw.is_null() {
                CoTaskMemFree(raw.cast());
            }
            return None;
        }
        let text = wide_ptr_to_string(raw);
        CoTaskMemFree(raw.cast());
        let trimmed = text.trim();
        (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
    }
}

/// Resolves the current token's `FOLDERID_LocalAppData` via `SHGetKnownFolderPath`.
pub fn known_local_app_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::FOLDERID_LocalAppData;
        known_folder_path(&FOLDERID_LocalAppData)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Resolves the current token's `FOLDERID_RoamingAppData` via `SHGetKnownFolderPath`.
pub fn known_roaming_app_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::FOLDERID_RoamingAppData;
        known_folder_path(&FOLDERID_RoamingAppData)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Resolves `FOLDERID_ProgramData` via `SHGetKnownFolderPath`.
pub fn known_program_data_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::FOLDERID_ProgramData;
        known_folder_path(&FOLDERID_ProgramData)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// System drive prefix (e.g. `C:`) derived from `windows_directory()`.
pub fn system_drive_prefix() -> String {
    let win = windows_directory();
    let s = win.to_string_lossy();
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        s[..2].to_string()
    } else {
        "C:".to_string()
    }
}

/// Expands `%SystemDrive%`, `%SystemRoot%`, and `%windir%` from `windows_directory()`
/// first (immune to wiped or spoofed user env vars), then expands remaining `%VAR%`s.
pub fn expand_system_root_vars(raw: &str) -> String {
    let sys_root = windows_directory().to_string_lossy().into_owned();
    let sys_drive = system_drive_prefix();
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                if name.eq_ignore_ascii_case("SystemDrive") {
                    out.push_str(&sys_drive);
                } else if name.eq_ignore_ascii_case("SystemRoot")
                    || name.eq_ignore_ascii_case("windir")
                {
                    out.push_str(&sys_root);
                } else if let Ok(val) = std::env::var(name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(name);
                    out.push('%');
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Resolves the machine's `C:\Users` profiles root from HKLM `ProfileList\ProfilesDirectory`.
pub fn profiles_directory() -> PathBuf {
    if let Some(raw) = read_hklm_string(
        r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList",
        "ProfilesDirectory",
        false,
    ) {
        let expanded = expand_system_root_vars(raw.trim());
        if !expanded.is_empty() {
            return PathBuf::from(expanded);
        }
    }
    PathBuf::from(format!("{}\\Users", system_drive_prefix()))
}

/// Resolves a user SID's profile directory from `HKLM\...\ProfileList\<SID>\ProfileImagePath`.
pub fn profile_image_path_for_sid(sid: &str) -> Option<PathBuf> {
    let trimmed = sid.trim();
    if (!trimmed.starts_with("S-1-") && !trimmed.starts_with("s-1-"))
        || trimmed.contains(['\\', '/'])
    {
        return None;
    }
    let raw = read_hklm_string(
        &format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{trimmed}"),
        "ProfileImagePath",
        false,
    )?;
    let expanded = expand_system_root_vars(raw.trim());
    (!expanded.is_empty()).then(|| PathBuf::from(expanded))
}

/// Creates a new directory with an explicit protected SDDL DACL (`SE_DACL_PROTECTED`),
/// blocking inherited ACEs from parent folders like `C:\Windows\Temp`.
pub fn create_protected_dir_with_sddl(path: &Path, sddl: &str) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| anyhow::anyhow!("create parent {}: {e}", parent.display()))?;
        }
        let sddl_wide = to_wide(OsStr::new(sddl));
        let path_wide = to_wide(path.as_os_str());
        // SAFETY: `sd` is allocated by Win32 and always freed via `LocalFree` after `CreateDirectoryW`.
        unsafe {
            let mut sd = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl_wide.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                std::ptr::null_mut(),
            ) == 0
                || sd.is_null()
            {
                let err = GetLastError();
                anyhow::bail!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed ({err})");
            }
            let sa = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let created = CreateDirectoryW(path_wide.as_ptr(), &sa);
            let err = if created == 0 { GetLastError() } else { 0 };
            LocalFree(sd);
            if created == 0 {
                anyhow::bail!(
                    "CreateDirectoryW failed for {} (Windows error {err})",
                    path.display()
                );
            }
        }
        if is_reparse_point(path) {
            let _ = std::fs::remove_dir(path);
            anyhow::bail!(
                "Created staging directory {} unexpectedly has reparse attribute",
                path.display()
            );
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = sddl;
        std::fs::create_dir(path)
            .map_err(|e| anyhow::anyhow!("create {}: {e}", path.display()))
    }
}

/// Creates a brand-new admin-only temporary staging directory:
/// - When elevated: under `%SystemRoot%\Temp` with protected DACL `D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)`
///   so `BUILTIN\Users:(CI)(WD,AD)` is NOT inherited from `C:\Windows\Temp`.
/// - When non-elevated (tests / dry-run): under `std::env::temp_dir()` with a protected DACL
///   granting access only to `SYSTEM`, `Administrators`, and the current user SID.
pub fn create_admin_only_temp_dir(prefix: &str) -> anyhow::Result<PathBuf> {
    let base = if is_elevated() {
        windows_directory().join("Temp")
    } else {
        std::env::temp_dir()
    };
    let dir = base.join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        random_hex(12)
    ));
    let sddl = if is_elevated() {
        "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)".to_string()
    } else if let Some(sid) = current_user_sid() {
        format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{sid})")
    } else {
        "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)".to_string()
    };
    create_protected_dir_with_sddl(&dir, &sddl)?;
    Ok(dir)
}

/// Resolves a system executable under `%SystemRoot%\System32`.
pub fn system_exe(name: &str) -> PathBuf {
    system_directory().join(name)
}

/// Canonical fully qualified path to `schtasks.exe`.
pub fn schtasks_exe() -> PathBuf {
    system_exe("schtasks.exe")
}

/// Generates `byte_len` cryptographically random bytes encoded as lowercase hex.
pub fn random_hex(byte_len: usize) -> String {
    let mut bytes = vec![0u8; byte_len.max(1)];
    #[cfg(windows)]
    let filled = {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        // SAFETY: `bytes` is a valid mutable slice of length `bytes.len()`.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        status >= 0
    };
    #[cfg(not(windows))]
    let filled = false;
    if !filled {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let pid = u64::from(std::process::id());
        let seq = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
        let mut state = nanos ^ (pid.rotate_left(17)) ^ seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for slot in &mut bytes {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *slot = (state & 0xff) as u8;
        }
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Returns true when `path` exists on disk and carries `FILE_ATTRIBUTE_REPARSE_POINT`
/// (NTFS junction, mount point, or symlink).
pub fn is_reparse_point(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
        };
        let wide = to_wide(path.as_os_str());
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let attrs = unsafe { GetFileAttributesW(wide.as_ptr()) };
        attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        std::fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
    }
}

/// Returns true when `path` or any of its existing non-root ancestors is a reparse point
/// (NTFS junction, mount point, or symlink).
pub fn has_any_reparse_point(path: &Path) -> bool {
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor.parent().is_none() {
            continue;
        }
        if is_reparse_point(ancestor) {
            return true;
        }
    }
    false
}

/// Returns true when `path` uses a Windows device, GLOBALROOT, volume-GUID, or verbatim UNC
/// prefix (with either `\` or `/` separators, ASCII case-insensitive) that could bypass
/// lexical root comparisons.
pub fn has_forbidden_device_prefix(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let norm = raw.trim().replace('/', "\\").to_ascii_lowercase();
    norm.starts_with(r"\\.\")
        || norm.starts_with(r"\\?\globalroot\")
        || norm.starts_with(r"\\?\volume{")
        || norm.starts_with(r"\\?\unc\")
}

#[cfg(windows)]
unsafe fn get_final_path_by_handle(handle: *mut std::ffi::c_void) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS, VOLUME_NAME_GUID,
    };
    for vol_flag in [VOLUME_NAME_DOS, VOLUME_NAME_GUID] {
        let mut final_buf = vec![0u16; 512];
        let flags = FILE_NAME_NORMALIZED | vol_flag;
        // SAFETY: `final_buf` is sized as passed and grown if Win32 reports truncation.
        let mut len = unsafe {
            GetFinalPathNameByHandleW(
                handle,
                final_buf.as_mut_ptr(),
                final_buf.len() as u32,
                flags,
            )
        } as usize;
        if len >= final_buf.len() {
            final_buf.resize(len + 1, 0);
            // SAFETY: Resized buffer matches `final_buf.len()`.
            len = unsafe {
                GetFinalPathNameByHandleW(
                    handle,
                    final_buf.as_mut_ptr(),
                    final_buf.len() as u32,
                    flags,
                )
            } as usize;
        }
        if len > 0 && len < final_buf.len() {
            return Some(String::from_utf16_lossy(&final_buf[..len]));
        }
    }
    None
}

/// Resolves an existing directory (following volume mount points on it or above it)
/// to its canonical Win32 final path via `GetFinalPathNameByHandleW`.
pub fn final_path_of_existing_dir(dir: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

        let file = std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(0x7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .ok()?;
        // SAFETY: `file` owns the handle for the duration of the call.
        unsafe { get_final_path_by_handle(file.as_raw_handle()).map(PathBuf::from) }
    }
    #[cfg(not(windows))]
    {
        dir.exists().then(|| dir.to_path_buf())
    }
}

/// Finds the deepest trusted ancestor root above `path` (such as `%LOCALAPPDATA%`,
/// `%TEMP%`, or HKLM `ProfilesDirectory` `C:\Users`) so legitimate admin-configured
/// SSD volume mount points on `C:\Users` or `%LOCALAPPDATA%` do not reject valid files
/// inside `%LOCALAPPDATA%\Airglow`, while any symlink/junction at or below `Airglow`
/// (or inside `%TEMP%`) is still blocked.
fn trusted_ancestor_root_for(path: &Path) -> Option<PathBuf> {
    #[cfg(windows)]
    let path_str = full_long_path(path).unwrap_or_else(|| path.to_string_lossy().into_owned());
    #[cfg(not(windows))]
    let path_str = path.to_string_lossy().into_owned();
    let path_norm = normalize_windows_path(&path_str);
    if path_norm.is_empty() {
        return None;
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(lad) = known_local_app_data_dir() {
        candidates.push(lad.join("Temp"));
        candidates.push(lad);
    }
    if let Some(sid) = current_user_sid()
        && let Some(prof) = profile_image_path_for_sid(&sid)
    {
        let lad = prof.join("AppData").join("Local");
        candidates.push(lad.join("Temp"));
        candidates.push(lad);
    }
    candidates.push(profiles_directory());
    candidates.push(program_files_dir());
    candidates.push(windows_directory().join("Temp"));
    if !is_elevated() {
        candidates.push(std::env::temp_dir());
        if let Some(lad) = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            candidates.push(lad);
        }
    }

    // Forbidden targets that a user-controlled root must never resolve into.
    let mut forbidden_norms: Vec<String> = Vec::new();
    let win_dir = windows_directory();
    let win_temp_norm = normalize_windows_path(&win_dir.join("Temp").to_string_lossy());
    let pf_dir = program_files_dir();
    let pf_norm = normalize_windows_path(&pf_dir.to_string_lossy());
    for sys in [Some(win_dir), program_files_x86_dir(), known_program_data_dir()]
        .into_iter()
        .flatten()
    {
        forbidden_norms.push(normalize_windows_path(&sys.to_string_lossy()));
        if let Some(fin) = final_path_of_existing_dir(&sys) {
            forbidden_norms.push(normalize_windows_path(&fin.to_string_lossy()));
        }
    }

    let mut best: Option<(usize, PathBuf)> = None;
    for cand in candidates {
        if !cand.is_absolute() {
            continue;
        }
        #[cfg(windows)]
        let cand_str = full_long_path(&cand).unwrap_or_else(|| cand.to_string_lossy().into_owned());
        #[cfg(not(windows))]
        let cand_str = cand.to_string_lossy().into_owned();
        let cand_norm = normalize_windows_path(&cand_str);
        if cand_norm.is_empty() || !path_norm.starts_with(&format!("{cand_norm}\\")) {
            continue;
        }
        let Some(final_cand) = final_path_of_existing_dir(&cand) else {
            continue;
        };
        let final_cand_norm = normalize_windows_path(&final_cand.to_string_lossy());
        let is_win_temp = cand_norm == win_temp_norm;
        let is_pf = cand_norm == pf_norm;
        if !is_win_temp
            && !is_pf
            && forbidden_norms.iter().any(|f| {
                !f.is_empty() && (final_cand_norm == *f || final_cand_norm.starts_with(&format!("{f}\\")))
            })
        {
            continue;
        }
        if best.as_ref().is_none_or(|(len, _)| cand_norm.len() > *len) {
            best = Some((cand_norm.len(), PathBuf::from(cand_str)));
        }
    }
    best.map(|(_, p)| p)
}

fn reject_reparse_points_with_root(
    path: &Path,
    trusted_root: Option<&Path>,
) -> anyhow::Result<()> {
    if has_forbidden_device_prefix(path) {
        anyhow::bail!(
            "Refusing to write through device or verbatim namespace path: {}",
            path.display()
        );
    }
    let root_norm = trusted_root.map(|r| {
        #[cfg(windows)]
        let s = full_long_path(r).unwrap_or_else(|| r.to_string_lossy().into_owned());
        #[cfg(not(windows))]
        let s = r.to_string_lossy().into_owned();
        normalize_windows_path(&s)
    });
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor.parent().is_none() {
            continue;
        }
        if let Some(rn) = &root_norm {
            #[cfg(windows)]
            let anc_s =
                full_long_path(ancestor).unwrap_or_else(|| ancestor.to_string_lossy().into_owned());
            #[cfg(not(windows))]
            let anc_s = ancestor.to_string_lossy().into_owned();
            let anc_norm = normalize_windows_path(&anc_s);
            if anc_norm == *rn || rn.starts_with(&format!("{anc_norm}\\")) {
                break;
            }
        }
        if is_reparse_point(ancestor) {
            anyhow::bail!(
                "Refusing to write through reparse point / symlink path: {}",
                ancestor.display()
            );
        }
    }
    Ok(())
}

/// Rejects writing to `path` if it uses a forbidden device/verbatim prefix or if the file
/// itself or any untrusted ancestor directory is a reparse point (NTFS junction or symlink).
pub fn reject_reparse_points_for_write(path: &Path) -> anyhow::Result<()> {
    let trusted = trusted_ancestor_root_for(path);
    reject_reparse_points_with_root(path, trusted.as_deref())
}

/// Resolves the deepest existing ancestor of `path` via `GetFinalPathNameByHandleW`
/// (normalizing Windows 8.3 short names, `\\?\C:\`, etc. and rejecting untrusted reparse points),
/// then re-appends any non-existent trailing path components.
#[cfg(windows)]
pub fn resolve_deepest_existing_final_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, GetFileInformationByHandle,
    };

    let trusted = trusted_ancestor_root_for(path);
    let trusted_norm = trusted
        .as_ref()
        .map(|r| normalize_windows_path(&r.to_string_lossy()));

    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        let anc_long =
            full_long_path(ancestor).unwrap_or_else(|| ancestor.to_string_lossy().into_owned());
        let anc_norm = normalize_windows_path(&anc_long);
        let is_at_or_above_trusted = trusted_norm
            .as_ref()
            .is_some_and(|tn| anc_norm == *tn || tn.starts_with(&format!("{anc_norm}\\")));
        let flags = if is_at_or_above_trusted {
            FILE_FLAG_BACKUP_SEMANTICS
        } else {
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
        };
        match std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(0x7)
            .custom_flags(flags)
            .open(ancestor)
        {
            Ok(file) => {
                let handle = file.as_raw_handle();
                // SAFETY: `info` is plain data initialized to zero; `handle` is owned by `file`.
                let final_str = unsafe {
                    if !is_at_or_above_trusted {
                        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
                        if GetFileInformationByHandle(handle, &mut info) == 0 {
                            return None;
                        }
                        if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                            return None;
                        }
                    }
                    get_final_path_by_handle(handle)?
                };
                let mut resolved = PathBuf::from(final_str);
                if let Ok(suffix) = path.strip_prefix(ancestor)
                    && !suffix.as_os_str().is_empty()
                {
                    resolved.push(suffix);
                }
                return Some(resolved);
            }
            Err(e) if matches!(e.raw_os_error(), Some(2) | Some(3)) => continue,
            Err(_) => return None,
        }
    }
    None
}

#[cfg(not(windows))]
pub fn resolve_deepest_existing_final_path(path: &Path) -> Option<PathBuf> {
    Some(path.to_path_buf())
}

/// Resolves `path` to an absolute DOS path with 8.3 short names expanded (without
/// following NTFS junctions/symlinks).
#[cfg(windows)]
fn full_long_path(path: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFullPathNameW, GetLongPathNameW};
    let wide = to_wide(path.as_os_str());
    // SAFETY: Buffer sizes are checked and grown when the Win32 API requests more space.
    unsafe {
        let mut full_buf = vec![0u16; 512];
        let mut len = GetFullPathNameW(
            wide.as_ptr(),
            full_buf.len() as u32,
            full_buf.as_mut_ptr(),
            std::ptr::null_mut(),
        ) as usize;
        if len == 0 {
            return None;
        }
        if len >= full_buf.len() {
            full_buf.resize(len + 1, 0);
            len = GetFullPathNameW(
                wide.as_ptr(),
                full_buf.len() as u32,
                full_buf.as_mut_ptr(),
                std::ptr::null_mut(),
            ) as usize;
            if len == 0 || len >= full_buf.len() {
                return None;
            }
        }
        full_buf.truncate(len);
        full_buf.push(0);

        let mut long_buf = vec![0u16; 512];
        let mut long_len =
            GetLongPathNameW(full_buf.as_ptr(), long_buf.as_mut_ptr(), long_buf.len() as u32)
                as usize;
        if long_len >= long_buf.len() {
            long_buf.resize(long_len + 1, 0);
            long_len = GetLongPathNameW(
                full_buf.as_ptr(),
                long_buf.as_mut_ptr(),
                long_buf.len() as u32,
            ) as usize;
        }
        if long_len > 0 && long_len < long_buf.len() {
            Some(String::from_utf16_lossy(&long_buf[..long_len]))
        } else {
            Some(String::from_utf16_lossy(&full_buf[..len]))
        }
    }
}

#[cfg(windows)]
fn expected_final_path_with_root(
    expected_path: &Path,
    trusted_root: Option<&Path>,
) -> Option<String> {
    let expected_long = full_long_path(expected_path)?;
    if let Some(root) = trusted_root
        && let Some(root_long) = full_long_path(root)
        && let Some(root_final) = final_path_of_existing_dir(root)
    {
        let exp_norm = normalize_windows_path(&expected_long);
        let root_norm = normalize_windows_path(&root_long);
        let prefix = format!("{root_norm}\\");
        if exp_norm.starts_with(&prefix) {
            let exp_clean = expected_long.replace('/', "\\");
            let root_clean = root_long.replace('/', "\\");
            let root_trimmed = root_clean.trim_end_matches('\\');
            if exp_clean.len() > root_trimmed.len() {
                let rel = exp_clean[root_trimmed.len()..].trim_start_matches('\\');
                if !rel.is_empty() {
                    return Some(root_final.join(rel).to_string_lossy().into_owned());
                }
            }
        }
    }
    Some(expected_long)
}

/// Verifies that an already-opened file handle is not itself a reparse point and resolves
/// to the expected non-redirected path, closing the `GetFileAttributesW` -> `CreateFile`
/// TOCTOU gap while allowing canonicalized trusted volume mount points above the folder.
#[cfg(windows)]
pub(crate) fn verify_handle_no_reparse_with_root(
    file: &std::fs::File,
    expected_path: &Path,
    trusted_root: Option<&Path>,
) -> anyhow::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, GetFileInformationByHandle,
    };

    let handle = file.as_raw_handle();
    // SAFETY: `BY_HANDLE_FILE_INFORMATION` is plain data and `handle` is owned by `file`.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(handle, &mut info) == 0 {
            anyhow::bail!(
                "Could not verify file handle metadata for {}",
                expected_path.display()
            );
        }
        if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            anyhow::bail!(
                "Refusing to write to reparse point handle: {}",
                expected_path.display()
            );
        }
        if info.nNumberOfLinks > 1 {
            anyhow::bail!(
                "Refusing to write to hard-linked file ({} links): {}",
                info.nNumberOfLinks,
                expected_path.display()
            );
        }
        let Some(final_path) = get_final_path_by_handle(handle) else {
            anyhow::bail!(
                "Could not verify final path for {}",
                expected_path.display()
            );
        };
        let Some(expected_final) = expected_final_path_with_root(expected_path, trusted_root)
        else {
            anyhow::bail!(
                "Could not resolve expected path for {}",
                expected_path.display()
            );
        };
        if normalize_windows_path(&final_path) != normalize_windows_path(&expected_final) {
            anyhow::bail!(
                "Refusing to write through redirected path {} (resolved to {})",
                expected_path.display(),
                final_path
            );
        }
    }
    Ok(())
}

fn open_file_no_reparse_with_root(
    path: &Path,
    create_new: bool,
    append: bool,
    trusted_root: Option<&Path>,
) -> anyhow::Result<std::fs::File> {
    use anyhow::Context;
    reject_reparse_points_with_root(path, trusted_root)?;
    let mut opts = std::fs::OpenOptions::new();
    if create_new {
        opts.write(true).create_new(true);
    } else if append {
        opts.create(true).append(true);
    } else {
        // Use OPEN_ALWAYS instead of CREATE_ALWAYS so existing files/hard links are not
        // truncated before `verify_handle_no_reparse_with_root` inspects the opened handle.
        opts.write(true).create(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Foundation::GENERIC_WRITE;
        use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT};
        if create_new {
            // `SetFileInformationByHandle(FileDispositionInfo)` requires the `DELETE` right.
            opts.access_mode(GENERIC_WRITE | DELETE);
        }
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    #[cfg(windows)]
    if let Err(e) = verify_handle_no_reparse_with_root(&file, path, trusted_root) {
        if create_new {
            let _ = dispose_handle_on_failure(&file);
        }
        drop(file);
        return Err(e);
    }
    if !create_new && !append {
        file.set_len(0)
            .with_context(|| format!("truncate {}", path.display()))?;
    }
    Ok(file)
}

/// Marks an already-opened handle for deletion on close so cleanup never races on a
/// path-based `remove_file`.
#[cfg(windows)]
fn dispose_handle_on_failure(file: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let disp = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: `file` owns the handle and `disp` matches `FileDispositionInfo`.
    unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disp as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        ) != 0
    }
}

/// Opens a file for writing with `FILE_FLAG_OPEN_REPARSE_POINT` (on Windows) and verifies
/// the opened handle's attributes, link count, and resolved final path before truncating
/// or returning it.
pub fn open_file_no_reparse(
    path: &Path,
    create_new: bool,
    append: bool,
) -> anyhow::Result<std::fs::File> {
    let trusted = trusted_ancestor_root_for(path);
    open_file_no_reparse_with_root(path, create_new, append, trusted.as_deref())
}

/// Atomically writes `content` to `path` using a CSPRNG sibling temp file opened with
/// `create_new(true)` + `FILE_FLAG_OPEN_REPARSE_POINT` and verified via handle inspection.
pub fn write_atomic_no_reparse(path: &Path, content: &[u8]) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Write;
    reject_reparse_points_for_write(path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create {}", parent.display()))?;
        reject_reparse_points_for_write(path)?;
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), random_hex(8)));
    let mut file = open_file_no_reparse(&tmp, true, false)?;
    let write_res = file
        .write_all(content)
        .and_then(|()| file.flush())
        .with_context(|| format!("write {}", tmp.display()));
    if let Err(e) = write_res {
        #[cfg(windows)]
        let _ = dispose_handle_on_failure(&file);
        drop(file);
        #[cfg(not(windows))]
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    drop(file);
    if let Err(e) = reject_reparse_points_for_write(path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = crate::zip_extract::rename_retry(&tmp, path, 5) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.context(format!("replace {}", path.display())));
    }
    Ok(())
}

/// Runs a helper process without opening a console window.
pub fn run_hidden<P, I, S>(program: P, args: I) -> std::io::Result<Output>
where
    P: AsRef<OsStr>,
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.output()
}

/// Quotes one argument using the Microsoft C runtime / `CommandLineToArgvW` rules.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c.is_whitespace() || c == '"') {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.push_str(&"\\".repeat(backslashes));
                backslashes = 0;
                out.push(other);
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

pub fn command_line(exe: &Path, args: &[String]) -> String {
    let mut line = quote_arg(&exe.to_string_lossy());
    for arg in args {
        line.push(' ');
        line.push_str(&quote_arg(arg));
    }
    line
}

pub fn is_elevated() -> bool {
    try_is_elevated().unwrap_or(false)
}

/// Returns None if Windows could not establish the current process's elevation.
/// Callers that require a non-elevated token must check for Some(false).
#[cfg(windows)]
pub fn try_is_elevated() -> Option<bool> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: All pointers point to valid stack locals for the duration of each call.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        (ok != 0).then_some(elevation.TokenIsElevated != 0)
    }
}

#[cfg(not(windows))]
pub fn try_is_elevated() -> Option<bool> {
    None
}

/// Returns the current process token user's SID string (e.g. `S-1-5-21-...`).
#[cfg(windows)]
pub fn current_user_sid() -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: Buffer lengths are queried before use and every Win32 allocation/handle is released.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let user = std::ptr::read_unaligned(buf.as_ptr().cast::<TOKEN_USER>());
        let mut wide_sid: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut wide_sid) == 0 || wide_sid.is_null() {
            return None;
        }
        let sid_str = wide_ptr_to_string(wide_sid);
        LocalFree(wide_sid.cast());
        (!sid_str.is_empty()).then_some(sid_str)
    }
}

#[cfg(not(windows))]
pub fn current_user_sid() -> Option<String> {
    None
}

/// Resolves `(domain, username)` for the current process token (`LookupAccountSidW` on
/// `TokenUser`, falling back to `GetUserNameW` + `%USERDOMAIN%`).
#[cfg(windows)]
pub fn current_token_user_name() -> Option<(Option<String>, String)> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetUserNameW(lp_buffer: *mut u16, pcb_buffer: *mut u32) -> i32;
    }

    // SAFETY: Buffer lengths are queried first and handles are always closed.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0 {
            let mut needed = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
            if needed > 0 {
                let mut buf = vec![0u8; needed as usize];
                let ok = GetTokenInformation(
                    token,
                    TokenUser,
                    buf.as_mut_ptr().cast(),
                    needed,
                    &mut needed,
                );
                if ok != 0 {
                    let user = std::ptr::read_unaligned(buf.as_ptr().cast::<TOKEN_USER>());
                    if let Some((name, domain, _)) = lookup_account_name_from_sid(user.User.Sid) {
                        let name = name.trim().to_string();
                        let domain = domain.trim().to_string();
                        if !name.is_empty() {
                            CloseHandle(token);
                            return Some(((!domain.is_empty()).then_some(domain), name));
                        }
                    }
                }
            }
            CloseHandle(token);
        }

        let mut size = 257u32;
        let mut name_buf = vec![0u16; size as usize];
        if GetUserNameW(name_buf.as_mut_ptr(), &mut size) == 0 && size > name_buf.len() as u32 {
            name_buf.resize(size as usize, 0);
            if GetUserNameW(name_buf.as_mut_ptr(), &mut size) == 0 {
                return None;
            }
        } else if size == 0 {
            return None;
        }
        let name = wide_to_string(&name_buf).trim().to_string();
        if name.is_empty() {
            return None;
        }
        let domain = std::env::var("USERDOMAIN")
            .ok()
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty());
        Some((domain, name))
    }
}

#[cfg(not(windows))]
pub fn current_token_user_name() -> Option<(Option<String>, String)> {
    None
}

pub(crate) fn account_matches_identity(
    account: &str,
    token_domain: Option<&str>,
    token_user: Option<&str>,
    env_domain: Option<&str>,
    env_user: Option<&str>,
    current_sid: Option<&str>,
) -> bool {
    let trimmed = account.trim();
    if trimmed.is_empty() || trimmed == "." {
        return true;
    }
    let want = trimmed.to_lowercase();
    if let Some(sid) = current_sid
        && trimmed.eq_ignore_ascii_case(sid.trim())
    {
        return true;
    }
    for (dom, usr) in [(token_domain, token_user), (env_domain, env_user)] {
        let Some(u) = usr.map(str::trim).filter(|u| !u.is_empty()) else {
            continue;
        };
        let u_low = u.to_lowercase();
        if want == u_low || want == format!(".\\{u_low}") {
            return true;
        }
        if let Some(d) = dom.map(str::trim).filter(|d| !d.is_empty())
            && want == format!("{}\\{u_low}", d.to_lowercase())
        {
            return true;
        }
    }
    false
}

/// Returns true when `account` (bare `User`, `.\User`, `DOMAIN\User`, or SID) refers to
/// the current process user.
pub fn account_matches_current_user(account: &str) -> bool {
    let token_id = current_token_user_name();
    let token_domain = token_id.as_ref().and_then(|(d, _)| d.as_deref());
    let token_user = token_id.as_ref().map(|(_, u)| u.as_str());
    let env_domain = std::env::var("USERDOMAIN").ok();
    let env_user = std::env::var("USERNAME").ok();
    let sid = current_user_sid();
    account_matches_identity(
        account,
        token_domain,
        token_user,
        env_domain.as_deref(),
        env_user.as_deref(),
        sid.as_deref(),
    )
}

/// Returns true when `sid_str` or `sid_use` (`SID_NAME_USE`) identifies a well-known
/// system/service account or group/alias/computer SID rather than an interactive user account.
pub fn is_disallowed_non_user_sid(sid_str: &str, sid_use: Option<u32>) -> bool {
    const SID_TYPE_USER: u32 = 1;
    if let Some(kind) = sid_use
        && kind != SID_TYPE_USER
    {
        return true;
    }
    let upper = sid_str.trim().to_ascii_uppercase();
    if !upper.starts_with("S-1-") {
        return true;
    }
    if matches!(
        upper.as_str(),
        "S-1-0-0"
            | "S-1-1-0"
            | "S-1-2-0"
            | "S-1-2-1"
            | "S-1-3-0"
            | "S-1-3-1"
            | "S-1-3-4"
            | "S-1-5-1"
            | "S-1-5-2"
            | "S-1-5-3"
            | "S-1-5-4"
            | "S-1-5-6"
            | "S-1-5-7"
            | "S-1-5-8"
            | "S-1-5-9"
            | "S-1-5-10"
            | "S-1-5-11"
            | "S-1-5-12"
            | "S-1-5-13"
            | "S-1-5-14"
            | "S-1-5-15"
            | "S-1-5-17"
            | "S-1-5-18"
            | "S-1-5-19"
            | "S-1-5-20"
            | "S-1-5-32"
    ) {
        return true;
    }
    for prefix in [
        "S-1-5-18-",
        "S-1-5-19-",
        "S-1-5-20-",
        "S-1-5-32-",
        "S-1-5-80-",
        "S-1-5-83-",
        "S-1-5-90-",
        "S-1-5-96-",
        "S-1-16-",
    ] {
        if upper.starts_with(prefix) {
            return true;
        }
    }
    false
}

/// Resolves a Windows account name (`DOMAIN\User`, UPN, or SID string) to its
/// canonical SID string (`S-1-5-21-...` / `S-1-12-1-...`), rejecting non-user
/// system/group SIDs and falling back to the current token user when `account`
/// matches the current user.
#[cfg(windows)]
pub fn resolve_user_sid(account: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSidToSidW,
    };
    use windows_sys::Win32::Security::{LookupAccountNameW, SID_NAME_USE};

    let trimmed = account.trim();
    if trimmed.is_empty() {
        return current_user_sid().filter(|s| !is_disallowed_non_user_sid(s, None));
    }
    if trimmed.starts_with("S-1-") || trimmed.starts_with("s-1-") {
        let wide = to_wide(OsStr::new(trimmed));
        let mut sid = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated; returned SID is freed via `LocalFree`.
        let valid = unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) != 0 };
        if valid && !sid.is_null() {
            let sid_use = lookup_account_name_from_sid(sid).map(|(_, _, u)| u);
            let canonical = unsafe {
                let mut wide_sid: *mut u16 = std::ptr::null_mut();
                let out =
                    if ConvertSidToStringSidW(sid, &mut wide_sid) != 0 && !wide_sid.is_null() {
                        let s = wide_ptr_to_string(wide_sid);
                        LocalFree(wide_sid.cast());
                        s
                    } else {
                        trimmed.to_ascii_uppercase()
                    };
                LocalFree(sid);
                out
            };
            if is_disallowed_non_user_sid(&canonical, sid_use) {
                return None;
            }
            return Some(canonical);
        }
        return None;
    }

    let account_wide = to_wide(OsStr::new(trimmed));
    let mut sid_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_kind: SID_NAME_USE = 0;
    // SAFETY: Two-phase `LookupAccountNameW` sizes buffers before filling them.
    unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            account_wide.as_ptr(),
            std::ptr::null_mut(),
            &mut sid_len,
            std::ptr::null_mut(),
            &mut domain_len,
            &mut use_kind,
        );
        if sid_len > 0 {
            let mut sid_buf = vec![0u8; sid_len as usize];
            let mut domain_buf = vec![0u16; domain_len.max(1) as usize];
            let mut dlen = domain_buf.len() as u32;
            let ok = LookupAccountNameW(
                std::ptr::null(),
                account_wide.as_ptr(),
                sid_buf.as_mut_ptr().cast(),
                &mut sid_len,
                domain_buf.as_mut_ptr(),
                &mut dlen,
                &mut use_kind,
            );
            if ok != 0 {
                let mut wide_sid: *mut u16 = std::ptr::null_mut();
                if ConvertSidToStringSidW(sid_buf.as_mut_ptr().cast(), &mut wide_sid) != 0
                    && !wide_sid.is_null()
                {
                    let sid_str = wide_ptr_to_string(wide_sid);
                    LocalFree(wide_sid.cast());
                    if !sid_str.is_empty() {
                        if is_disallowed_non_user_sid(&sid_str, Some(use_kind as u32)) {
                            return None;
                        }
                        return Some(sid_str);
                    }
                }
            }
        }
    }

    // Fallback: if `account` matches the current process's user name, return its token SID.
    if account_matches_current_user(trimmed) {
        return current_user_sid().filter(|s| !is_disallowed_non_user_sid(s, None));
    }
    None
}

#[cfg(not(windows))]
pub fn resolve_user_sid(_account: &str) -> Option<String> {
    None
}

/// Checks whether the current process's user has administrator capability (either already
/// elevated, or holding a split-token `TokenElevationTypeLimited` admin token).
#[cfg(windows)]
pub fn current_user_can_elevate() -> Option<bool> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType,
        TokenElevationTypeDefault, TokenElevationTypeFull, TokenElevationTypeLimited,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: Stack local `elev_type` has the exact size expected for `TokenElevationType`.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut elev_type: TOKEN_ELEVATION_TYPE = 0;
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevationType,
            (&mut elev_type as *mut TOKEN_ELEVATION_TYPE).cast(),
            std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        if elev_type == TokenElevationTypeFull || elev_type == TokenElevationTypeLimited {
            Some(true)
        } else if elev_type == TokenElevationTypeDefault {
            Some(is_elevated())
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn current_user_can_elevate() -> Option<bool> {
    None
}

#[cfg(any(windows, test))]
pub(crate) fn classify_standard_non_admin_token(
    elevated: bool,
    elevation_type: i32,
    admin_group_member: bool,
) -> bool {
    const ELEVATION_TYPE_DEFAULT: i32 = 1;
    // Split-token admins have TokenElevationTypeLimited (3) when un-elevated and
    // TokenElevationTypeFull (2) when elevated. EnableLUA=0 admins have
    // TokenElevationTypeDefault (1) with admin_group_member == true (and elevated == true).
    // Only a true standard non-admin user (local, Entra ID, or AD domain) has
    // TokenElevationTypeDefault (1) && !elevated && !admin_group_member.
    !elevated && elevation_type == ELEVATION_TYPE_DEFAULT && !admin_group_member
}

/// Fast live-token check returning `true` when the current process is running as a
/// standard (non-administrator) account — works reliably for local, Entra ID (`AzureAD`),
/// and Active Directory accounts without needing network/SAM group enumeration.
#[cfg(windows)]
pub fn current_user_is_standard_non_admin() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{
        CheckTokenMembership, GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY,
        TokenElevationType,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    if is_elevated() {
        return false;
    }
    // SAFETY: Stack buffers match Win32 sizes; handles and SID allocations are freed before returning.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev_type: TOKEN_ELEVATION_TYPE = 0;
        let mut returned = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevationType,
            (&mut elev_type as *mut TOKEN_ELEVATION_TYPE).cast(),
            std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32,
            &mut returned,
        );
        CloseHandle(token);
        if ok == 0 {
            return false;
        }

        let admins_wide = to_wide(OsStr::new("S-1-5-32-544"));
        let mut admins_sid = std::ptr::null_mut();
        if ConvertStringSidToSidW(admins_wide.as_ptr(), &mut admins_sid) == 0
            || admins_sid.is_null()
        {
            return false;
        }
        let mut is_member = 0i32;
        let check_ok = CheckTokenMembership(std::ptr::null_mut(), admins_sid, &mut is_member) != 0;
        LocalFree(admins_sid);
        if !check_ok {
            return false;
        }
        classify_standard_non_admin_token(false, elev_type, is_member != 0)
    }
}

#[cfg(not(windows))]
pub fn current_user_is_standard_non_admin() -> bool {
    false
}

#[cfg(any(windows, test))]
fn classify_admin_membership(
    direct_match: bool,
    indirect_match: Option<bool>,
    has_unresolvable_nested: bool,
    is_entra_sid: bool,
) -> Option<bool> {
    if direct_match || indirect_match == Some(true) {
        return Some(true);
    }
    if is_entra_sid || indirect_match.is_none() || has_unresolvable_nested {
        return None;
    }
    Some(false)
}

#[cfg(windows)]
fn lookup_account_name_from_sid(sid: *mut std::ffi::c_void) -> Option<(String, String, u32)> {
    use windows_sys::Win32::Security::{LookupAccountSidW, SID_NAME_USE};
    let mut name_len = 0u32;
    let mut domain_len = 0u32;
    let mut use_kind: SID_NAME_USE = 0;
    // SAFETY: Two-phase `LookupAccountSidW` sizes buffers before filling them.
    unsafe {
        LookupAccountSidW(
            std::ptr::null(),
            sid,
            std::ptr::null_mut(),
            &mut name_len,
            std::ptr::null_mut(),
            &mut domain_len,
            &mut use_kind,
        );
        if name_len == 0 {
            return None;
        }
        let mut name_buf = vec![0u16; name_len as usize];
        let mut domain_buf = vec![0u16; domain_len.max(1) as usize];
        let mut dlen = domain_buf.len() as u32;
        if LookupAccountSidW(
            std::ptr::null(),
            sid,
            name_buf.as_mut_ptr(),
            &mut name_len,
            domain_buf.as_mut_ptr(),
            &mut dlen,
            &mut use_kind,
        ) == 0
        {
            return None;
        }
        Some((
            wide_to_string(&name_buf),
            wide_to_string(&domain_buf),
            use_kind as u32,
        ))
    }
}

#[cfg(windows)]
fn user_in_local_group_indirect(account_name: &str, group_name: &str) -> Option<bool> {
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        LG_INCLUDE_INDIRECT, LOCALGROUP_USERS_INFO_0, MAX_PREFERRED_LENGTH, NERR_Success,
        NetApiBufferFree, NetUserGetLocalGroups,
    };
    let user_wide = to_wide(OsStr::new(account_name));
    let mut buf: *mut u8 = std::ptr::null_mut();
    let mut entries_read = 0u32;
    let mut total_entries = 0u32;
    // SAFETY: `user_wide` is NUL-terminated; returned NetAPI buffer is freed before returning.
    let status = unsafe {
        NetUserGetLocalGroups(
            std::ptr::null(),
            user_wide.as_ptr(),
            0,
            LG_INCLUDE_INDIRECT,
            &mut buf,
            MAX_PREFERRED_LENGTH,
            &mut entries_read,
            &mut total_entries,
        )
    };
    if status != NERR_Success {
        if !buf.is_null() {
            unsafe { NetApiBufferFree(buf.cast()) };
        }
        return None;
    }
    let group_lower = group_name.to_lowercase();
    let mut found = false;
    if !buf.is_null() {
        // SAFETY: `entries_read` elements of `LOCALGROUP_USERS_INFO_0` are valid while `buf` lives.
        unsafe {
            let slice = std::slice::from_raw_parts(
                buf.cast::<LOCALGROUP_USERS_INFO_0>(),
                entries_read as usize,
            );
            for entry in slice {
                let name = wide_ptr_to_string(entry.lgrui0_name);
                if name.to_lowercase() == group_lower {
                    found = true;
                    break;
                }
            }
            NetApiBufferFree(buf.cast());
        }
    }
    Some(found)
}

/// Checks whether `account_or_sid` is a member of the local `BUILTIN\Administrators`
/// (`S-1-5-32-544`) group, including indirect membership via `NetUserGetLocalGroups`.
/// Returns `Some(true)` for administrators, `Some(false)` only when non-membership is
/// reliably established, and `None` when indirect/domain/Entra membership cannot be
/// determined reliably.
#[cfg(windows)]
pub fn account_is_local_admin(account_or_sid: &str) -> Option<bool> {
    use windows_sys::Win32::Foundation::{ERROR_MORE_DATA, LocalFree};
    use windows_sys::Win32::NetworkManagement::NetManagement::{
        LOCALGROUP_MEMBERS_INFO_0, MAX_PREFERRED_LENGTH, NERR_Success, NetApiBufferFree,
        NetLocalGroupGetMembers,
    };
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{EqualSid, SidTypeUser};

    let target_sid_str = resolve_user_sid(account_or_sid)?;
    if current_user_sid().is_some_and(|cur| cur.eq_ignore_ascii_case(&target_sid_str))
        && let Some(can) = current_user_can_elevate()
    {
        return Some(can);
    }
    let is_entra_sid = target_sid_str
        .to_ascii_uppercase()
        .starts_with("S-1-12-1-");

    // SAFETY: Every SID and NetAPI buffer allocated by Win32 is freed before returning.
    unsafe {
        let target_wide = to_wide(OsStr::new(&target_sid_str));
        let mut target_sid = std::ptr::null_mut();
        if ConvertStringSidToSidW(target_wide.as_ptr(), &mut target_sid) == 0
            || target_sid.is_null()
        {
            return None;
        }

        // Resolve localized name for BUILTIN\Administrators (S-1-5-32-544).
        let admins_sid_wide = to_wide(OsStr::new("S-1-5-32-544"));
        let mut admins_sid = std::ptr::null_mut();
        if ConvertStringSidToSidW(admins_sid_wide.as_ptr(), &mut admins_sid) == 0
            || admins_sid.is_null()
        {
            LocalFree(target_sid);
            return None;
        }
        let admins_name = lookup_account_name_from_sid(admins_sid).map(|(n, _, _)| n);
        LocalFree(admins_sid);
        let Some(admins_name) = admins_name.filter(|n| !n.is_empty()) else {
            LocalFree(target_sid);
            return None;
        };
        let admins_name_wide = to_wide(OsStr::new(&admins_name));

        let mut direct_match = false;
        let mut has_unresolvable_nested = false;
        let mut resume_handle: usize = 0;
        let mut completed = false;
        loop {
            let mut buf: *mut u8 = std::ptr::null_mut();
            let mut entries_read = 0u32;
            let mut total_entries = 0u32;
            let status = NetLocalGroupGetMembers(
                std::ptr::null(),
                admins_name_wide.as_ptr(),
                0,
                &mut buf,
                MAX_PREFERRED_LENGTH,
                &mut entries_read,
                &mut total_entries,
                &mut resume_handle,
            );
            if (status == NERR_Success || status == ERROR_MORE_DATA) && !buf.is_null() {
                let slice = std::slice::from_raw_parts(
                    buf.cast::<LOCALGROUP_MEMBERS_INFO_0>(),
                    entries_read as usize,
                );
                for member in slice {
                    if member.lgrmi0_sid.is_null() {
                        has_unresolvable_nested = true;
                        continue;
                    }
                    if EqualSid(member.lgrmi0_sid, target_sid) != 0 {
                        direct_match = true;
                        break;
                    }
                    match lookup_account_name_from_sid(member.lgrmi0_sid) {
                        Some((_, _, use_kind)) if use_kind == SidTypeUser as u32 => {}
                        _ => has_unresolvable_nested = true,
                    }
                }
                NetApiBufferFree(buf.cast());
                if direct_match || status == NERR_Success {
                    completed = true;
                    break;
                }
            } else {
                if !buf.is_null() {
                    NetApiBufferFree(buf.cast());
                }
                break;
            }
        }

        let target_account = lookup_account_name_from_sid(target_sid);
        LocalFree(target_sid);

        if direct_match {
            return Some(true);
        }

        let indirect_match = target_account.and_then(|(name, domain, _)| {
            if !domain.is_empty() {
                let qualified = format!("{domain}\\{name}");
                let res = user_in_local_group_indirect(&qualified, &admins_name);
                if res.is_none()
                    && std::env::var("COMPUTERNAME")
                        .is_ok_and(|c| c.eq_ignore_ascii_case(&domain))
                {
                    user_in_local_group_indirect(&name, &admins_name)
                } else {
                    res
                }
            } else {
                user_in_local_group_indirect(&name, &admins_name)
            }
        });

        if !completed && indirect_match != Some(true) {
            return None;
        }
        classify_admin_membership(
            direct_match,
            indirect_match,
            has_unresolvable_nested,
            is_entra_sid,
        )
    }
}

#[cfg(not(windows))]
pub fn account_is_local_admin(_account_or_sid: &str) -> Option<bool> {
    None
}

/// Checks whether an `HKEY_LOCAL_MACHINE` subkey exists in the 64-bit (`wow64_32 = false`)
/// or 32-bit (`wow64_32 = true`) registry view.
#[cfg(windows)]
pub fn hklm_key_exists(subkey: &str, wow64_32: bool) -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, RegCloseKey,
        RegOpenKeyExW,
    };
    let subkey_wide = to_wide(OsStr::new(subkey));
    let flags = KEY_READ | if wow64_32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY };
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey_wide` is NUL-terminated; handle is closed when open succeeds.
    unsafe {
        let rc = RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey_wide.as_ptr(), 0, flags, &mut hkey);
        if rc == ERROR_SUCCESS {
            RegCloseKey(hkey);
            true
        } else {
            false
        }
    }
}

#[cfg(not(windows))]
pub fn hklm_key_exists(_subkey: &str, _wow64_32: bool) -> bool {
    false
}

/// Reads a `REG_SZ` / `REG_EXPAND_SZ` string value from `HKEY_LOCAL_MACHINE`.
#[cfg(windows)]
pub fn read_hklm_string(subkey: &str, value_name: &str, wow64_32: bool) -> Option<String> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_EXPAND_SZ,
        REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    let subkey_wide = to_wide(OsStr::new(subkey));
    let value_wide = to_wide(OsStr::new(value_name));
    let flags = KEY_READ | if wow64_32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY };
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: Two-phase `RegQueryValueExW` allocates the exact returned size and closes `hkey`.
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey_wide.as_ptr(), 0, flags, &mut hkey)
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut reg_type = 0u32;
        let mut size_bytes = 0u32;
        let rc_len = RegQueryValueExW(
            hkey,
            value_wide.as_ptr(),
            std::ptr::null(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size_bytes,
        );
        if rc_len != ERROR_SUCCESS
            || size_bytes < 2
            || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ)
        {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (size_bytes as usize).div_ceil(2)];
        let rc_val = RegQueryValueExW(
            hkey,
            value_wide.as_ptr(),
            std::ptr::null(),
            &mut reg_type,
            buf.as_mut_ptr().cast(),
            &mut size_bytes,
        );
        RegCloseKey(hkey);
        if rc_val != ERROR_SUCCESS {
            return None;
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        Some(String::from_utf16_lossy(&buf))
    }
}

#[cfg(not(windows))]
pub fn read_hklm_string(_subkey: &str, _value_name: &str, _wow64_32: bool) -> Option<String> {
    None
}

/// Reads a `REG_DWORD` value from `HKEY_LOCAL_MACHINE`.
#[cfg(windows)]
pub fn read_hklm_dword(subkey: &str, value_name: &str, wow64_32: bool) -> Option<u32> {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY, REG_DWORD,
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    let subkey_wide = to_wide(OsStr::new(subkey));
    let value_wide = to_wide(OsStr::new(value_name));
    let flags = KEY_READ | if wow64_32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY };
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: `buf` holds 4 bytes matching `REG_DWORD` and `hkey` is always closed.
    unsafe {
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey_wide.as_ptr(), 0, flags, &mut hkey)
            != ERROR_SUCCESS
        {
            return None;
        }
        let mut reg_type = 0u32;
        let mut buf = [0u8; 4];
        let mut size_bytes = buf.len() as u32;
        let rc = RegQueryValueExW(
            hkey,
            value_wide.as_ptr(),
            std::ptr::null(),
            &mut reg_type,
            buf.as_mut_ptr(),
            &mut size_bytes,
        );
        RegCloseKey(hkey);
        if rc == ERROR_SUCCESS && reg_type == REG_DWORD && size_bytes == 4 {
            Some(u32::from_le_bytes(buf))
        } else {
            None
        }
    }
}

#[cfg(not(windows))]
pub fn read_hklm_dword(_subkey: &str, _value_name: &str, _wow64_32: bool) -> Option<u32> {
    None
}

/// Relaunches the helper elevated via the UAC prompt and waits for it, distinguishing
/// user cancellation (`ERROR_CANCELLED`) from other ShellExecute errors.
#[cfg(windows)]
pub fn self_elevate_and_wait_status(
    exe: &Path,
    args: &[String],
) -> Result<i32, ElevationError> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, INVALID_HANDLE_VALUE, S_FALSE, S_OK,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let exe_wide = to_wide(exe.as_os_str());
    let params = args
        .iter()
        .map(|a| quote_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    let params_wide = to_wide(OsStr::new(&params));
    let verb_wide = to_wide(OsStr::new("runas"));
    let dir_wide = to_wide(exe.parent().unwrap_or(exe).as_os_str());

    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb_wide.as_ptr(),
        lpFile: exe_wide.as_ptr(),
        lpParameters: if params.is_empty() {
            std::ptr::null()
        } else {
            params_wide.as_ptr()
        },
        lpDirectory: dir_wide.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };

    // SAFETY: The SHELLEXECUTEINFOW struct and all wide strings are valid and
    // NUL-terminated for the duration of the call.
    unsafe {
        let hr = CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        );
        let com_inited = hr == S_OK || hr == S_FALSE;
        let launched = ShellExecuteExW(&mut info) != 0;
        let last_err = if launched { 0 } else { GetLastError() };
        if com_inited {
            CoUninitialize();
        }
        if !launched {
            if last_err == 1223 {
                return Err(ElevationError::Cancelled(
                    "Administrator permission was declined.".to_string(),
                ));
            }
            return Err(ElevationError::Failed(format!(
                "Could not start the elevated setup helper (Windows error {last_err})."
            )));
        }
        if info.hProcess.is_null() || info.hProcess == INVALID_HANDLE_VALUE {
            return Err(ElevationError::Failed(
                "The elevated setup helper did not return a process handle.".to_string(),
            ));
        }
        let wait = WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 0u32;
        let ok = GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
        if wait != 0 {
            return Err(ElevationError::Failed(
                "Waiting for the elevated setup helper failed.".to_string(),
            ));
        }
        if ok == 0 {
            return Err(ElevationError::Failed(
                "Could not read the elevated setup helper's exit code.".to_string(),
            ));
        }
        Ok(code as i32)
    }
}

#[cfg(not(windows))]
pub fn self_elevate_and_wait_status(
    _exe: &Path,
    _args: &[String],
) -> Result<i32, ElevationError> {
    Err(ElevationError::Failed(
        "Elevation is only supported on Windows.".to_string(),
    ))
}

/// Relaunches the helper elevated via the UAC prompt and waits for it. Returns the
/// child's exit code.
pub fn self_elevate_and_wait(exe: &Path, args: &[String]) -> Result<i32, String> {
    self_elevate_and_wait_status(exe, args).map_err(ElevationError::into_message)
}

#[cfg(windows)]
fn to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: Caller guarantees `ptr` points to a NUL-terminated UTF-16 string.
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

#[cfg(windows)]
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub path: Option<String>,
}

#[cfg(windows)]
pub fn process_snapshot() -> Vec<ProcessInfo> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    let mut out = Vec::new();
    let mut buf = vec![0u16; 32768];
    // SAFETY: The snapshot handle is checked and always closed; PROCESSENTRY32W is
    // initialized with its required size before iteration.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return out;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                let name = wide_to_string(&entry.szExeFile);
                let mut path = None;
                let process =
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !process.is_null() {
                    let mut len = buf.len() as u32;
                    if QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len) != 0 {
                        path = Some(String::from_utf16_lossy(&buf[..len as usize]));
                    }
                    CloseHandle(process);
                }
                out.push(ProcessInfo {
                    pid: entry.th32ProcessID,
                    name,
                    path,
                });
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }
    out
}

#[cfg(windows)]
fn wide_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

#[cfg(not(windows))]
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub path: Option<String>,
}

#[cfg(not(windows))]
pub fn process_snapshot() -> Vec<ProcessInfo> {
    Vec::new()
}

/// Normalizes a Windows path for prefix/equality comparisons: converts `/` to `\`,
/// maps `\\?\UNC\server\share` (or `//?/UNC/...`, case-insensitive) to `\\server\share`
/// before stripping `\\?\`, trims trailing separators, and folds Unicode case.
pub fn normalize_windows_path(raw: &str) -> String {
    let slashed = raw.trim().replace('/', "\\");
    let stripped = if slashed
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case(r"\\?\unc\"))
    {
        format!(r"\\{}", &slashed[8..])
    } else if let Some(rest) = slashed.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        slashed
    };
    stripped.trim_end_matches('\\').to_lowercase()
}

pub fn path_matches(path: Option<&str>, prefix: Option<&Path>) -> bool {
    match (path, prefix) {
        (_, None) => true,
        (Some(path), Some(prefix)) => {
            let path_norm = normalize_windows_path(path);
            let prefix_norm = normalize_windows_path(&prefix.to_string_lossy());
            if prefix_norm.is_empty() {
                return false;
            }
            path_norm == prefix_norm || path_norm.starts_with(&format!("{prefix_norm}\\"))
        }
        (None, Some(_)) => false,
    }
}

#[cfg(any(windows, test))]
fn process_image_matches(
    full_path: &str,
    wanted_names: &[String],
    path_prefix: Option<&Path>,
) -> bool {
    let image_name = full_path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(full_path)
        .to_ascii_lowercase();
    wanted_names.iter().any(|w| w == &image_name) && path_matches(Some(full_path), path_prefix)
}

#[cfg(windows)]
struct VerifiedTargetHandle {
    pid: u32,
    name: String,
    handle: windows_sys::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
fn open_verified_query_handle(
    pid: u32,
    name: &str,
    wanted_names: &[String],
    path_prefix: Option<&Path>,
) -> Option<VerifiedTargetHandle> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW,
    };

    // SAFETY: Handle is verified via `QueryFullProcessImageNameW` and closed on mismatch.
    unsafe {
        let mut handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if handle.is_null() {
            handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        }
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let matched = if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0 {
            let full_path = String::from_utf16_lossy(&buf[..len as usize]);
            process_image_matches(&full_path, wanted_names, path_prefix)
        } else {
            false
        };
        if !matched {
            CloseHandle(handle);
            return None;
        }
        Some(VerifiedTargetHandle {
            pid,
            name: name.to_string(),
            handle,
        })
    }
}

#[cfg(windows)]
fn post_wm_close_to_pids(pids: &[u32]) -> usize {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    struct CloseCtx<'a> {
        pids: &'a [u32],
        posted: usize,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> i32 {
        // SAFETY: `lparam` points to `CloseCtx` on the caller's stack for the synchronous duration of `EnumWindows`.
        unsafe {
            let ctx = &mut *(lparam as *mut CloseCtx<'_>);
            let mut win_pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut win_pid);
            if win_pid != 0 && ctx.pids.contains(&win_pid) && PostMessageW(hwnd, WM_CLOSE, 0, 0) != 0
            {
                ctx.posted += 1;
            }
        }
        1
    }

    if pids.is_empty() {
        return 0;
    }
    let mut ctx = CloseCtx { pids, posted: 0 };
    // SAFETY: `ctx` outlives `EnumWindows` and `enum_cb` only mutates `ctx.posted`.
    unsafe {
        let _ = EnumWindows(Some(enum_cb), (&mut ctx as *mut CloseCtx<'_>) as LPARAM);
    }
    ctx.posted
}

#[cfg(windows)]
fn handle_has_exited(handle: windows_sys::Win32::Foundation::HANDLE) -> bool {
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    const STILL_ACTIVE_CODE: u32 = 259;
    // SAFETY: `handle` is an open process handle owned by the caller.
    unsafe {
        if WaitForSingleObject(handle, 0) == 0 {
            return true;
        }
        let mut exit_code = 0u32;
        GetExitCodeProcess(handle, &mut exit_code) != 0 && exit_code != STILL_ACTIVE_CODE
    }
}

fn backend_stop_fallback_allowed(name: &str) -> bool {
    name.eq_ignore_ascii_case(crate::LHM_EXE) || name.eq_ignore_ascii_case(crate::OPENRGB_EXE)
}

/// Requests a graceful `WM_CLOSE` shutdown for matching processes first (waiting up to
/// 2.5 s so `Airglow.exe` releases LHM Super I/O fan channels and parks NZXT USB fans,
/// and `LibreHardwareMonitor.exe` restores Super I/O registers cleanly), then falls back
/// to the existing forced stop only for the two hardware backends or the
/// path-verified managed bridge wrapper. The tray app
/// must finish its own fan handover and flush pending settings before upgrading.
pub fn kill_processes(
    names: &[&str],
    path_prefix: Option<&Path>,
    log: &crate::log::Log,
) -> Vec<String> {
    let mut killed = Vec::new();
    let wanted: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    if wanted.is_empty() {
        return killed;
    }

    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;

        let initial: Vec<ProcessInfo> = process_snapshot()
            .into_iter()
            .filter(|proc| {
                wanted.contains(&proc.name.to_ascii_lowercase())
                    && path_matches(proc.path.as_deref(), path_prefix)
            })
            .collect();
        if initial.is_empty() {
            return killed;
        }

        // Hold verified process handles open across `EnumWindows` so the kernel cannot
        // recycle any target PID to an unrelated process before `PostMessageW(WM_CLOSE)`.
        let mut verified_handles = Vec::with_capacity(initial.len());
        for proc in &initial {
            if let Some(vh) =
                open_verified_query_handle(proc.pid, &proc.name, &wanted, path_prefix)
            {
                verified_handles.push(vh);
            }
        }
        let verified_pids: Vec<u32> = verified_handles.iter().map(|v| v.pid).collect();
        let posted = post_wm_close_to_pids(&verified_pids);
        if posted > 0 {
            wait_for_processes_to_exit(names, path_prefix, Duration::from_millis(2500));
        }
        for vh in verified_handles {
            if handle_has_exited(vh.handle) {
                log.info(format!("Stopped {} (PID {})", vh.name, vh.pid));
                killed.push(vh.name);
            }
            // SAFETY: Handle was opened by `open_verified_query_handle` and is closed once here.
            unsafe {
                CloseHandle(vh.handle);
            }
        }
    }

    // Closing a window may only minimize Airglow to its tray. Never force it
    // closed. stop_app checks for survivors and lets setup prompt for Quit.
    let wanted: Vec<_> = wanted
        .into_iter()
        .filter(|name| {
            backend_stop_fallback_allowed(name)
                || (path_prefix.is_some()
                    && name.eq_ignore_ascii_case(crate::openrgb::server::LAUNCHER))
        })
        .collect();
    if wanted.is_empty() {
        return killed;
    }
    let mut force_terminated = false;
    for proc in process_snapshot() {
        let name_lower = proc.name.to_ascii_lowercase();
        if !wanted.contains(&name_lower) {
            continue;
        }
        if !path_matches(proc.path.as_deref(), path_prefix) {
            continue;
        }
        if terminate_pid(proc.pid, &wanted, path_prefix) {
            log.info(format!("Stopped {} (PID {})", proc.name, proc.pid));
            killed.push(proc.name);
            force_terminated = true;
        } else if processes_running(&[proc.name.as_str()], path_prefix) {
            log.warn(format!("Could not stop {} (PID {})", proc.name, proc.pid));
        }
    }
    if force_terminated {
        wait_for_processes_to_exit(names, path_prefix, Duration::from_secs(3));
    }
    killed
}

pub fn wait_for_processes_to_exit(names: &[&str], path_prefix: Option<&Path>, timeout: Duration) {
    let wanted: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    let deadline = Instant::now() + timeout;
    loop {
        let alive = process_snapshot().into_iter().any(|proc| {
            wanted.iter().any(|w| proc.name.to_ascii_lowercase() == *w)
                && path_matches(proc.path.as_deref(), path_prefix)
        });
        if !alive || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn processes_running(names: &[&str], path_prefix: Option<&Path>) -> bool {
    let wanted: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
    process_snapshot().into_iter().any(|proc| {
        wanted.iter().any(|w| proc.name.to_ascii_lowercase() == *w)
            && path_matches(proc.path.as_deref(), path_prefix)
    })
}

#[cfg(windows)]
fn terminate_pid(pid: u32, wanted_names: &[String], path_prefix: Option<&Path>) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        QueryFullProcessImageNameW, TerminateProcess,
    };
    // SAFETY: The process handle is checked and closed. QueryFullProcessImageNameW
    // re-verifies the opened handle before TerminateProcess to avoid PID-reuse races.
    unsafe {
        let handle = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            return false;
        }
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        let matched = if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0 {
            let full_path = String::from_utf16_lossy(&buf[..len as usize]);
            process_image_matches(&full_path, wanted_names, path_prefix)
        } else {
            false
        };
        let ok = matched && (TerminateProcess(handle, 1) != 0 || handle_has_exited(handle));
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
fn terminate_pid(_pid: u32, _wanted_names: &[String], _path_prefix: Option<&Path>) -> bool {
    false
}

/// Formats a 4-part Windows file version tuple (`a.b.c.d`), keeping `.d` when `d != 0`.
pub fn format_version_tuple((a, b, c, d): (u16, u16, u16, u16)) -> String {
    if d != 0 {
        format!("{a}.{b}.{c}.{d}")
    } else {
        format!("{a}.{b}.{c}")
    }
}

/// Reads `StringFileInfo` `ProductVersion` via `VerQueryValueW` (preserving SemVer
/// pre-release strings such as `3.1.0-beta.1`), falling back to [`file_version`].
pub fn product_or_file_version(path: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        };
        let fixed = file_version(path);
        let wide = to_wide(path.as_os_str());
        // SAFETY: `buf` is sized by `GetFileVersionInfoSizeW` and outlives all `VerQueryValueW` pointers.
        let product_str = unsafe {
            let mut handle = 0u32;
            let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
            if size == 0 {
                None
            } else {
                let mut buf = vec![0u8; size as usize];
                if GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr().cast()) == 0 {
                    None
                } else {
                    let mut pairs: Vec<(u16, u16)> = Vec::new();
                    let mut trans_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                    let mut trans_len = 0u32;
                    let trans_query = to_wide(OsStr::new(r"\VarFileInfo\Translation"));
                    if VerQueryValueW(
                        buf.as_ptr().cast(),
                        trans_query.as_ptr(),
                        &mut trans_ptr,
                        &mut trans_len,
                    ) != 0
                        && !trans_ptr.is_null()
                        && trans_len >= 4
                    {
                        let count = (trans_len as usize) / 4;
                        let bytes =
                            std::slice::from_raw_parts(trans_ptr.cast::<u8>(), count * 4);
                        for chunk in bytes.as_chunks::<4>().0 {
                            let lang = u16::from_le_bytes([chunk[0], chunk[1]]);
                            let cp = u16::from_le_bytes([chunk[2], chunk[3]]);
                            pairs.push((lang, cp));
                        }
                    }
                    for fallback in [(0x0409, 0x04B0), (0x0409, 0x04E4), (0x0000, 0x04B0)] {
                        if !pairs.contains(&fallback) {
                            pairs.push(fallback);
                        }
                    }
                    let mut found_ver = None;
                    for (lang, cp) in pairs {
                        let subblock = format!(r"\StringFileInfo\{lang:04x}{cp:04x}\ProductVersion");
                        let q_wide = to_wide(OsStr::new(&subblock));
                        let mut val_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                        let mut val_len = 0u32;
                        if VerQueryValueW(
                            buf.as_ptr().cast(),
                            q_wide.as_ptr(),
                            &mut val_ptr,
                            &mut val_len,
                        ) != 0
                            && !val_ptr.is_null()
                            && val_len > 0
                        {
                            let mut units = Vec::with_capacity(val_len as usize);
                            let u16_ptr = val_ptr.cast::<u16>();
                            for idx in 0..(val_len as usize) {
                                let ch = std::ptr::read_unaligned(u16_ptr.add(idx));
                                if ch == 0 {
                                    break;
                                }
                                units.push(ch);
                            }
                            let text = String::from_utf16_lossy(&units).trim().to_string();
                            if parse_version(&text).is_some() {
                                found_ver = Some(text);
                                break;
                            }
                        }
                    }
                    found_ver
                }
            }
        };
        match (product_str, fixed) {
            (Some(prod), Some(fv)) => {
                if prod.contains('-') {
                    Some(prod)
                } else if fv.3 != 0 && version_at_least(&format_version_tuple(fv), &prod) {
                    let fv_str = format_version_tuple(fv);
                    if version_at_least(&prod, &fv_str) {
                        Some(prod)
                    } else {
                        Some(fv_str)
                    }
                } else {
                    Some(prod)
                }
            }
            (Some(prod), None) => Some(prod),
            (None, Some(fv)) => Some(format_version_tuple(fv)),
            (None, None) => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Reads the fixed file version (`a.b.c.d`) from a Windows PE's version resource.
pub fn file_version(path: &Path) -> Option<(u16, u16, u16, u16)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
        };
        let wide = to_wide(path.as_os_str());
        // SAFETY: All buffers are owned locals with the sizes the API requires; the
        // returned VS_FIXEDFILEINFO pointer is only read while `buf` is alive.
        unsafe {
            let mut handle = 0u32;
            let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
            if size == 0 {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let mut value: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut len = 0u32;
            let query = to_wide(OsStr::new("\\"));
            if VerQueryValueW(buf.as_ptr().cast(), query.as_ptr(), &mut value, &mut len) == 0
                || value.is_null()
                || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
            {
                return None;
            }
            let info = std::ptr::read_unaligned(value.cast::<VS_FIXEDFILEINFO>());
            Some((
                (info.dwFileVersionMS >> 16) as u16,
                (info.dwFileVersionMS & 0xffff) as u16,
                (info.dwFileVersionLS >> 16) as u16,
                (info.dwFileVersionLS & 0xffff) as u16,
            ))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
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
struct ParsedVersion {
    core: Vec<u64>,
    prerelease: Vec<PreIdent>,
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if without_v.is_empty() {
        return None;
    }
    let without_build = without_v.split('+').next().unwrap_or(without_v);
    let (core_str, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut core = Vec::new();
    for part in core_str.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        core.push(part.parse::<u64>().ok()?);
    }
    if core.is_empty() {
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
    Some(ParsedVersion { core, prerelease })
}

impl Ord for ParsedVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        let len = self.core.len().max(other.core.len());
        for i in 0..len {
            let av = self.core.get(i).copied().unwrap_or(0);
            let bv = other.core.get(i).copied().unwrap_or(0);
            let ord = av.cmp(&bv);
            if ord != Ordering::Equal {
                return ord;
            }
        }
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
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
        }
    }
}

impl PartialOrd for ParsedVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Compares dotted numeric / SemVer 2.0.0 versions (handling optional leading `v`/`V`,
/// 4-part Windows file versions like `2.2.0.0`, build metadata, and pre-release precedence).
pub fn version_at_least(actual: &str, required: &str) -> bool {
    let Some(a) = parse_version(actual) else {
        return false;
    };
    let Some(b) = parse_version(required) else {
        return false;
    };
    a >= b
}

pub fn tcp_ready(host: &str, port: u16, timeout: Duration) -> bool {
    let addr = format!("{host}:{port}");
    let Ok(stream) = std::net::TcpStream::connect_timeout(
        &match addr.parse() {
            Ok(addr) => addr,
            Err(_) => return false,
        },
        timeout,
    ) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LhmStatus {
    Unavailable,
    AuthenticationRequired,
    Ready,
}

// Align with the desktop client's limits. Never retain sensor values or send credentials.
const LHM_MAX_HEADER: usize = 16 * 1024;
const LHM_MAX_BODY: usize = 8 * 1024 * 1024;

fn has_sensor(node: &serde_json::Value) -> bool {
    use serde_json::Value;
    let sensor = node
        .get("SensorId")
        .and_then(Value::as_str)
        .is_some_and(|id| id.starts_with('/') && id.len() > 1)
        && node
            .get("Type")
            .and_then(Value::as_str)
            .is_some_and(|kind| !kind.is_empty())
        && node
            .get("Value")
            .is_some_and(|v| v.is_string() || v.is_number());
    sensor
        || node
            .get("Children")
            .and_then(Value::as_array)
            .is_some_and(|children| children.iter().any(has_sensor))
}

/// Stop even if a different local service is trickling one byte per read.
struct LhmStream {
    stream: std::net::TcpStream,
    deadline: Instant,
}

impl std::io::Read for LhmStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or(std::io::ErrorKind::TimedOut)?;
        self.stream.set_read_timeout(Some(left))?;
        std::io::Read::read(&mut self.stream, buf)
    }
}

fn read_lhm_response(source: impl std::io::Read) -> Option<LhmStatus> {
    use std::io::{BufRead, BufReader, Read};

    // Bound the entire wire response too, including chunk framing.
    let mut reader = BufReader::new(source.take((LHM_MAX_HEADER + 2 * LHM_MAX_BODY) as u64));
    let mut header = String::new();
    let mut limited = reader.by_ref().take(LHM_MAX_HEADER as u64);
    loop {
        if limited.read_line(&mut header).ok()? == 0 {
            return None;
        }
        if header.ends_with("\r\n\r\n") {
            break;
        }
    }
    let mut lines = header.lines();
    let mut status = lines.next()?.split_ascii_whitespace();
    if !matches!(status.next()?, "HTTP/1.0" | "HTTP/1.1") {
        return None;
    }
    match status.next()? {
        "401" => {
            let basic = lines.any(|line| {
                line.split_once(':').is_some_and(|(key, value)| {
                    key.eq_ignore_ascii_case("WWW-Authenticate")
                        && value
                            .split_ascii_whitespace()
                            .next()
                            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("Basic"))
                })
            });
            return basic.then_some(LhmStatus::AuthenticationRequired);
        }
        "200" => {}
        _ => return None,
    }
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines.filter(|line| !line.is_empty()) {
        let (key, value) = line.split_once(':')?;
        if key.eq_ignore_ascii_case("Content-Length") {
            if length.is_some() {
                return None;
            }
            length = Some(value.trim().parse().ok()?);
        } else if key.eq_ignore_ascii_case("Transfer-Encoding") {
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return None;
            }
            chunked = true;
        }
    }
    let mut body = Vec::new();
    if chunked {
        if length.is_some() {
            return None;
        }
        let mut line = String::new();
        loop {
            line.clear();
            reader.by_ref().take(256).read_line(&mut line).ok()?;
            let n =
                usize::from_str_radix(line.strip_suffix("\r\n")?.split(';').next()?, 16).ok()?;
            if n > LHM_MAX_BODY - body.len() {
                return None;
            }
            if reader.by_ref().take(n as u64).read_to_end(&mut body).ok()? != n {
                return None;
            }
            let mut end = [0; 2];
            reader.read_exact(&mut end).ok()?;
            if end != *b"\r\n" {
                return None;
            }
            if n == 0 {
                break;
            }
        }
    } else {
        let cap = length.unwrap_or(LHM_MAX_BODY + 1);
        if length.is_some() && cap > LHM_MAX_BODY {
            return None;
        }
        let size = reader.take(cap as u64).read_to_end(&mut body).ok()?;
        if size > LHM_MAX_BODY || length.is_some_and(|expected| size != expected) {
            return None;
        }
    }
    let data: serde_json::Value =
        serde_json::from_slice(body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&body)).ok()?;
    data.get("Children")?
        .as_array()?
        .iter()
        .any(has_sensor)
        .then_some(LhmStatus::Ready)
}

/// Require a real LibreHardwareMonitor sensor tree. Neither a status line nor
/// an HTTP authentication challenge demonstrates that readings are available.
pub fn http_response_is_lhm_ready(response: &str) -> bool {
    read_lhm_response(response.as_bytes()) == Some(LhmStatus::Ready)
}

fn lhm_probe(host: &str, port: u16, path: &str, timeout: Duration) -> Option<LhmStatus> {
    use std::io::Write;
    let deadline = Instant::now().checked_add(timeout)?;
    let addr = format!("{host}:{port}")
        .parse::<std::net::SocketAddr>()
        .ok()?;
    if timeout.is_zero() || !addr.ip().is_loopback() {
        return None;
    }
    let mut stream = std::net::TcpStream::connect_timeout(&addr, timeout).ok()?;
    stream
        .set_write_timeout(Some(deadline.checked_duration_since(Instant::now())?))
        .ok()?;
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nAccept-Encoding: identity\r\n\r\n").ok()?;
    read_lhm_response(LhmStream { stream, deadline })
}

pub fn http_ready(host: &str, port: u16, path: &str, timeout: Duration) -> bool {
    lhm_probe(host, port, path, timeout) == Some(LhmStatus::Ready)
}

/// Waits for LHM and OpenRGB independently until `timeout`, returning which ports
/// became ready. When `required_dir` is `Some(dir)` (used with `--no-stop-existing`),
/// each component must ALSO have a running process inside `dir` so an unmanaged copy
/// already listening on 8085/6742 cannot spoof readiness of the managed backend.
pub fn wait_for_backends_in_dir(
    lhm_wanted: bool,
    openrgb_wanted: bool,
    required_dir: Option<&Path>,
    timeout: Duration,
) -> (bool, bool) {
    let (lhm, openrgb) = wait_for_backend_pair(
        lhm_wanted,
        openrgb_wanted,
        required_dir,
        required_dir,
        timeout,
    );
    (!lhm_wanted || lhm == LhmStatus::Ready, openrgb)
}

pub(crate) fn wait_for_backend_pair(
    lhm_wanted: bool,
    openrgb_wanted: bool,
    lhm_dir: Option<&Path>,
    openrgb_dir: Option<&Path>,
    timeout: Duration,
) -> (LhmStatus, bool) {
    let start = Instant::now();
    let mut lhm = LhmStatus::Unavailable;
    let mut openrgb = !openrgb_wanted;
    loop {
        if lhm_wanted
            && lhm == LhmStatus::Unavailable
            && processes_running(&[crate::LHM_EXE], lhm_dir)
        {
            let remaining = timeout.saturating_sub(start.elapsed());
            lhm = lhm_probe(
                "127.0.0.1",
                crate::LHM_PORT,
                "/data.json",
                remaining.min(Duration::from_millis(700)),
            )
            .unwrap_or(LhmStatus::Unavailable);
        }
        if !openrgb {
            let remaining = timeout.saturating_sub(start.elapsed());
            let proc_ok =
                openrgb_dir.is_none_or(|dir| processes_running(&[crate::OPENRGB_EXE], Some(dir)));
            openrgb = proc_ok
                && crate::openrgb::probe::status(remaining.min(Duration::from_millis(700)))
                    .count()
                    .is_some();
        }
        if ((!lhm_wanted || lhm != LhmStatus::Unavailable) && openrgb) || start.elapsed() >= timeout
        {
            return (lhm, openrgb);
        }
        std::thread::sleep(
            timeout
                .saturating_sub(start.elapsed())
                .min(Duration::from_millis(350)),
        );
    }
}

/// Waits for LHM and OpenRGB independently until `deadline`, returning which ports
/// became ready. Polling both in one loop keeps worst-case setup waiting bounded.
pub fn wait_for_backends(
    lhm_wanted: bool,
    openrgb_wanted: bool,
    timeout: Duration,
) -> (bool, bool) {
    wait_for_backends_in_dir(lhm_wanted, openrgb_wanted, None, timeout)
}

/// Registry root used by the autostart helpers. User keys are reached through
/// `HKEY_USERS\<SID>` so an elevated helper edits the signed-in user's own settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegRoot {
    LocalMachine,
    Users,
}

#[cfg(windows)]
mod reg {
    use super::{RegRoot, to_wide};
    use std::ffi::OsStr;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, HKEY_USERS, KEY_READ, KEY_WOW64_64KEY, KEY_WRITE,
        REG_BINARY, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegDeleteValueW, RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };

    pub struct Key(pub HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: The handle came from a successful RegOpenKeyExW/RegCreateKeyExW.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn root_handle(root: RegRoot) -> HKEY {
        match root {
            RegRoot::LocalMachine => HKEY_LOCAL_MACHINE,
            RegRoot::Users => HKEY_USERS,
        }
    }

    pub fn open(root: RegRoot, subkey: &str, write: bool) -> Result<Option<Key>, u32> {
        let wide = to_wide(OsStr::new(subkey));
        let access = KEY_WOW64_64KEY | if write { KEY_READ | KEY_WRITE } else { KEY_READ };
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated; the handle is wrapped so it is always closed.
        let rc = unsafe { RegOpenKeyExW(root_handle(root), wide.as_ptr(), 0, access, &mut hkey) };
        super::reg_open_status_to_option(rc).map(|opt| opt.map(|()| Key(hkey)))
    }

    pub fn create(root: RegRoot, subkey: &str) -> Result<Key, u32> {
        let wide = to_wide(OsStr::new(subkey));
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated; optional pointers are null as the API allows.
        let rc = unsafe {
            RegCreateKeyExW(
                root_handle(root),
                wide.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_READ | KEY_WRITE | KEY_WOW64_64KEY,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc == ERROR_SUCCESS { Ok(Key(hkey)) } else { Err(rc) }
    }

    /// Reads a value's raw bytes and type.
    pub fn query(key: &Key, name: &str) -> Option<(u32, Vec<u8>)> {
        let wide = to_wide(OsStr::new(name));
        let mut kind = 0u32;
        let mut size = 0u32;
        // SAFETY: Two-phase query; the buffer is allocated with the size Windows returned.
        unsafe {
            if RegQueryValueExW(
                key.0,
                wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut size,
            ) != ERROR_SUCCESS
            {
                return None;
            }
            let mut buf = vec![0u8; size as usize];
            if RegQueryValueExW(
                key.0,
                wide.as_ptr(),
                std::ptr::null(),
                &mut kind,
                buf.as_mut_ptr(),
                &mut size,
            ) != ERROR_SUCCESS
            {
                return None;
            }
            buf.truncate(size as usize);
            Some((kind, buf))
        }
    }

    pub fn utf16_bytes_to_string(bytes: &[u8]) -> String {
        let mut units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        while units.last() == Some(&0) {
            units.pop();
        }
        String::from_utf16_lossy(&units)
    }

    /// Lists `REG_SZ` / `REG_EXPAND_SZ` values as `(name, data)`.
    pub fn string_values(key: &Key) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut index = 0u32;
        loop {
            let mut name = vec![0u16; 16_384];
            let mut name_len = name.len() as u32;
            let mut kind = 0u32;
            let mut data = vec![0u8; 64 * 1024];
            let mut data_len = data.len() as u32;
            // SAFETY: Buffers are sized as declared; lengths are updated by the call.
            let rc = unsafe {
                RegEnumValueW(
                    key.0,
                    index,
                    name.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut data_len,
                )
            };
            if rc == ERROR_MORE_DATA {
                // A value bigger than any command line; not one we look for.
                index += 1;
                continue;
            }
            if rc != ERROR_SUCCESS {
                break;
            }
            index += 1;
            if kind == REG_SZ || kind == REG_EXPAND_SZ {
                name.truncate(name_len as usize);
                data.truncate(data_len as usize);
                out.push((String::from_utf16_lossy(&name), utf16_bytes_to_string(&data)));
            }
        }
        out
    }

    pub fn set_binary(key: &Key, name: &str, data: &[u8]) -> u32 {
        let wide = to_wide(OsStr::new(name));
        // SAFETY: `wide` is NUL-terminated and `data` is valid for its length.
        unsafe {
            RegSetValueExW(
                key.0,
                wide.as_ptr(),
                0,
                REG_BINARY,
                data.as_ptr(),
                data.len() as u32,
            )
        }
    }

    pub fn delete_value(key: &Key, name: &str) -> u32 {
        let wide = to_wide(OsStr::new(name));
        // SAFETY: `wide` is NUL-terminated.
        let rc = unsafe { RegDeleteValueW(key.0, wide.as_ptr()) };
        if rc == ERROR_FILE_NOT_FOUND { ERROR_SUCCESS } else { rc }
    }
}

#[cfg(any(windows, test))]
fn reg_open_status_to_option(rc: u32) -> Result<Option<()>, u32> {
    const ERROR_SUCCESS_CODE: u32 = 0;
    const ERROR_FILE_NOT_FOUND_CODE: u32 = 2;
    if rc == ERROR_SUCCESS_CODE {
        Ok(Some(()))
    } else if rc == ERROR_FILE_NOT_FOUND_CODE {
        Ok(None)
    } else {
        Err(rc)
    }
}

/// Returns true when `subkey` exists under `root` (for example checking whether
/// `HKEY_USERS\<SID>` is currently loaded).
#[cfg(windows)]
pub fn reg_key_exists(root: RegRoot, subkey: &str) -> bool {
    matches!(reg::open(root, subkey, false), Ok(Some(_)))
}

#[cfg(not(windows))]
pub fn reg_key_exists(_root: RegRoot, _subkey: &str) -> bool {
    false
}

/// Reads a string value (`REG_SZ` or `REG_EXPAND_SZ`, not expanded).
#[cfg(windows)]
pub fn reg_read_string(root: RegRoot, subkey: &str, name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ};
    let key = reg::open(root, subkey, false).ok()??;
    let (kind, bytes) = reg::query(&key, name)?;
    (kind == REG_SZ || kind == REG_EXPAND_SZ).then(|| reg::utf16_bytes_to_string(&bytes))
}

#[cfg(not(windows))]
pub fn reg_read_string(_root: RegRoot, _subkey: &str, _name: &str) -> Option<String> {
    None
}

/// Reads a value's raw bytes whatever its type.
#[cfg(windows)]
pub fn reg_read_binary(root: RegRoot, subkey: &str, name: &str) -> Option<Vec<u8>> {
    let key = reg::open(root, subkey, false).ok()??;
    reg::query(&key, name).map(|(_, bytes)| bytes)
}

#[cfg(not(windows))]
pub fn reg_read_binary(_root: RegRoot, _subkey: &str, _name: &str) -> Option<Vec<u8>> {
    None
}

/// Lists the string values of a key as `(name, data)`. A missing key gives an empty list.
#[cfg(windows)]
pub fn reg_string_values(root: RegRoot, subkey: &str) -> Vec<(String, String)> {
    reg::open(root, subkey, false)
        .ok()
        .flatten()
        .map(|key| reg::string_values(&key))
        .unwrap_or_default()
}

#[cfg(not(windows))]
pub fn reg_string_values(_root: RegRoot, _subkey: &str) -> Vec<(String, String)> {
    Vec::new()
}

/// Writes a `REG_BINARY` value, creating the key when needed.
#[cfg(windows)]
pub fn reg_write_binary(root: RegRoot, subkey: &str, name: &str, data: &[u8]) -> anyhow::Result<()> {
    let key = reg::create(root, subkey)
        .map_err(|rc| anyhow::anyhow!("open registry key {subkey} for writing (error {rc})"))?;
    match reg::set_binary(&key, name, data) {
        0 => Ok(()),
        rc => anyhow::bail!("write registry value {subkey}\\{name} (error {rc})"),
    }
}

#[cfg(not(windows))]
pub fn reg_write_binary(_root: RegRoot, _subkey: &str, _name: &str, _data: &[u8]) -> anyhow::Result<()> {
    anyhow::bail!("registry writes are only supported on Windows")
}

/// Deletes a value. A missing key or value counts as success; other open errors fail.
#[cfg(windows)]
pub fn reg_delete_value(root: RegRoot, subkey: &str, name: &str) -> anyhow::Result<()> {
    let Some(key) = reg::open(root, subkey, true)
        .map_err(|rc| anyhow::anyhow!("open registry key {subkey} for writing (error {rc})"))?
    else {
        return Ok(());
    };
    match reg::delete_value(&key, name) {
        0 => Ok(()),
        rc => anyhow::bail!("delete registry value {subkey}\\{name} (error {rc})"),
    }
}

#[cfg(not(windows))]
pub fn reg_delete_value(_root: RegRoot, _subkey: &str, _name: &str) -> anyhow::Result<()> {
    Ok(())
}

/// Current time as a Windows FILETIME (100 ns intervals since 1601-01-01).
pub fn filetime_now() -> u64 {
    const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;
    let since_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    UNIX_EPOCH_AS_FILETIME + since_unix.as_nanos() as u64 / 100
}

/// Expands `%NAME%` references with this process's environment. Unknown names are
/// kept as written.
pub fn expand_env_vars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(value) => out.push_str(&value),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_arguments_like_windows() {
        assert_eq!(quote_arg("abc"), "abc");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("a\"b"), "\"a\\\"b\"");
        assert_eq!(quote_arg("a\\"), "a\\");
        assert_eq!(quote_arg("a b\\"), "\"a b\\\\\"");
    }

    #[test]
    fn version_comparison_handles_missing_parts_prereleases_and_v_prefix() {
        assert!(version_at_least("2.2.0.0", "2.2.0"));
        assert!(version_at_least("2.2.1", "2.2.0"));
        assert!(version_at_least("2.10.0", "2.2.0"));
        assert!(!version_at_least("2.1.0", "2.2.0"));
        assert!(!version_at_least("2.2.0", "2.2.1"));
        assert!(version_at_least("2.2.0.0", "2.2.0.0"));

        // Leading v/V prefix and build metadata
        assert!(version_at_least("v3.0.0", "3.0.0"));
        assert!(version_at_least("V3.0.1", "v3.0.0"));
        assert!(version_at_least("3.0.0+build.1", "3.0.0"));

        // SemVer 2.0.0 prerelease precedence
        assert!(!version_at_least("3.0.0-beta.1", "3.0.0"));
        assert!(!version_at_least("3.0.0-rc.1", "3.0.0"));
        assert!(version_at_least("3.0.0", "3.0.0-beta.1"));
        assert!(version_at_least("3.0.0-beta.10", "3.0.0-beta.2"));
        assert!(!version_at_least("3.0.0-alpha.1", "3.0.0-beta.1"));
        assert!(version_at_least("3.0.0-beta.1", "3.0.0-beta.1"));

        // Invalid versions fail closed
        assert!(!version_at_least("", "2.2.0"));
        assert!(!version_at_least("not-a-version", "0.0.0"));
    }

    #[test]
    fn path_matches_normalizes_slashes_extended_prefix_and_boundaries() {
        let prefix = Path::new(r"C:\Program Files\Airglow\Backend");
        assert!(path_matches(
            Some(r"C:\Program Files\Airglow\Backend\OpenRGB\OpenRGB.exe"),
            Some(prefix)
        ));
        assert!(path_matches(
            Some(r"\\?\C:\Program Files\Airglow\Backend\LibreHardwareMonitor\LibreHardwareMonitor.exe"),
            Some(Path::new("C:/Program Files/Airglow/Backend/"))
        ));
        // Must not match sibling directory with shared string prefix.
        assert!(!path_matches(
            Some(r"C:\Program Files\Airglow\Backend2\OpenRGB.exe"),
            Some(prefix)
        ));
        assert!(!path_matches(None, Some(prefix)));
        assert!(path_matches(None, None));
    }

    #[test]
    fn schtasks_path_is_qualified_under_system32() {
        let p = schtasks_exe();
        assert_eq!(p.parent(), Some(system_directory().as_path()));
        #[cfg(windows)]
        assert!(p.is_absolute());
        assert_eq!(
            p.file_name().and_then(|s| s.to_str()).map(str::to_ascii_lowercase),
            Some("schtasks.exe".to_string())
        );
    }

    #[test]
    fn random_hex_returns_expected_length_and_uniqueness() {
        let a = random_hex(16);
        let b = random_hex(16);
        assert_eq!(a.len(), 32);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[cfg(windows)]
    #[test]
    fn system_and_program_files_roots_are_absolute() {
        assert!(windows_directory().is_absolute());
        assert!(program_files_dir().is_absolute());
    }

    #[test]
    fn write_atomic_and_open_no_reparse_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_atomic_write_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let path = dir.join("nested").join("file.json");
        write_atomic_no_reparse(&path, b"{\"ok\":true}\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"ok\":true}\n");
        let mut f = open_file_no_reparse(&path, false, true).unwrap();
        use std::io::Write;
        f.write_all(b"more\n").unwrap();
        drop(f);
        assert_eq!(std::fs::read(&path).unwrap(), b"{\"ok\":true}\nmore\n");

        // Non-append, non-create_new mode truncates a single-link file after handle check.
        let mut trunc = open_file_no_reparse(&path, false, false).unwrap();
        trunc.write_all(b"fresh").unwrap();
        drop(trunc);
        assert_eq!(std::fs::read(&path).unwrap(), b"fresh");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn dispose_handle_on_failure_deletes_create_new_file_on_drop() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_dispose_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("temp.bin");
        let file = open_file_no_reparse(&path, true, false).unwrap();
        assert!(path.exists());
        assert!(dispose_handle_on_failure(&file));
        drop(file);
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn open_file_no_reparse_rejects_hard_link_without_truncating() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_hardlink_test_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.txt");
        let link = dir.join("link.txt");
        std::fs::write(&target, b"preserve-me").unwrap();
        std::fs::hard_link(&target, &link).unwrap();

        assert!(open_file_no_reparse(&link, false, false).is_err());
        assert!(open_file_no_reparse(&link, false, true).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"preserve-me");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forbidden_device_prefix_blocks_bypasses() {
        assert!(has_forbidden_device_prefix(Path::new(r"\\.\C:\Windows\x.log")));
        assert!(has_forbidden_device_prefix(Path::new("//./C:/Windows/x.log")));
        assert!(has_forbidden_device_prefix(Path::new(
            r"\\?\GLOBALROOT\Device\HarddiskVolume3\Windows\x.log"
        )));
        assert!(has_forbidden_device_prefix(Path::new(
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\Windows\x.log"
        )));
        assert!(has_forbidden_device_prefix(Path::new(
            r"\\?\UNC\localhost\C$\Windows\x.log"
        )));
        assert!(!has_forbidden_device_prefix(Path::new(
            r"\\?\C:\Users\me\AppData\Local\Airglow\setup.log"
        )));
    }

    #[test]
    fn reg_open_status_distinguishes_missing_from_access_denied() {
        assert_eq!(reg_open_status_to_option(0), Ok(Some(())));
        assert_eq!(reg_open_status_to_option(2), Ok(None));
        assert_eq!(reg_open_status_to_option(5), Err(5));
    }

    #[test]
    fn classify_admin_membership_returns_none_when_indeterminate() {
        assert_eq!(classify_admin_membership(true, None, true, true), Some(true));
        assert_eq!(
            classify_admin_membership(false, Some(true), true, true),
            Some(true)
        );
        assert_eq!(
            classify_admin_membership(false, None, false, false),
            None
        );
        assert_eq!(
            classify_admin_membership(false, Some(false), true, false),
            None
        );
        assert_eq!(
            classify_admin_membership(false, Some(false), false, true),
            None
        );
        assert_eq!(
            classify_admin_membership(false, Some(false), false, false),
            Some(false)
        );
    }

    #[test]
    fn process_image_matches_checks_name_and_prefix() {
        let wanted = vec!["openrgb.exe".to_string()];
        let prefix = Path::new(r"C:\Program Files\Airglow\Backend");
        assert!(process_image_matches(
            r"C:\Program Files\Airglow\Backend\OpenRGB\OpenRGB.exe",
            &wanted,
            Some(prefix)
        ));
        assert!(!process_image_matches(
            r"C:\Windows\System32\notepad.exe",
            &wanted,
            Some(prefix)
        ));
        assert!(!process_image_matches(
            r"C:\Tools\OpenRGB\OpenRGB.exe",
            &wanted,
            Some(prefix)
        ));
        assert!(process_image_matches(
            r"C:\Tools\OpenRGB\OpenRGB.exe",
            &wanted,
            None
        ));
    }

    const LHM_FIXTURE: &str = r#"{"Children":[{"Text":"CPU","Children":[{"SensorId":"/cpu/0/load/0","Type":"Load","Value":"0 %"}]}]}"#;

    #[test]
    fn lhm_readiness_requires_a_sensor_tree_even_on_http_success() {
        let response = |body: &str| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        assert!(http_response_is_lhm_ready(&response(LHM_FIXTURE)));
        assert!(http_response_is_lhm_ready(&response(&format!(
            "\u{feff}{LHM_FIXTURE}"
        ))));
        for other in [
            "",
            "{}",
            "A different local service",
            r#"{"Children":[]}"#,
            r#"{"Children":[{"SensorId":"/cpu/0/load/0"}]}"#,
            r#"{"Children":[{"SensorId":"unrelated","Type":"Load","Value":"42"}]}"#,
            r#"{"sensor":{"SensorId":"/cpu/0/load/0","Type":"Load","Value":42}}"#,
        ] {
            assert!(!http_response_is_lhm_ready(&response(other)));
        }
        for code in ["201", "202", "204", "401", "500"] {
            assert!(!http_response_is_lhm_ready(&format!(
                "HTTP/1.1 {code} Other\r\n\r\n{LHM_FIXTURE}"
            )));
        }
        assert!(!http_response_is_lhm_ready("not an http response"));
    }

    #[test]
    fn lhm_authentication_is_reported_without_claiming_live_sensors() {
        let auth = "HTTP/1.1 401 Unauthorized\r\nwWw-Authenticate: Basic realm=\"LHM\"\r\n\r\n";
        assert_eq!(
            read_lhm_response(auth.as_bytes()),
            Some(LhmStatus::AuthenticationRequired)
        );
        assert!(!http_response_is_lhm_ready(auth));
        assert_eq!(
            read_lhm_response(auth.replace("Basic", "Bearer").as_bytes()),
            None
        );
        assert_eq!(
            read_lhm_response(auth.replace("wWw-", "X-").as_bytes()),
            None
        );
    }

    #[test]
    fn lhm_readiness_handles_split_reads_chunks_and_rejects_bad_lengths() {
        struct Fragments<'a>(&'a [u8]);
        impl std::io::Read for Fragments<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let max = buf.len().min(3);
                std::io::Read::read(&mut self.0, &mut buf[..max])
            }
        }
        let (a, b) = LHM_FIXTURE.split_at(16);
        let chunked = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n",
            b.len()
        );
        assert_eq!(
            read_lhm_response(Fragments(chunked.as_bytes())),
            Some(LhmStatus::Ready)
        );
        assert!(!http_response_is_lhm_ready(chunked.trim_end()));
        assert!(!http_response_is_lhm_ready(
            &chunked.replace("10\r\n", "ffffff\r\n")
        ));
        assert!(!http_response_is_lhm_ready(&chunked.replace(
            "Transfer-Encoding",
            "Content-Length: 8\r\nTransfer-Encoding"
        )));
        for size in [0, LHM_FIXTURE.len() + 1, LHM_MAX_BODY + 1] {
            assert!(!http_response_is_lhm_ready(&format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n{LHM_FIXTURE}"
            )));
        }
        assert!(!http_response_is_lhm_ready(&format!(
            "HTTP/1.1 200 OK\r\nX-Long: {}\r\n\r\n{LHM_FIXTURE}",
            "a".repeat(LHM_MAX_HEADER)
        )));
        assert!(http_response_is_lhm_ready(&format!(
            "HTTP/1.0 200 OK\r\n\r\n{LHM_FIXTURE}"
        )));
    }

    #[test]
    fn normalize_windows_path_folds_unicode_case() {
        assert_eq!(normalize_windows_path(r"C:\Testü\APP"), r"c:\testü\app");
        assert_eq!(
            normalize_windows_path(r"\\?\C:\Users\MÜLLER\Airglow/Backend/"),
            normalize_windows_path(r"c:\users\müller\airglow\backend")
        );
    }

    #[test]
    fn normalize_windows_path_maps_unc_extended_prefix_before_stripping() {
        assert_eq!(
            normalize_windows_path(r"\\?\UNC\FileServer\Share\Folder\"),
            r"\\fileserver\share\folder"
        );
        assert_eq!(
            normalize_windows_path(r"//?/unc/FileServer/Share/Folder/"),
            r"\\fileserver\share\folder"
        );
        assert_eq!(
            normalize_windows_path(r"\\?\UNC\FileServer\Share\Folder"),
            normalize_windows_path(r"\\FileServer\Share\Folder\")
        );
    }

    #[test]
    fn is_disallowed_non_user_sid_rejects_system_and_group_sids() {
        for bad in [
            "S-1-5-18",
            "s-1-5-18",
            "S-1-5-19",
            "S-1-5-20",
            "S-1-5-32-544",
            "S-1-5-32-545",
            "S-1-1-0",
            "S-1-5-11",
            "S-1-5-80-12345",
            "not-a-sid",
        ] {
            assert!(is_disallowed_non_user_sid(bad, None), "should reject {bad}");
        }
        // Non-user SID_NAME_USE values (Group=2, Alias=4, WellKnownGroup=5, Computer=9) are rejected.
        for kind in [2u32, 4, 5, 9] {
            assert!(is_disallowed_non_user_sid(
                "S-1-5-21-100-200-300-512",
                Some(kind)
            ));
        }
        assert!(!is_disallowed_non_user_sid("S-1-5-21-100-200-300-1001", None));
        assert!(!is_disallowed_non_user_sid(
            "S-1-5-21-100-200-300-1001",
            Some(1)
        ));
        assert!(!is_disallowed_non_user_sid("S-1-12-1-100-200-300-400", None));

        #[cfg(windows)]
        {
            assert_eq!(resolve_user_sid("S-1-5-18"), None);
            assert_eq!(resolve_user_sid("S-1-5-19"), None);
            assert_eq!(resolve_user_sid("S-1-5-20"), None);
            assert_eq!(resolve_user_sid("S-1-5-32-544"), None);
            assert_eq!(
                resolve_user_sid("S-1-5-21-111111111-222222222-333333333-1001").as_deref(),
                Some("S-1-5-21-111111111-222222222-333333333-1001")
            );
        }
    }

    #[test]
    fn classify_standard_non_admin_token_handles_split_token_uac_and_standard_users() {
        // Split-token admin (un-elevated): TokenElevationTypeLimited (3) => NOT standard user
        assert!(!classify_standard_non_admin_token(false, 3, false));
        // Elevated split-token admin: TokenElevationTypeFull (2) => NOT standard user
        assert!(!classify_standard_non_admin_token(true, 2, true));
        // EnableLUA=0 admin: TokenElevationTypeDefault (1) + admin group member => NOT standard user
        assert!(!classify_standard_non_admin_token(false, 1, true));
        assert!(!classify_standard_non_admin_token(true, 1, false));
        // True standard non-admin user (local, Entra ID, AD): Default (1) + !elevated + !admin
        assert!(classify_standard_non_admin_token(false, 1, false));
    }

    #[test]
    fn account_matches_identity_matches_self_and_rejects_other_users() {
        let sid = Some("S-1-12-1-10-20-30-40");
        assert!(account_matches_identity(
            "",
            Some("AzureAD"),
            Some("Alex"),
            Some("AzureAD"),
            Some("alex"),
            sid
        ));
        assert!(account_matches_identity(
            "alex",
            Some("AzureAD"),
            Some("Alex"),
            None,
            None,
            sid
        ));
        assert!(account_matches_identity(
            r"AZUREAD\Alex",
            Some("AzureAD"),
            Some("Alex"),
            None,
            None,
            sid
        ));
        assert!(account_matches_identity(
            r".\alex",
            Some("DESKTOP-1"),
            Some("Alex"),
            None,
            None,
            sid
        ));
        assert!(account_matches_identity(
            "s-1-12-1-10-20-30-40",
            Some("AzureAD"),
            Some("Alex"),
            None,
            None,
            sid
        ));
        assert!(!account_matches_identity(
            r"DESKTOP-1\OtherUser",
            Some("DESKTOP-1"),
            Some("Alex"),
            Some("DESKTOP-1"),
            Some("Alex"),
            sid
        ));
        assert!(!account_matches_identity(
            "OtherUser",
            Some("DESKTOP-1"),
            Some("Alex"),
            Some("DESKTOP-1"),
            Some("Alex"),
            sid
        ));
    }

    #[cfg(windows)]
    #[test]
    fn trusted_ancestor_root_allows_mounted_parent_but_blocks_child_junction() {
        use std::io::Write;
        let sandbox = std::env::temp_dir().join(format!(
            "airglow_mount_reparse_{}_{}",
            std::process::id(),
            random_hex(6)
        ));
        let real_ssd = sandbox.join("real_ssd_volume");
        let mounted_users = sandbox.join("mounted_users");
        let evil_target = sandbox.join("evil_target");
        std::fs::create_dir_all(real_ssd.join("Alex\\AppData\\Local\\Airglow")).unwrap();
        std::fs::create_dir_all(&evil_target).unwrap();

        // Create an NTFS junction `mounted_users -> real_ssd_volume` (no elevation required).
        let mk1 = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &mounted_users.to_string_lossy(),
                &real_ssd.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(mk1.status.success(), "{mk1:?}");

        let trusted_local_appdata = mounted_users.join("Alex\\AppData\\Local");
        let valid_log = trusted_local_appdata.join("Airglow\\setup.log");

        // Without trusted-root canonicalization, `mounted_users` is a reparse point and fails.
        assert!(reject_reparse_points_with_root(&valid_log, None).is_err());

        // With `trusted_local_appdata` as the trusted ancestor root, writing inside `Airglow` succeeds!
        let mut f =
            open_file_no_reparse_with_root(&valid_log, true, false, Some(&trusted_local_appdata))
                .unwrap();
        f.write_all(b"mounted-ok\n").unwrap();
        drop(f);
        assert_eq!(
            std::fs::read(real_ssd.join("Alex\\AppData\\Local\\Airglow\\setup.log")).unwrap(),
            b"mounted-ok\n"
        );

        // A junction AT `Airglow` (below `trusted_local_appdata`) MUST still be blocked!
        std::fs::remove_dir_all(real_ssd.join("Alex\\AppData\\Local\\Airglow")).unwrap();
        let junction_airglow = trusted_local_appdata.join("Airglow");
        let mk2 = Command::new("cmd.exe")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction_airglow.to_string_lossy(),
                &evil_target.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(mk2.status.success(), "{mk2:?}");
        assert!(
            open_file_no_reparse_with_root(
                &junction_airglow.join("setup.log"),
                true,
                false,
                Some(&trusted_local_appdata)
            )
            .is_err()
        );
        assert!(!evil_target.join("setup.log").exists());

        // Remove junctions safely before deleting target folders.
        let _ = std::fs::remove_dir(&junction_airglow);
        let _ = std::fs::remove_dir(&mounted_users);
        let _ = std::fs::remove_dir_all(&sandbox);
    }

    #[cfg(windows)]
    #[test]
    fn create_admin_only_temp_dir_applies_protected_dacl() {
        use windows_sys::Win32::Security::{
            DACL_SECURITY_INFORMATION, GetFileSecurityW, GetSecurityDescriptorControl,
            SE_DACL_PROTECTED,
        };
        let dir = create_admin_only_temp_dir("airglow-dacl-test").unwrap();
        assert!(dir.is_dir());
        std::fs::write(dir.join("probe.txt"), b"ok").unwrap();

        let wide = to_wide(dir.as_os_str());
        let mut needed = 0u32;
        unsafe {
            GetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                0,
                &mut needed,
            );
            assert!(needed > 0);
            let mut sd = vec![0u8; needed as usize];
            let ok = GetFileSecurityW(
                wide.as_ptr(),
                DACL_SECURITY_INFORMATION,
                sd.as_mut_ptr().cast(),
                needed,
                &mut needed,
            );
            assert_ne!(ok, 0);
            let mut control = 0u16;
            let mut rev = 0u32;
            let ctrl_ok = GetSecurityDescriptorControl(sd.as_mut_ptr().cast(), &mut control, &mut rev);
            assert_ne!(ctrl_ok, 0);
            assert_ne!(
                control & SE_DACL_PROTECTED,
                0,
                "staging dir DACL must have SE_DACL_PROTECTED set to block C:\\Windows\\Temp inheritance"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn product_or_file_version_reads_pe_version_and_pipe_types_are_preserved() {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_TYPE_CHAR, FILE_TYPE_DISK, FILE_TYPE_PIPE, FILE_TYPE_UNKNOWN,
        };
        assert!(is_redirected_file_type(FILE_TYPE_PIPE));
        assert!(is_redirected_file_type(FILE_TYPE_DISK));
        assert!(!is_redirected_file_type(FILE_TYPE_CHAR));
        assert!(!is_redirected_file_type(FILE_TYPE_UNKNOWN));

        let k32 = system_exe("kernel32.dll");
        let ver = product_or_file_version(&k32).expect("kernel32.dll should carry version info");
        assert!(version_at_least(&ver, "10.0.0"), "ver={ver}");
        assert_eq!(format_version_tuple((3, 1, 0, 0)), "3.1.0");
        assert_eq!(format_version_tuple((3, 1, 0, 7)), "3.1.0.7");
    }

    #[test]
    fn setup_must_wait_for_the_tray_app_to_release_fans_itself() {
        assert!(!backend_stop_fallback_allowed("Airglow.exe"));
        assert!(!backend_stop_fallback_allowed("AIRGLOW.EXE"));
        assert!(!backend_stop_fallback_allowed("other.exe"));
        assert!(backend_stop_fallback_allowed("openrgb.exe"));
        assert!(backend_stop_fallback_allowed("LibreHardwareMonitor.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn post_wm_close_delivers_graceful_close_to_verified_process_window() {
        use std::sync::mpsc;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, WM_CLOSE, WS_POPUP,
        };

        let (ready_tx, ready_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let handle = std::thread::spawn(move || unsafe {
            let class = to_wide(OsStr::new("STATIC"));
            let title = to_wide(OsStr::new("AirglowCloseTest"));
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            ready_tx.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut got_close = false;
            while Instant::now() < deadline {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_CLOSE {
                        got_close = true;
                    }
                }
                if got_close {
                    break;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = DestroyWindow(hwnd);
            done_tx.send(got_close).unwrap();
        });

        ready_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let exe = std::env::current_exe().unwrap();
        let exe_name = exe.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
        let vh = open_verified_query_handle(
            std::process::id(),
            &exe_name,
            std::slice::from_ref(&exe_name),
            exe.parent(),
        )
        .expect("current test binary handle should verify");
        let posted = post_wm_close_to_pids(&[vh.pid]);
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(vh.handle);
        }
        assert!(posted >= 1);
        assert!(done_rx.recv_timeout(Duration::from_secs(3)).unwrap());
        handle.join().unwrap();
    }
}
