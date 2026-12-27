//! Settings for the private OpenRGB profile managed by Airglow.
//! OpenRGB's global configuration is never an input or a migration source.

use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Component, Path};

use serde_json::{Map, Value, json};

pub(crate) mod probe;
pub(crate) mod server;

const MAX_SETTINGS: u64 = 8 * 1024 * 1024;
const SETTINGS: &str = "OpenRGB.json";

// SYSTEM and Administrators own the directory and all writes. An interactive
// standard account may read settings for a lighting-only installation.
#[cfg(windows)]
const PROFILE_ACL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)";

#[cfg(windows)]
fn ensure_protected_directory(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            crate::win::create_protected_dir_with_sddl(path, PROFILE_ACL)
                .map_err(io::Error::other)?;
        }
        Err(e) => return Err(e),
        Ok(meta) if !meta.is_dir() => {
            return Err(io::Error::other("OpenRGB profile is not a directory"));
        }
        Ok(_) => {}
    }
    server::check_path(path)?;
    // Do not repair or adopt a pre-existing, user-writable directory for
    // later use by an elevated sign-in task.
    if !protected_directory_acl(path)? {
        return Err(io::Error::other(
            "OpenRGB profile directory has unsafe permissions",
        ));
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn protected_directory_acl(path: &Path) -> io::Result<bool> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::{
        DACL_SECURITY_INFORMATION, GetFileSecurityW, OWNER_SECURITY_INFORMATION,
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let flags = DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION;
    let mut length = 0;
    // SAFETY: GetFileSecurityW fills a DWORD-aligned, bounded descriptor.
    // Only the read-only Win32 accessors below inspect its contained SIDs
    // and ACEs, all while the backing storage remains live.
    unsafe {
        GetFileSecurityW(wide.as_ptr(), flags, std::ptr::null_mut(), 0, &mut length);
        if length == 0 || length > 1024 * 1024 {
            return Ok(false);
        }
        let mut storage = vec![0u32; (length as usize).div_ceil(4)];
        let sd = storage.as_mut_ptr().cast();
        if GetFileSecurityW(wide.as_ptr(), flags, sd, length, &mut length) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(protected_descriptor(sd))
    }
}

/// Check the descriptor of the already verified file handle. Looking the
/// receipt up again by name could inspect a different publication.
#[cfg(windows)]
pub(crate) fn protected_file_acl(file: &fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::{LocalFree, NO_ERROR},
        Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        },
    };
    let mut sd = std::ptr::null_mut();
    // SAFETY: the live file handle permits READ_CONTROL. GetSecurityInfo
    // allocates one descriptor, released after inspecting its contained SIDs.
    unsafe {
        let result = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut sd,
        );
        if result != NO_ERROR || sd.is_null() {
            return false;
        }
        let valid = protected_descriptor(sd);
        LocalFree(sd);
        valid
    }
}

/// # Safety
/// `sd` must be a live security descriptor returned by Windows.
#[cfg(windows)]
unsafe fn protected_descriptor(sd: windows_sys::Win32::Security::PSECURITY_DESCRIPTOR) -> bool {
    use windows_sys::Win32::Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, GetAce, GetSecurityDescriptorControl,
        GetSecurityDescriptorDacl, GetSecurityDescriptorOwner, IsWellKnownSid, SE_DACL_PROTECTED,
        WinBuiltinAdministratorsSid, WinBuiltinUsersSid, WinLocalSystemSid,
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
    // SAFETY: the caller holds the backing allocation. GetAce indexes only
    // the ACL returned by GetSecurityDescriptorDacl while it remains live.
    unsafe {
        let mut owner = std::ptr::null_mut();
        let mut dacl = std::ptr::null_mut();
        let (mut control, mut revision, mut defaulted, mut present) = (0, 0, 0, 0);
        if GetSecurityDescriptorControl(sd, &mut control, &mut revision) == 0
            || control & SE_DACL_PROTECTED == 0
            || GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) == 0
            || owner.is_null()
            || (IsWellKnownSid(owner, WinBuiltinAdministratorsSid) == 0
                && IsWellKnownSid(owner, WinLocalSystemSid) == 0)
            || GetSecurityDescriptorDacl(sd, &mut present, &mut dacl, &mut defaulted) == 0
            || present == 0
            || dacl.is_null()
        {
            return false;
        }
        for i in 0..u32::from((*dacl).AceCount) {
            let mut raw = std::ptr::null_mut();
            if GetAce(dacl, i, &mut raw) == 0 || raw.is_null() {
                return false;
            }
            let header = &*raw.cast::<ACE_HEADER>();
            // Only ordinary access-allowed ACEs can match our profile ACL.
            if header.AceType != 0 || usize::from(header.AceSize) < size_of::<ACCESS_ALLOWED_ACE>()
            {
                return false;
            }
            let ace = raw.cast::<ACCESS_ALLOWED_ACE>();
            let sid = std::ptr::addr_of_mut!((*ace).SidStart).cast();
            if IsWellKnownSid(sid, WinBuiltinAdministratorsSid) == 0
                && IsWellKnownSid(sid, WinLocalSystemSid) == 0
                && (IsWellKnownSid(sid, WinBuiltinUsersSid) == 0
                    || (*ace).Mask & !(FILE_GENERIC_READ | FILE_GENERIC_EXECUTE) != 0)
            {
                return false;
            }
        }
    }
    true
}

