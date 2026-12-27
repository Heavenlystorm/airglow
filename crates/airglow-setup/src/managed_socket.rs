//! Match an established loopback SDK connection to the server process.
//! The listening port alone is insufficient during process handover.
use std::mem::{offset_of, size_of};
use std::net::{Ipv4Addr, SocketAddrV4};
use windows_sys::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        TCP_TABLE_OWNER_PID_ALL,
    },
    Networking::WinSock::AF_INET,
};

fn address(ip: u32, port: u32) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::from(ip.to_ne_bytes()), u16::from_be(port as u16))
}

pub fn server_pid(local: SocketAddrV4, peer: SocketAddrV4) -> Option<u32> {
    if !local.ip().is_loopback() || !peer.ip().is_loopback() || local == peer {
        return None;
    }
    let mut bytes = 0u32;
    // The table can grow while queried. Retry only on the documented size
    // change and bound both the buffer size and the number of attempts.
    for _ in 0..4 {
        if bytes > 32 * 1024 * 1024 {
            return None;
        }
        let mut words = vec![0u32; (bytes as usize).div_ceil(4)];
        let ptr = if words.is_empty() {
            std::ptr::null_mut()
        } else {
            words.as_mut_ptr().cast()
        };
        // SAFETY: the first call asks for the buffer size. Subsequent calls
        // supply at least that many writable bytes with DWORD alignment.
        let result = unsafe {
            GetExtendedTcpTable(
                ptr,
                &mut bytes,
                0,
                AF_INET.into(),
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        match result {
            ERROR_INSUFFICIENT_BUFFER => continue,
            NO_ERROR => {}
            _ => return None,
        }
        let count = *words.first()? as usize;
        let start = offset_of!(MIB_TCPTABLE_OWNER_PID, table);
        let end = start.checked_add(count.checked_mul(size_of::<MIB_TCPROW_OWNER_PID>())?)?;
        if end > words.len() * 4 || end > bytes as usize {
            return None;
        }
        // SAFETY: the SDK declarations give the actual offset including
        // padding. All row fields are DWORDs and the end was checked above.
        let rows = unsafe {
            std::slice::from_raw_parts(
                words
                    .as_ptr()
                    .cast::<u8>()
                    .add(start)
                    .cast::<MIB_TCPROW_OWNER_PID>(),
                count,
            )
        };
        let mut matched = rows.iter().filter(|row| {
            row.dwState == MIB_TCP_STATE_ESTAB as u32
                && address(row.dwLocalAddr, row.dwLocalPort) == peer
                && address(row.dwRemoteAddr, row.dwRemotePort) == local
        });
        let pid = matched.next()?.dwOwningPid;
        return (pid != 0 && matched.next().is_none()).then_some(pid);
    }
    None
}

/// Verify only the exact accepted server's image and start time. This uses
/// limited query rights even when the managed sign-in task runs elevated.
fn process_birth(pid: u32, exe: &std::path::Path) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    let mut buffer = vec![0u16; 32768];
    let mut len = buffer.len() as u32;
    // SAFETY: this is a query-only handle. The buffer length is supplied in
    // UTF-16 code units. Close exactly once after both calls, even on failure.
    let (found, birth) = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let found = QueryFullProcessImageNameW(h, 0, buffer.as_mut_ptr(), &mut len);
        let birth = crate::openrgb::server::started_at(h);
        CloseHandle(h);
        (found, birth)
    };
    if found == 0 {
        return None;
    }
    let actual = String::from_utf16(buffer.get(..len as usize)?).ok()?;
    (crate::win::normalize_windows_path(&actual)
        == crate::win::normalize_windows_path(exe.to_str()?))
    .then_some(birth)?
}

fn regular(path: &std::path::Path) -> Option<Option<std::fs::File>> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(None),
        _ => return None,
    }
    crate::openrgb::server::check_path(path).ok()?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    crate::win::verify_handle_no_reparse_with_root(&file, path, None).ok()?;
    Some(Some(file))
}

