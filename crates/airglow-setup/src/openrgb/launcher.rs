//! Fixed-purpose Windows sign-in wrapper. Its only child is the adjacent
//! pinned OpenRGB.exe. Configuration is scoped to the child's environment.
#![windows_subsystem = "windows"]
mod server;

fn protected_root() -> std::io::Result<std::path::PathBuf> {
    use std::{ffi::c_void, os::windows::ffi::OsStringExt};
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            key: *mut c_void,
            subkey: *const u16,
            name: *const u16,
            flags: u32,
            value_type: *mut u32,
            data: *mut c_void,
            bytes: *mut u32,
        ) -> u32;
    }
    // Match the installer’s HKLM ProgramFilesDir lookup. Ignore user environment
    // variables and never fall back to another directory if verification fails.
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let key = wide(r"SOFTWARE\Microsoft\Windows\CurrentVersion");
    let name = wide("ProgramFilesDir");
    let mut buffer = vec![0u16; 32_768];
    let mut bytes = (buffer.len() * 2) as u32;
    // SAFETY: HKLM is a predefined handle. Both input strings are terminated
    // and the output buffer remains allocated for the entire query.
    let status = unsafe {
        RegGetValueW(
            -2147483646i32 as isize as *mut c_void, // HKEY_LOCAL_MACHINE
            key.as_ptr(),
            name.as_ptr(),
            0x0001_0002, // RRF_SUBKEY_WOW6464KEY | RRF_RT_REG_SZ
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != 0 {
        return Err(std::io::Error::from_raw_os_error(status as i32));
    }
    let length = buffer.iter().position(|&b| b == 0).unwrap_or_default();
    let root = std::path::PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length]));
    if !root.is_absolute() {
        return Err(std::io::Error::other("Missing Program Files location"));
    }
    root.join("Airglow").canonicalize()
}

fn run() -> std::io::Result<bool> {
    let exe = std::env::current_exe()?;
    let Some(bin) = exe.parent() else {
        return Err(std::io::Error::other("Missing launcher directory"));
    };
    if std::env::args_os().len() != 1
        || exe.file_name() != Some(server::LAUNCHER.as_ref())
        || bin.file_name() != Some(server::OPENRGB_DIR_NAME.as_ref())
    {
        return Err(std::io::Error::other(
            "Unexpected launcher origin or arguments",
        ));
    }
    server::check_path(&exe)?;
    let backend = bin
        .parent()
        .ok_or_else(|| std::io::Error::other("Missing backend"))?;
    let root = protected_root()?;
    let real_backend = backend.canonicalize()?;
    if !real_backend.starts_with(&root) || real_backend == root {
        return Err(std::io::Error::other("Unexpected backend location"));
    }
    if !server::port_is_free() {
        return Ok(true);
    }
    Ok(server::command(backend)?.status()?.success())
}

fn main() -> std::process::ExitCode {
    // Stay attached to the task. Its restart policy should see child failures.
    match run() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        _ => std::process::ExitCode::FAILURE,
    }
}