/// The Windows binary groups several fan-only native hubs with RGB-capable
/// hubs. Keep that detector enabled on Windows and let the SDK exclude actual
/// native RGB owners. The bundled Linux build splits the fan-only devices out.
pub const NATIVE_DETECTORS: &[&str] =
    include!(concat!(env!("OUT_DIR"), "/native_detectors.rs"));

fn object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = json!({});
    }
    value.as_object_mut().expect("normalized settings object")
}

fn merge_managed_keys(settings: &mut Value) {
    let root = object(settings);
    let server = object(root.entry("Server").or_insert(Value::Null));
    server.insert("default_host".into(), json!(crate::OPENRGB_HOST));
    server.insert("default_port".into(), json!(crate::OPENRGB_PORT));
    if !server.get("all_controllers").is_some_and(Value::is_boolean) {
        server.insert("all_controllers".into(), Value::Bool(false));
    }
    let group = object(root.entry("Detectors").or_insert(Value::Null));
    let detectors = object(group.entry("detectors").or_insert(Value::Null));
    for name in NATIVE_DETECTORS {
        detectors.insert((*name).into(), Value::Bool(false));
    }
}

fn check_location(dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let parent_name = server::PROFILE_ROOT;
    #[cfg(not(windows))]
    let parent_name = "airglow";
    if !dir.is_absolute()
        || dir
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
        || !dir.ends_with(Path::new(parent_name).join(server::OPENRGB_DIR_NAME))
    {
        return Err(io::Error::other(
            "Expected Airglow's private OpenRGB profile directory",
        ));
    }
    if crate::win::has_any_reparse_point(dir) {
        return Err(io::Error::other(
            "Refusing a redirected OpenRGB profile directory",
        ));
    }
    Ok(())
}

/// Seed or repair only Airglow's private server settings. Only the installer
/// calls this on Windows, while the managed binary is stopped.
pub fn seed_managed_profile(dir: &Path) -> io::Result<()> {
    check_location(dir)?;
    #[cfg(windows)]
    {
        let root = dir
            .parent()
            .ok_or_else(|| io::Error::other("Missing profile root"))?;
        let backend = root
            .parent()
            .ok_or_else(|| io::Error::other("Missing backend"))?;
        crate::paths::validate_elevated_backend_dir(backend).map_err(io::Error::other)?;
        if crate::win::has_forbidden_device_prefix(backend)
            || backend.components().any(|c| {
                matches!(c, Component::Normal(part)
                if part.to_string_lossy().contains(['%', ':', '"'])
                    || part.to_string_lossy().ends_with([' ', '.']))
            })
        {
            return Err(io::Error::other("Unsafe OpenRGB backend path"));
        }
        server::check_path(backend)?;
        ensure_protected_directory(root)?;
        ensure_protected_directory(dir)?;
    }
    #[cfg(not(windows))]
    {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(dir)?;
    }
    repair_settings(dir)
}