/// Some(true) is the private launcher receipt. Some(false) is a legacy
/// installation requiring independent full command-line verification. None
/// means a substituted file, a stale receipt or a process identity mismatch.
pub fn private_session(
    pid: u32,
    backend: &std::path::Path,
    manifest: &crate::BackendManifest,
) -> Option<bool> {
    use crate::openrgb::server;
    let exe = backend
        .join(server::OPENRGB_DIR_NAME)
        .join(server::OPENRGB_EXE);
    let birth = process_birth(pid, &exe)?;
    private_record(pid, birth, backend, manifest)
}

fn private_record(
    pid: u32,
    birth: u64,
    backend: &std::path::Path,
    manifest: &crate::BackendManifest,
) -> Option<bool> {
    use crate::openrgb::{protected_directory_acl, protected_file_acl, server};
    let parent = backend.join(server::PROFILE_ROOT);
    let profile = parent.join(server::OPENRGB_DIR_NAME);
    // Install-time checks may no longer hold after a restore or policy
    // change. Inspect both directories without creating or repairing either.
    server::check_path(&profile).ok()?;
    for path in [&parent, &profile] {
        if !path.is_dir() || !protected_directory_acl(path).ok()? {
            return None;
        }
    }
    regular(&profile.join("OpenRGB.json"))??;
    // The configuration may not exist until OpenRGB's first successful save.
    regular(&profile.join("Configuration.json"))?;
    let file = regular(&parent.join(server::SESSION))?;
    if file.as_ref().is_some_and(|f| !protected_file_acl(f)) {
        return None;
    }
    verify_record(pid, birth, manifest, file)
}

