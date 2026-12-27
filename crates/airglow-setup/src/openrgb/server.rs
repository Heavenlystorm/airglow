//! Shared by the elevated helper and the fixed-purpose sign-in launcher.
//! Keep this module std-only. Neither entry point uses a command interpreter.

use std::{fs, io, path::Path, process::Command};

pub const OPENRGB_DIR_NAME: &str = "OpenRGB";
pub const OPENRGB_EXE: &str = "OpenRGB.exe";
pub const PROFILE_ROOT: &str = "OpenRGBProfile";
pub const LAUNCHER: &str = "AirglowOpenRGB.exe";

/// An external SDK or another application can start between setup and sign-in.
/// Do not start a second detector when the configured endpoint is already in use.
pub(crate) fn port_is_free() -> bool {
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 6742)).is_ok()
}

pub const OPENRGB_SERVER_ARGS: &[&str] = &[
    "--server",
    "--server-host",
    "127.0.0.1",
    "--server-port",
    "6742",
    "--noautoconnect",
];

/// Verify the entire chain without following junctions, including directories
/// that could have changed since the scheduled task was registered.
pub(crate) fn check_path(path: &Path) -> io::Result<()> {
    for entry in path.ancestors() {
        let metadata = fs::symlink_metadata(entry)?;
        #[cfg(windows)]
        let redirected = {
            use std::os::windows::fs::MetadataExt;
            metadata.file_attributes() & 0x400 != 0 // FILE_ATTRIBUTE_REPARSE_POINT
        };
        #[cfg(not(windows))]
        let redirected = metadata.is_symlink();
        if redirected || (entry != path && !metadata.is_dir()) {
            return Err(io::Error::other("Refusing a redirected OpenRGB path"));
        }
    }
    Ok(())
}

pub(crate) fn command(backend: &Path) -> io::Result<Command> {
    if !backend.is_absolute()
        || backend
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(io::Error::other("Invalid managed OpenRGB directory"));
    }
    let bin = backend.join(OPENRGB_DIR_NAME);
    let exe = bin.join(OPENRGB_EXE);
    let appdata = backend.join(PROFILE_ROOT);
    let profile = appdata.join(OPENRGB_DIR_NAME);
    let settings = profile.join("OpenRGB.json");
    check_path(&exe)?;
    check_path(&settings)?;
    if !exe.is_file() || !settings.is_file() {
        return Err(io::Error::other("Managed OpenRGB files are missing"));
    }
    let mut cmd = Command::new(exe);
    cmd.current_dir(&bin)
        // OpenRGB 1.1 creates and loads %APPDATA%\OpenRGB before --config.
        .env("APPDATA", &appdata)
        .env_remove("QT_PLUGIN_PATH")
        .env_remove("QT_QPA_PLATFORM_PLUGIN_PATH")
        .args(OPENRGB_SERVER_ARGS)
        .arg("--config")
        .arg(profile);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    Ok(cmd)
}

/// A standard desktop process cannot always read the command line of the
/// elevated, managed task. Bind the fixed command above to its child PID and
/// creation time in the administrator-owned profile. A stale record confers
/// no rights after a PID is reused. Failure only disables in-app sizing.
pub(crate) fn start(backend: &Path) -> io::Result<std::process::Child> {
    use std::process::Stdio;
    let child = command(backend)?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        if let Some(birth) = started_at(child.as_raw_handle()) {
            let _ = publish_session(backend, child.id(), birth);
        }
    }
    Ok(child)
}

#[cfg(windows)]
pub(crate) const SESSION: &str = "AirglowOpenRGB.session";

#[cfg(windows)]
pub(crate) fn session_bytes(pid: u32, birth: u64) -> String {
    format!("airglow-openrgb-profile-v1 {pid} {birth}\n")
}

#[cfg(windows)]
pub(crate) fn started_at(handle: std::os::windows::io::RawHandle) -> Option<u64> {
    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetProcessTimes(
            process: std::os::windows::io::RawHandle,
            created: *mut FileTime,
            exited: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let [mut created, mut exited, mut kernel, mut user] = [FileTime::default(); 4];
    // SAFETY: all four outputs match FILETIME. The caller keeps the child
    // or query handle alive for this call. No ownership is transferred.
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) };
    let time = (u64::from(created.high) << 32) | u64::from(created.low);
    (ok != 0 && time != 0).then_some(time)
}