fn read_existing(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    server::check_path(path)?;
    if !meta.is_file() || meta.len() > MAX_SETTINGS {
        return Err(io::Error::other(
            "Refusing non-file or oversized OpenRGB settings",
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    #[cfg(windows)]
    crate::win::verify_handle_no_reparse_with_root(&file, path, None).map_err(io::Error::other)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        if opened.nlink() != 1 || (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
            return Err(io::Error::other(
                "Refusing linked or replaced OpenRGB settings",
            ));
        }
    }
    let mut data = Vec::new();
    file.take(MAX_SETTINGS + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_SETTINGS {
        return Err(io::Error::other("Oversized OpenRGB settings"));
    }
    Ok(Some(data))
}

fn create_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    let mut file = crate::win::open_file_no_reparse(path, true, false).map_err(io::Error::other)?;
    #[cfg(not(windows))]
    let mut file = {
        let mut options = fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.write(true).create_new(true).open(path)?
    };
    file.write_all(contents)?;
    file.sync_all()
}

/// Publish a complete new profile without replacing a file another process
/// created in the meantime. On Windows, unlinking a temporary hard link can
/// leave the final name inaccessible until another reader closes its handle.
#[cfg(windows)]
fn install_new_settings(temporary: &Path, path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;

    fn name(path: &Path) -> io::Result<Vec<u16>> {
        let mut wide: Vec<_> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        }
        wide.push(0);
        Ok(wide)
    }
    let from = name(temporary)?;
    let to = name(path)?;
    // Both names are in the same checked directory. The buffers are
    // NUL-terminated and live through the synchronous no-replace move.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(windows))]
fn install_new_settings(temporary: &Path, path: &Path) -> io::Result<()> {
    fs::hard_link(temporary, path)?;
    fs::remove_file(temporary)
}

fn repair_settings(dir: &Path) -> io::Result<()> {
    server::check_path(dir)?;
    let path = dir.join(SETTINGS);
    let original = read_existing(&path)?;
    let mut settings = original
        .as_deref()
        .and_then(|b| {
            serde_json::from_slice::<Value>(b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b)).ok()
        })
        .unwrap_or(Value::Null);
    let before = settings.clone();
    merge_managed_keys(&mut settings);
    if settings == before {
        return Ok(());
    }

    // Only changed files get a recovery copy, including malformed JSON or a
    // wrong-typed section that cannot be repaired without replacing that part.
    let nonce = crate::win::random_hex(12);
    let data = serde_json::to_vec_pretty(&settings)?;
    let temporary = dir.join(format!(".OpenRGB-{nonce}.tmp"));
    create_private_file(&temporary, &data)?;
    let result = (|| {
        if read_existing(&path)? != original {
            return Err(io::Error::other("OpenRGB settings changed during repair"));
        }
        if let Some(raw) = &original {
            create_private_file(&dir.join(format!("OpenRGB-{nonce}.json.bak")), raw)?;
            fs::rename(&temporary, &path)
        } else {
            install_new_settings(&temporary, &path)
        }
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(windows)]
    #[test]
    fn profile_and_receipt_permissions_require_a_protected_administrative_owner() {
        use windows_sys::Win32::{
            Foundation::LocalFree,
            Security::Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
        };
        // All descriptors live in memory. Do not edit the machine's ACLs.
        let accepts = |sddl: &str| {
            let wide: Vec<_> = sddl.encode_utf16().chain([0]).collect();
            let mut sd = std::ptr::null_mut();
            // SAFETY: the conversion allocates the descriptor. Keep it
            // alive through the access checks and free it exactly once.
            unsafe {
                assert_ne!(
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        wide.as_ptr(),
                        SDDL_REVISION_1,
                        &mut sd,
                        std::ptr::null_mut(),
                    ),
                    0,
                    "{sddl}"
                );
                let accepted = protected_descriptor(sd);
                LocalFree(sd);
                accepted
            }
        };
        for policy in [PROFILE_ACL, server::SESSION_ACL] {
            assert!(accepts(policy));
            assert!(accepts(&policy.replace("O:BA", "O:SY")));
            assert!(!accepts(&policy.replace("O:BA", "O:BU")));
            assert!(!accepts(&policy.replace("D:P", "D:")));
            assert!(!accepts(&policy.replace("0x1200a9", "FA")));
            assert!(!accepts(&policy.replace("0x1200a9", "0x1200ab")));
            assert!(!accepts(&policy.replace("0x1200a9", "WD")));
            assert!(!accepts(&policy.replace(";;;BU)", ";;;WD)")));
        }
        for invalid in ["D:P(A;;FA;;;BA)", "O:BA", "O:BAD:P(D;;GA;;;BU)"] {
            assert!(!accepts(invalid), "{invalid}");
        }
    }

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "Airglow test München & {}",
                crate::win::random_hex(10)
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn profile(&self) -> PathBuf {
            #[cfg(windows)]
            let parent = server::PROFILE_ROOT;
            #[cfg(not(windows))]
            let parent = "airglow";
            let dir = self.0.join(parent).join(server::OPENRGB_DIR_NAME);
            fs::create_dir_all(&dir).unwrap();
            dir
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn backups(dir: &Path) -> Vec<Vec<u8>> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter(|item| item.path().extension().is_some_and(|ext| ext == "bak"))
            .map(|item| fs::read(item.path()).unwrap())
            .collect()
    }

    #[test]
    fn managed_keys_are_repaired_once_and_other_fields_survive_an_upgrade() {
        let scratch = Scratch::new();
        let dir = scratch.profile();
        let path = dir.join(SETTINGS);
        let original = json!({
            "Server": {"default_port": 42, "default_host":"0.0.0.0", "all_controllers":true, "name":"existing"},
            "Detectors": {"detectors": {"NZXT Hue 2": true, "Other RGB": false}, "custom": [1,2]},
            "User": {"brightness": 85, "theme": "München"}
        });
        let raw = serde_json::to_vec(&original).unwrap();
        fs::write(&path, &raw).unwrap();
        repair_settings(&dir).unwrap();
        let saved = fs::read(&path).unwrap();
        let value: Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(value["User"], original["User"]);
        assert_eq!(value["Server"]["name"], "existing");
        assert_eq!(value["Server"]["default_host"], "127.0.0.1");
        assert_eq!(value["Server"]["default_port"], 6742);
        assert_eq!(value["Server"]["all_controllers"], true);
        assert_eq!(
            value["Detectors"]["custom"],
            original["Detectors"]["custom"]
        );
        let detectors = &value["Detectors"]["detectors"];
        assert_eq!(detectors["Other RGB"], false);
        for &name in NATIVE_DETECTORS {
            assert_eq!(detectors[name], false);
        }
        #[cfg(windows)]
        assert!(detectors.get("NZXT RGB & Fan Controller").is_none());
        #[cfg(target_os = "linux")]
        assert_eq!(detectors["NZXT RGB & Fan Controller"], false);
        assert!(
            detectors
                .get("NZXT RGB & Fan Controller (six-channel)")
                .is_none()
        );
        repair_settings(&dir).unwrap();
        assert_eq!(fs::read(path).unwrap(), saved);
        assert_eq!(backups(&dir), vec![raw]);
    }

    #[test]
    fn first_publication_never_replaces_a_competing_profile() {
        let scratch = Scratch::new();
        let dir = scratch.profile();
        let temp = dir.join("private.tmp");
        let target = dir.join(SETTINGS);
        create_private_file(&temp, b"proposed").unwrap();
        fs::write(&target, b"keep existing").unwrap();
        assert!(install_new_settings(&temp, &target).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"keep existing");
        assert_eq!(fs::read(&temp).unwrap(), b"proposed");
    }

    #[test]
    fn a_reader_of_the_staged_profile_cannot_block_reopening_the_final_name() {
        let scratch = Scratch::new();
        let dir = scratch.profile();
        let temp = dir.join("private.tmp");
        let target = dir.join(SETTINGS);
        create_private_file(&temp, b"initial").unwrap();
        let reader = fs::File::open(&temp).unwrap();
        install_new_settings(&temp, &target).unwrap();
        assert!(!temp.exists());
        fs::write(&target, b"saved").unwrap();
        assert_eq!(read_existing(&target).unwrap().unwrap(), b"saved");
        drop(reader);
    }

    #[test]
    fn new_invalid_and_partial_profiles_are_recovered_without_losing_source_bytes() {
        let scratch = Scratch::new();
        let dir = scratch.profile();
        let path = dir.join(SETTINGS);
        repair_settings(&dir).unwrap();
        let initial: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(initial["Server"]["default_host"], crate::OPENRGB_HOST);
        assert!(backups(&dir).is_empty());
        for raw in [
            b"invalid JSON".as_slice(),
            b"[]",
            br#"{"Server":[],"Detectors":null,"keep":42}"#,
        ] {
            fs::write(&path, raw).unwrap();
            repair_settings(&dir).unwrap();
            let value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(value["Server"], initial["Server"]);
            assert_eq!(value["Detectors"], initial["Detectors"]);
            if raw.starts_with(b"{") {
                assert_eq!(value["keep"], 42);
            }
            assert!(backups(&dir).contains(&raw.to_vec()));
        }
        assert_eq!(backups(&dir).len(), 3);
    }

    #[test]
    fn helper_refuses_unmanaged_paths_linked_settings_and_oversized_files() {
        let scratch = Scratch::new();
        let dir = scratch.profile();
        check_location(&dir).unwrap();
        let global = scratch.0.join("OpenRGB");
        assert!(seed_managed_profile(&global).is_err());
        assert!(!global.exists());
        assert!(check_location(Path::new("airglow/OpenRGB")).is_err());
        assert!(check_location(&scratch.0.join("bad/../airglow/OpenRGB")).is_err());
        let path = dir.join(SETTINGS);
        let target = scratch.0.join("other.json");
        fs::write(&target, b"preserve").unwrap();
        fs::hard_link(&target, &path).unwrap();
        assert!(repair_settings(&dir).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"preserve");
        fs::remove_file(&path).unwrap();
        fs::File::create(&path)
            .unwrap()
            .set_len(MAX_SETTINGS + 1)
            .unwrap();
        assert!(repair_settings(&dir).is_err());
        assert_eq!(fs::metadata(&path).unwrap().len(), MAX_SETTINGS + 1);
        assert!(backups(&dir).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn linux_shared_entrypoint_refuses_direct_and_ancestor_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let scratch = Scratch::new();
        let dir = scratch.0.join("airglow/OpenRGB");
        let path = dir.join(SETTINGS);
        seed_managed_profile(&dir).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        fs::remove_file(&path).unwrap();
        let other = scratch.0.join("global.json");
        fs::write(&other, b"preserve").unwrap();
        symlink(&other, &path).unwrap();
        assert!(seed_managed_profile(&dir).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"preserve");
        let link = scratch.0.join("alias");
        symlink(&scratch.0, &link).unwrap();
        assert!(seed_managed_profile(&link.join("airglow/OpenRGB")).is_err());
    }

    #[test]
    fn launcher_keeps_the_private_profile_path_as_one_os_argument() {
        let scratch = Scratch::new();
        let bin = scratch.0.join("OpenRGB");
        let exe = bin.join("OpenRGB.exe");
        let appdata = scratch.0.join(server::PROFILE_ROOT);
        let dir = appdata.join("OpenRGB");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir(&bin).unwrap();
        fs::write(&exe, b"fixture only").unwrap();
        assert!(server::command(&scratch.0).is_err());
        repair_settings(&dir).unwrap();
        // Inspect only. No process or device is started by this test.
        let command = server::command(&scratch.0).unwrap();
        assert_eq!(command.get_program(), exe.as_os_str());
        assert_eq!(command.get_current_dir(), Some(bin.as_path()));
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args.len(), server::OPENRGB_SERVER_ARGS.len() + 2);
        for (arg, expected) in args.iter().zip(server::OPENRGB_SERVER_ARGS) {
            assert_eq!(*arg, *expected);
        }
        assert_eq!(args[args.len() - 2], "--config");
        assert_eq!(args[args.len() - 1], dir.as_os_str());
        assert!(
            command
                .get_envs()
                .any(|(key, value)| { key == "APPDATA" && value == Some(appdata.as_os_str()) })
        );
        assert!(server::command(Path::new("relative")).is_err());
    }
}