fn verify_record(
    pid: u32,
    birth: u64,
    manifest: &crate::BackendManifest,
    file: Option<impl std::io::Read>,
) -> Option<bool> {
    use std::io::Read;
    let Some(file) = file else {
        return manifest.legacy_openrgb_launcher().then_some(false);
    };
    let mut contents = String::new();
    file.take(128).read_to_string(&mut contents).ok()?;
    (contents == crate::openrgb::server::session_bytes(pid, birth)).then_some(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{SocketAddr, TcpListener, TcpStream};

    fn legacy_manifest() -> crate::BackendManifest {
        let mut m = crate::BackendManifest {
            helper_version: "3.4.1".into(),
            ..Default::default()
        };
        m.components.openrgb = Some(Default::default());
        m.tasks.openrgb = Some(crate::OPENRGB_TASK_NAME.into());
        m
    }

    #[test]
    fn missing_receipts_only_allow_the_legacy_command_line_check() {
        let mut legacy = legacy_manifest();
        let check = |m: &crate::BackendManifest| verify_record(24, 42, m, None::<&[u8]>);
        assert_eq!(check(&legacy), Some(false));
        legacy.openrgb_session_required = true;
        assert_eq!(check(&legacy), None);
        legacy.openrgb_session_required = false;
        legacy.helper_version = "3.4.2".into();
        assert_eq!(check(&legacy), None);
        legacy.helper_version.clear();
        assert_eq!(check(&legacy), None);
    }

    #[test]
    fn protected_record_requires_the_current_image_pid_and_creation_time() {
        use crate::openrgb::server;
        use std::path::Path;
        let pid = std::process::id();
        let birth = process_birth(pid, &std::env::current_exe().unwrap()).unwrap();
        assert_eq!(process_birth(pid, Path::new("OpenRGB.exe")), None);
        let record = server::session_bytes(pid, birth);
        for required in [false, true] {
            let mut manifest = legacy_manifest();
            manifest.openrgb_session_required = required;
            let check =
                |pid, birth, bytes: &[u8]| verify_record(pid, birth, &manifest, Some(bytes));
            assert_eq!(check(pid, birth, record.as_bytes()), Some(true));
            assert_eq!(check(pid + 1, birth, record.as_bytes()), None);
            assert_eq!(check(pid, birth + 1, record.as_bytes()), None);
            for bad in ["", "invalid", record.trim(), &format!("{record}extra")] {
                assert_eq!(check(pid, birth, bad.as_bytes()), None);
            }
            assert_eq!(check(pid, birth, &[0xff]), None);
        }
    }

    #[test]
    fn unprotected_profile_and_linked_data_never_authorize_even_legacy_helpers() {
        use crate::openrgb::server;
        use std::fs;
        let pid = std::process::id();
        let birth = process_birth(pid, &std::env::current_exe().unwrap()).unwrap();
        let legacy = legacy_manifest();
        let backend = std::env::temp_dir().join(format!("airglow-private-record-{pid}-{birth}"));
        let parent = backend.join(server::PROFILE_ROOT);
        let profile = parent.join(server::OPENRGB_DIR_NAME);
        fs::create_dir(&backend).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&profile).unwrap();
        let settings = profile.join("OpenRGB.json");
        let configuration = profile.join("Configuration.json");
        fs::write(&settings, "{}").unwrap();
        assert_eq!(private_record(pid, birth, &backend, &legacy), None);
        assert!(!configuration.exists());
        let receipt = parent.join(server::SESSION);
        let record = server::session_bytes(pid, birth);
        fs::write(&receipt, &record).unwrap();
        let opened = regular(&receipt).unwrap().unwrap();
        assert!(!crate::openrgb::protected_file_acl(&opened));
        drop(opened);
        assert_eq!(private_record(pid, birth, &backend, &legacy), None);
        assert_eq!(fs::read_to_string(&receipt).unwrap(), record);
        fs::hard_link(&settings, &configuration).unwrap();
        assert!(regular(&configuration).is_none());
        assert!(regular(&settings).is_none());
        fs::remove_file(configuration).unwrap();
        fs::remove_file(settings).unwrap();
        fs::remove_file(receipt).unwrap();
        fs::remove_dir(profile).unwrap();
        fs::remove_dir(parent).unwrap();
        fs::remove_dir(backend).unwrap();
    }
    #[test]
    fn matches_the_accepted_socket_including_both_ports() {
        let server = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(server.local_addr().unwrap()).unwrap();
        let (_accepted, _) = server.accept().unwrap();
        let SocketAddr::V4(peer) = client.peer_addr().unwrap() else {
            unreachable!()
        };
        let SocketAddr::V4(local) = client.local_addr().unwrap() else {
            unreachable!()
        };
        let pid = server_pid(local, peer).expect("accepted socket owner");
        assert_eq!(pid, std::process::id());
        // Compare the PID lookup to the still-live pseudo handle rather
        // than inferring a process generation from wall-clock resolution.
        use crate::openrgb::server;
        // SAFETY: this pseudo handle refers only to the current process
        // and must not be closed by the caller.
        let handle = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
        let creation = server::started_at(handle).expect("current process creation time");
        let image = std::env::current_exe().unwrap();
        let birth = process_birth(pid, &image).expect("accepted server creation time");
        assert_eq!(birth, creation);
        assert_eq!(process_birth(pid, &image.with_extension("other")), None);
        let manifest = crate::BackendManifest {
            openrgb_session_required: true,
            ..Default::default()
        };
        let validate =
            |record: String| verify_record(pid, birth, &manifest, Some(record.as_bytes()));
        assert_eq!(validate(server::session_bytes(pid, creation)), Some(true));
        assert_eq!(validate(server::session_bytes(pid + 1, creation)), None);
        assert_eq!(validate(server::session_bytes(pid, creation + 1)), None);
        assert_eq!(
            server_pid(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), peer),
            None
        );
        assert_eq!(server_pid(peer, peer), None);
        assert_eq!(
            server_pid(local, SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, peer.port())),
            None
        );
    }
}
