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
pub(super) fn check_path(path: &Path) -> io::Result<()> {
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