#[cfg(windows)]
pub(crate) const SESSION_ACL: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)";

/// Set the owner when creating the new temporary file. Inheriting a
/// directory DACL alone may leave the interactive account as file owner.
/// The standalone sign-in launcher is compiled with the standard library only.
#[cfg(windows)]
fn create_receipt(path: &Path, sddl: &str) -> io::Result<fs::File> {
    use std::{
        ffi::c_void,
        os::windows::{ffi::OsStrExt, io::FromRawHandle},
    };
    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit: i32,
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const SecurityAttributes,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn LocalFree(pointer: *mut c_void) -> *mut c_void;
    }
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(io::Error::other("Invalid session record path"));
    }
    name.push(0);
    let text: Vec<_> = sddl.encode_utf16().chain([0]).collect();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: both UTF-16 buffers are NUL-terminated. The descriptor and
    // SECURITY_ATTRIBUTES remain live until CreateFileW returns. CREATE_NEW
    // never modifies an existing file. Success transfers exactly one handle.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
            || descriptor.is_null()
        {
            return Err(io::Error::last_os_error());
        }
        let security = SecurityAttributes {
            length: std::mem::size_of::<SecurityAttributes>() as u32,
            descriptor,
            inherit: 0,
        };
        let handle = CreateFileW(
            name.as_ptr(),
            0x4000_0000, // GENERIC_WRITE
            0,
            &security,
            1,           // CREATE_NEW
            0x0020_0080, // FILE_FLAG_OPEN_REPARSE_POINT | FILE_ATTRIBUTE_NORMAL
            std::ptr::null_mut(),
        );
        let result = if handle as isize == -1 {
            Err(io::Error::last_os_error())
        } else {
            Ok(fs::File::from_raw_handle(handle))
        };
        LocalFree(descriptor);
        result
    }
}

#[cfg(windows)]
pub(crate) fn publish_session(backend: &Path, pid: u32, birth: u64) -> io::Result<()> {
    publish_record(backend, pid, birth, SESSION_ACL)
}

#[cfg(windows)]
fn publish_record(backend: &Path, pid: u32, birth: u64, sddl: &str) -> io::Result<()> {
    use std::io::Write;
    let parent = backend.join(PROFILE_ROOT);
    check_path(&parent)?;
    let target = parent.join(SESSION);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.is_file() => check_path(&target)?,
        Ok(_) => return Err(io::Error::other("Invalid OpenRGB session record")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    // Never open an existing file for writing through a link. Publish the
    // completed record by replacing the directory entry atomically.
    let tmp = parent.join(format!(".{SESSION}-{pid}-{birth}.tmp"));
    let mut out = create_receipt(&tmp, sddl)?;
    let result = out
        .write_all(session_bytes(pid, birth).as_bytes())
        .and_then(|_| out.sync_all());
    drop(out);
    let result = result.and_then(|_| fs::rename(&tmp, target));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(all(windows, test))]
#[test]
fn session_publication_is_atomic_and_never_opens_a_preexisting_temporary_file() {
    // Test the same create-new path without needing administrative ownership
    // or a running service. Only the creating test account needs access.
    let acl = "D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)";
    let root = std::env::temp_dir().join(format!(
        "Airglow test receipt {}",
        crate::win::random_hex(12)
    ));
    let parent = root.join(PROFILE_ROOT);
    fs::create_dir(&root).unwrap();
    fs::create_dir(&parent).unwrap();
    let target = parent.join(SESSION);
    publish_record(&root, 50, 201, acl).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), session_bytes(50, 201));
    let collision = parent.join(format!(".{SESSION}-51-202.tmp"));
    fs::write(&collision, b"preserve").unwrap();
    assert!(publish_record(&root, 51, 202, acl).is_err());
    assert_eq!(fs::read(&collision).unwrap(), b"preserve");
    assert_eq!(fs::read_to_string(&target).unwrap(), session_bytes(50, 201));
    fs::remove_file(collision).unwrap();
    publish_record(&root, 51, 202, acl).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), session_bytes(51, 202));
    fs::remove_file(target).unwrap();
    fs::remove_dir(parent).unwrap();
    fs::remove_dir(root).unwrap();
}
