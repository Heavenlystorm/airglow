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

/// Attaches to the parent console on Windows so GUI-subsystem CLI invocations
/// (`--help`, `--version`, `--status`) still print to PowerShell / cmd.exe.
pub fn attach_parent_console() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: Best-effort console attachment; failure is harmless when launched without a console.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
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

/// Rejects writing to `path` if it uses a forbidden device/verbatim prefix or if the file
/// itself or any existing ancestor directory is a reparse point (NTFS junction or symlink).
pub fn reject_reparse_points_for_write(path: &Path) -> anyhow::Result<()> {
    if has_forbidden_device_prefix(path) {
        anyhow::bail!(
            "Refusing to write through device or verbatim namespace path: {}",
            path.display()
        );
    }
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor.parent().is_none() {
            continue;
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

/// Resolves the deepest existing ancestor of `path` via `GetFinalPathNameByHandleW`
/// (normalizing Windows 8.3 short names, `\\?\C:\`, etc. and rejecting reparse points),
/// then re-appends any non-existent trailing path components.
#[cfg(windows)]
pub fn resolve_deepest_existing_final_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_NORMALIZED, GetFileInformationByHandle,
        GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };

    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match std::fs::OpenOptions::new()
            .access_mode(0)
            .share_mode(0x7)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(ancestor)
        {
            Ok(file) => {
                let handle = file.as_raw_handle();
                // SAFETY: `info` is plain data initialized to zero; `handle` is owned by `file`.
                let final_str = unsafe {
                    let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
                    if GetFileInformationByHandle(handle, &mut info) == 0 {
                        return None;
                    }
                    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                        return None;
                    }
                    let mut final_buf = vec![0u16; 512];
                    let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
                    let mut len = GetFinalPathNameByHandleW(
                        handle,
                        final_buf.as_mut_ptr(),
                        final_buf.len() as u32,
                        flags,
                    ) as usize;
                    if len >= final_buf.len() {
                        final_buf.resize(len + 1, 0);
                        len = GetFinalPathNameByHandleW(
                            handle,
                            final_buf.as_mut_ptr(),
                            final_buf.len() as u32,
                            flags,
                        ) as usize;
                    }
                    if len == 0 || len >= final_buf.len() {
                        return None;
                    }
                    String::from_utf16_lossy(&final_buf[..len])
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

/// Verifies that an already-opened file handle is not itself a reparse point and resolves
/// to the expected non-redirected path, closing the `GetFileAttributesW` -> `CreateFile`
/// TOCTOU gap.
#[cfg(windows)]
fn verify_handle_no_reparse(file: &std::fs::File, expected_path: &Path) -> anyhow::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_NAME_NORMALIZED,
        GetFileInformationByHandle, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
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
        let mut final_buf = vec![0u16; 512];
        let flags = FILE_NAME_NORMALIZED | VOLUME_NAME_DOS;
        let mut len = GetFinalPathNameByHandleW(
            handle,
            final_buf.as_mut_ptr(),
            final_buf.len() as u32,
            flags,
        ) as usize;
        if len >= final_buf.len() {
            final_buf.resize(len + 1, 0);
            len = GetFinalPathNameByHandleW(
                handle,
                final_buf.as_mut_ptr(),
                final_buf.len() as u32,
                flags,
            ) as usize;
        }
        if len == 0 || len >= final_buf.len() {
            anyhow::bail!(
                "Could not verify final path for {}",
                expected_path.display()
            );
        }
        let final_path = String::from_utf16_lossy(&final_buf[..len]);
        let Some(expected_long) = full_long_path(expected_path) else {
            anyhow::bail!(
                "Could not resolve expected path for {}",
                expected_path.display()
            );
        };
        if normalize_windows_path(&final_path) != normalize_windows_path(&expected_long) {
            anyhow::bail!(
                "Refusing to write through redirected path {} (resolved to {})",
                expected_path.display(),
                final_path
            );
        }
    }
    Ok(())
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
    use anyhow::Context;
    reject_reparse_points_for_write(path)?;
    let mut opts = std::fs::OpenOptions::new();
    if create_new {
        opts.write(true).create_new(true);
    } else if append {
        opts.create(true).append(true);
    } else {
        // Use OPEN_ALWAYS instead of CREATE_ALWAYS so existing files/hard links are not
        // truncated before `verify_handle_no_reparse` inspects the opened handle.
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
    if let Err(e) = verify_handle_no_reparse(&file, path) {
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

#[cfg(windows)]
pub fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: All pointers point to valid stack locals for the duration of each call.
    unsafe {
        let mut token = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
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
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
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

/// Resolves a Windows account name (`DOMAIN\User`, UPN, or SID string) to its
/// canonical SID string (`S-1-5-21-...`), falling back to the current token user
/// when `account` matches the current `USERDOMAIN\USERNAME`.
#[cfg(windows)]
pub fn resolve_user_sid(account: &str) -> Option<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSidToSidW,
    };
    use windows_sys::Win32::Security::{LookupAccountNameW, SID_NAME_USE};

    let trimmed = account.trim();
    if trimmed.is_empty() {
        return current_user_sid();
    }
    if trimmed.starts_with("S-1-") || trimmed.starts_with("s-1-") {
        let wide = to_wide(OsStr::new(trimmed));
        let mut sid = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated; returned SID is freed via `LocalFree`.
        let valid = unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) != 0 };
        if valid && !sid.is_null() {
            unsafe { LocalFree(sid) };
            return Some(trimmed.to_ascii_uppercase());
        }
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
                        return Some(sid_str);
                    }
                }
            }
        }
    }

    // Fallback: if `account` matches the current process's user name, return its token SID.
    let current = crate::paths::default_user();
    if trimmed.to_lowercase() == current.to_lowercase() {
        return current_user_sid();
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

/// Normalizes a Windows path for prefix/equality comparisons: strips `\\?\`, converts `/`
/// to `\`, trims trailing separators, and folds Unicode case (matching NTFS case-insensitivity
/// for non-ASCII usernames and directory names).
pub fn normalize_windows_path(raw: &str) -> String {
    let stripped = raw
        .trim()
        .strip_prefix(r"\\?\")
        .or_else(|| raw.trim().strip_prefix("//?/"))
        .unwrap_or(raw.trim());
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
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

/// Terminates matching processes by image name and optional path prefix.
/// Returns the names of processes successfully asked to terminate.
pub fn kill_processes(
    names: &[&str],
    path_prefix: Option<&Path>,
    log: &crate::log::Log,
) -> Vec<String> {
    let mut killed = Vec::new();
    let wanted: Vec<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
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
        } else {
            log.warn(format!("Could not stop {} (PID {})", proc.name, proc.pid));
        }
    }
    if !killed.is_empty() {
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
        let ok = matched && TerminateProcess(handle, 1) != 0;
        CloseHandle(handle);
        ok
    }
}

#[cfg(not(windows))]
fn terminate_pid(_pid: u32, _wanted_names: &[String], _path_prefix: Option<&Path>) -> bool {
    false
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

/// Evaluates the leading bytes of an HTTP response from LHM's web server.
/// Accepts HTTP 2xx as well as HTTP 401 carrying a `WWW-Authenticate:` header (for users who
/// enabled Basic Auth in LibreHardwareMonitor).
pub fn http_response_is_lhm_ready(head: &str) -> bool {
    let mut parts = head.split_whitespace();
    let Some(proto) = parts.next() else {
        return false;
    };
    if !proto.to_ascii_uppercase().starts_with("HTTP/") {
        return false;
    }
    let Some(code) = parts.next() else {
        return false;
    };
    if matches!(code, "200" | "201" | "202" | "204") {
        return true;
    }
    if code == "401" {
        return head.to_ascii_lowercase().contains("www-authenticate:");
    }
    false
}

/// Checks that LHM's `/data.json` answers with an HTTP 2xx status (or 401 Basic Auth challenge).
pub fn http_ready(host: &str, port: u16, path: &str, timeout: Duration) -> bool {
    use std::io::{Read, Write};
    let Ok(addr) = format!("{host}:{port}").parse() else {
        return false;
    };
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 512];
    match stream.read(&mut buf) {
        Ok(n) if n > 0 => {
            let head = String::from_utf8_lossy(&buf[..n]);
            http_response_is_lhm_ready(&head)
        }
        _ => false,
    }
}

/// Waits for LHM and OpenRGB independently until `deadline`, returning which ports
/// became ready. Polling both in one loop keeps worst-case setup waiting bounded.
pub fn wait_for_backends(
    lhm_wanted: bool,
    openrgb_wanted: bool,
    timeout: Duration,
) -> (bool, bool) {
    let start = Instant::now();
    let mut lhm = !lhm_wanted;
    let mut openrgb = !openrgb_wanted;
    loop {
        if !lhm {
            lhm = http_ready(
                "127.0.0.1",
                crate::LHM_PORT,
                "/data.json",
                Duration::from_millis(700),
            );
        }
        if !openrgb {
            openrgb = tcp_ready("127.0.0.1", crate::OPENRGB_PORT, Duration::from_millis(700));
        }
        if (lhm && openrgb) || start.elapsed() >= timeout {
            return (lhm, openrgb);
        }
        std::thread::sleep(Duration::from_millis(350));
    }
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

    #[test]
    fn http_response_is_lhm_ready_accepts_2xx_and_401_basic_auth() {
        assert!(http_response_is_lhm_ready(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{}"
        ));
        assert!(http_response_is_lhm_ready(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"LHM\"\r\n\r\n"
        ));
        assert!(!http_response_is_lhm_ready(
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n"
        ));
        assert!(!http_response_is_lhm_ready(
            "HTTP/1.1 500 Internal Server Error\r\n\r\n"
        ));
        assert!(!http_response_is_lhm_ready("not an http response"));
    }

    #[test]
    fn normalize_windows_path_folds_unicode_case() {
        assert_eq!(
            normalize_windows_path(r"\\?\C:\Users\MÜLLER\Airglow/Backend/"),
            normalize_windows_path(r"c:\users\müller\airglow\backend")
        );
    }
}
