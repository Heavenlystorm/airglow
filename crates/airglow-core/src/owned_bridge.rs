//! Only the private server started by the Airglow package may be reconfigured.
//! Discovery and streaming also work with a user's server. Port 6742, the
//! advertised version and even the executable name are insufficient proof.
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Peer {
    local: SocketAddrV4,
    server: SocketAddrV4,
    #[cfg(target_os = "linux")]
    child: u32,
}

impl Peer {
    pub fn from_connection(
        endpoints: Option<(SocketAddr, SocketAddr)>,
        #[allow(unused_variables)] child: Option<u32>,
    ) -> Option<Self> {
        let (SocketAddr::V4(local), SocketAddr::V4(server)) = endpoints? else {
            return None;
        };
        if *local.ip() != Ipv4Addr::LOCALHOST
            || local.port() == 0
            || local == server
            || server != SocketAddrV4::new(Ipv4Addr::LOCALHOST, airglow_setup::OPENRGB_PORT)
        {
            return None;
        }
        Some(Self {
            local,
            server,
            #[cfg(target_os = "linux")]
            child: child?,
        })
    }

    /// The caller checks again on the *same* stream immediately before the
    /// mutation. Never use a cached status from an earlier connection.
    pub fn matches(self, local: SocketAddr, peer: SocketAddr) -> bool {
        SocketAddr::V4(self.local) == local && SocketAddr::V4(self.server) == peer
    }

    /// This can read system tables and must run off the UI and cooling loops.
    pub fn verify(self) -> bool {
        self.verified_pid().is_some()
    }

    /// Identify just the verified private server for this live connection.
    /// Other OpenRGB processes can still control the same HID interface.
    pub(crate) fn verified_pid(self) -> Option<u32> {
        #[cfg(windows)]
        {
            windows::verify(self.local, self.server)
        }
        #[cfg(target_os = "linux")]
        {
            linux::verify(self.child, self.local, self.server).map(|()| self.child)
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            None
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use airglow_setup::{
        BackendManifest, OPENRGB_DIR_NAME, OPENRGB_EXE, OPENRGB_SERVER_ARGS,
        managed_socket::server_pid, paths, payload_lock, win,
    };
    use std::{ffi::OsString, path::Path};
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    fn same(a: &Path, b: &Path) -> bool {
        let (Some(a), Some(b)) = (a.to_str(), b.to_str()) else {
            return false;
        };
        win::normalize_windows_path(a) == win::normalize_windows_path(b)
    }

    fn private_arguments(cmd: &[OsString], exe: &Path, profile: &Path) -> bool {
        let Some((program, args)) = cmd.split_first() else {
            return false;
        };
        let n = OPENRGB_SERVER_ARGS.len();
        same(Path::new(program), exe)
            && args.len() == n + 2
            && args
                .iter()
                .take(n)
                .zip(OPENRGB_SERVER_ARGS)
                .all(|(arg, s)| arg == s)
            && args[n] == "--config"
            && same(Path::new(&args[n + 1]), profile)
    }

    pub(super) fn verify(local: SocketAddrV4, server: SocketAddrV4) -> Option<u32> {
        let pid = server_pid(local, server)?;
        let backend = paths::validate_elevated_backend_dir(&paths::default_backend_dir()).ok()?;
        let file = paths::backend_manifest_path(&backend);
        let exe = backend.join(OPENRGB_DIR_NAME).join(OPENRGB_EXE);
        let profile = backend.join("OpenRGBProfile").join(OPENRGB_DIR_NAME);
        let settings = profile.join("OpenRGB.json");
        if ![&file, &exe, &settings]
            .iter()
            .all(|p| p.is_file() && !win::has_any_reparse_point(p))
            || std::fs::metadata(&file).ok()?.len() > 1024 * 1024
        {
            return None;
        }
        let manifest = BackendManifest::load(&file).ok()??;
        let installed = manifest.components.openrgb.as_ref()?;
        let pin = &payload_lock().openrgb;
        if manifest.schema != airglow_setup::manifest::MANIFEST_SCHEMA
            || !same(Path::new(&manifest.backend_dir), &backend)
            || !same(Path::new(&installed.path), &exe)
            || installed.version != pin.version
            || installed.sha256 != pin.sha256
            || manifest.openrgb_endpoint != server.to_string()
        {
            return None;
        }
        // New helpers supply a protected child receipt so the desktop app
        // does not need to read an elevated process's command line. Existing
        // helpers must still prove the exact executable and profile arguments.
        if airglow_setup::managed_socket::private_session(pid, &backend, &manifest)? {
            return (server_pid(local, server)? == pid).then_some(pid);
        }
        let mut system = System::new();
        let process_id = Pid::from_u32(pid);
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[process_id]),
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::Always)
                .with_cmd(UpdateKind::Always),
        );
        let process = system.process(process_id)?;
        if !same(process.exe()?, &exe) || !private_arguments(process.cmd(), &exe, &profile) {
            return None;
        }
        (server_pid(local, server)? == pid).then_some(pid)
    }

    #[cfg(test)]
    #[test]
    fn refuses_lookalike_paths_missing_profile_and_extra_args() {
        let exe = Path::new(r"C:\Program Files\Airglow\Backend\OpenRGB\OpenRGB.exe");
        let profile = Path::new(r"C:\Program Files\Airglow\Backend\OpenRGBProfile\OpenRGB");
        let mut args = vec![exe.as_os_str().to_owned()];
        args.extend(OPENRGB_SERVER_ARGS.iter().map(OsString::from));
        assert!(!private_arguments(&args, exe, profile));
        args.push("--config".into());
        args.push(profile.as_os_str().to_owned());
        assert!(private_arguments(&args, exe, profile));
        assert!(!private_arguments(
            &args,
            exe,
            Path::new(r"C:\Users\Local\OpenRGB")
        ));
        assert!(!private_arguments(
            &args,
            Path::new(r"C:\OpenRGB\OpenRGB.exe"),
            profile
        ));
        args.push("--other".into());
        assert!(!private_arguments(&args, exe, profile));
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::{
        fs,
        io::{BufRead, BufReader, Read},
    };

    fn address(addr: SocketAddrV4) -> String {
        format!(
            "{:08X}:{:04X}",
            u32::from_ne_bytes(addr.ip().octets()),
            addr.port()
        )
    }
    fn socket_inode(table: impl BufRead, local: SocketAddrV4, server: SocketAddrV4) -> Option<u64> {
        let local = address(local);
        let server = address(server);
        for line in table.lines() {
            let line = line.ok()?;
            let mut fields = line.split_whitespace().skip(1);
            if fields.next() == Some(&server)
                && fields.next() == Some(&local)
                && fields.next() == Some("01")
            {
                return fields.nth(5)?.parse::<u64>().ok().filter(|n| *n != 0);
            }
        }
        None
    }
    fn private_profile(base: &std::path::Path) -> Option<std::path::PathBuf> {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid takes no parameters and never fails.
        let uid = unsafe { libc::geteuid() };
        let root = base.join("airglow");
        let profile = root.join("OpenRGB");
        for dir in [&root, &profile] {
            let metadata = fs::symlink_metadata(dir).ok()?;
            if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o022 != 0 {
                return None;
            }
        }
        for name in ["OpenRGB.json", "Configuration.json"] {
            match fs::symlink_metadata(profile.join(name)) {
                Ok(metadata)
                    if metadata.is_file()
                        && metadata.nlink() == 1
                        && metadata.uid() == uid
                        && metadata.mode() & 0o022 == 0 => {}
                Err(error)
                    if name == "Configuration.json"
                        && error.kind() == std::io::ErrorKind::NotFound => {}
                _ => return None,
            }
        }
        Some(profile)
    }

    pub(super) fn verify(pid: u32, local: SocketAddrV4, server: SocketAddrV4) -> Option<()> {
        verify_at(
            pid,
            local,
            server,
            std::path::Path::new(crate::linux_bridge::BINARY),
            &crate::config::linux_config_home(),
        )
    }

    fn verify_at(
        pid: u32,
        local: SocketAddrV4,
        server: SocketAddrV4,
        binary: &std::path::Path,
        config_home: &std::path::Path,
    ) -> Option<()> {
        // We hold the Child handle from spawn and match the accepted socket
        // inode, not simply the listener. Never inspect other processes' fd sets.
        let proc = std::path::PathBuf::from(format!("/proc/{pid}"));
        let exe = fs::read_link(proc.join("exe")).ok()?;
        if exe != fs::canonicalize(binary).ok()? {
            return None;
        }
        let base = crate::system::desktop_config_base(config_home).ok()?;
        let expected = private_profile(&base)?;
        // Pin the original private directory as well as the current path.
        // Replacing a profile directory must not redirect an active service.
        if fs::read_link(proc.join("cwd")).ok()? != fs::canonicalize(expected).ok()? {
            return None;
        }
        let table = fs::File::open("/proc/self/net/tcp")
            .ok()?
            .take(16 * 1024 * 1024);
        let inode = socket_inode(BufReader::new(table), local, server)?;
        let target = std::path::PathBuf::from(format!("socket:[{inode}]"));
        fs::read_dir(proc.join("fd"))
            .ok()?
            .flatten()
            .any(|entry| fs::read_link(entry.path()).is_ok_and(|link| link == target))
            .then_some(())
    }

    #[cfg(test)]
    pub(super) fn fixture_owner(
        pid: u32,
        local: SocketAddrV4,
        server: SocketAddrV4,
        home: &std::path::Path,
    ) -> bool {
        verify_at(pid, local, server, &std::env::current_exe().unwrap(), home).is_some()
    }

    #[cfg(test)]
    #[test]
    fn refuses_redirected_or_shared_configuration_without_creating_it() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let base =
            std::env::temp_dir().join(format!("airglow-profile-socket-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        let root = base.join("airglow");
        let profile = root.join("OpenRGB");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&profile).unwrap();
        for dir in [&root, &profile] {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let settings = profile.join("OpenRGB.json");
        let config = profile.join("Configuration.json");
        fs::write(&settings, "{}").unwrap();
        fs::set_permissions(&settings, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(private_profile(&base), Some(profile.clone()));
        assert!(!config.exists());
        symlink(&settings, &config).unwrap();
        assert!(private_profile(&base).is_none());
        fs::remove_file(&config).unwrap();
        fs::hard_link(&settings, &config).unwrap();
        assert!(private_profile(&base).is_none());
        fs::remove_file(config).unwrap();
        fs::remove_file(settings).unwrap();
        fs::remove_dir(profile).unwrap();
        fs::remove_dir(root).unwrap();
        fs::remove_dir(base).unwrap();
    }

    #[cfg(test)]
    #[test]
    fn proc_matches_exact_server_side_established_socket() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        let SocketAddr::V4(server) = accepted.local_addr().unwrap() else {
            unreachable!()
        };
        let SocketAddr::V4(local) = client.local_addr().unwrap() else {
            unreachable!()
        };
        let file = fs::File::open("/proc/self/net/tcp").unwrap();
        let actual = socket_inode(BufReader::new(file), local, server).unwrap();
        use std::os::fd::AsRawFd;
        assert_eq!(
            fs::read_link(format!("/proc/self/fd/{}", accepted.as_raw_fd())).unwrap(),
            std::path::PathBuf::from(format!("socket:[{actual}]"))
        );
        assert!(verify(std::process::id(), local, server).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "linux"))]
    mod loopback {
        use super::*;
        use std::{
            io::{BufRead, BufReader, ErrorKind, Read, Write},
            net::{TcpListener, TcpStream},
            process::{Child, Command, Stdio},
            time::{Duration, Instant},
        };

        const CHILD: &str = "AIRGLOW_TEST_ACCEPTED_SOCKET_CHILD";
        const LIMIT: Duration = Duration::from_secs(8);

        // The child owns both the listener and its accepted sockets. A
        // same-process loopback fixture cannot detect reversed PID lookups.
        fn serve() {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            println!("\nlistener-port={}", listener.local_addr().unwrap().port());
            std::io::stdout().flush().unwrap();
            for _ in 0..2 {
                let until = Instant::now() + LIMIT;
                let mut stream = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e) if e.kind() == ErrorKind::WouldBlock && Instant::now() < until => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(e) => panic!("test accept: {e}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(LIMIT)).unwrap();
                stream.set_write_timeout(Some(LIMIT)).unwrap();
                stream.write_all(b"R").unwrap();
                let mut finish = [0];
                stream.read_exact(&mut finish).unwrap();
                assert_eq!(finish, *b"D");
            }
        }

        struct Fixture(Child);
        impl Drop for Fixture {
            fn drop(&mut self) {
                // Also reap the isolated test process if an assertion fails.
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        #[cfg(target_os = "linux")]
        struct Profile(std::path::PathBuf);
        #[cfg(target_os = "linux")]
        impl Profile {
            fn new() -> Self {
                use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
                let home = std::env::temp_dir().join(format!(
                    "airglow-owner-{}",
                    airglow_setup::win::random_hex(10)
                ));
                let root = home.join("airglow");
                let profile = root.join("OpenRGB");
                for dir in [&home, &root, &profile] {
                    std::fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
                }
                std::fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(profile.join("OpenRGB.json"))
                    .unwrap()
                    .write_all(b"{}")
                    .unwrap();
                Self(home)
            }

            fn check_permissions(&self, owns: impl Fn() -> bool) {
                use std::{
                    fs,
                    os::unix::fs::{PermissionsExt, symlink},
                };
                let root = self.0.join("airglow");
                let profile = root.join("OpenRGB");
                let settings = profile.join("OpenRGB.json");
                let config = profile.join("Configuration.json");
                assert!(!config.exists());
                symlink(&settings, &config).unwrap();
                assert!(!owns());
                fs::remove_file(config).unwrap();
                for path in [&root, &profile, &settings] {
                    let original = fs::metadata(path).unwrap().permissions();
                    let shared = fs::Permissions::from_mode(original.mode() | 0o020);
                    fs::set_permissions(path, shared).unwrap();
                    assert!(!owns());
                    fs::set_permissions(path, original).unwrap();
                    assert!(owns());
                }
            }
        }
        #[cfg(target_os = "linux")]
        impl Drop for Profile {
            fn drop(&mut self) {
                let root = self.0.join("airglow");
                let profile = root.join("OpenRGB");
                let _ = std::fs::remove_file(profile.join("Configuration.json"));
                let _ = std::fs::remove_file(profile.join("OpenRGB.json"));
                let _ = std::fs::remove_dir(profile);
                let _ = std::fs::remove_dir(root);
                let _ = std::fs::remove_dir(&self.0);
            }
        }

        #[test]
        fn accepted_socket_tracks_child_and_reconnection() {
            if std::env::var_os(CHILD).is_some() {
                serve();
                return;
            }
            let mut command = Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "owned_bridge::tests::loopback::accepted_socket_tracks_child_and_reconnection",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .env("AIRGLOW_NO_HARDWARE", "1")
                .stdin(Stdio::null())
                .stdout(Stdio::piped());
            #[cfg(target_os = "linux")]
            let profile = Profile::new();
            #[cfg(target_os = "linux")]
            command.current_dir(profile.0.join("airglow/OpenRGB"));
            let mut child = Fixture(command.spawn().unwrap());
            let pid = child.0.id();
            assert_ne!(pid, std::process::id());
            let mut output = BufReader::new(child.0.stdout.take().unwrap());
            let port = output
                .by_ref()
                .lines()
                .map(Result::unwrap)
                .find_map(|line| line.strip_prefix("listener-port=")?.parse::<u16>().ok())
                .expect("child must publish its own ephemeral port");
            let peer = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
            #[cfg(windows)]
            let owns = |pid, local, server| {
                airglow_setup::managed_socket::server_pid(local, server) == Some(pid)
            };
            #[cfg(target_os = "linux")]
            let owns = |pid, local, server| linux::fixture_owner(pid, local, server, &profile.0);
            let mut previous = None;
            for _ in 0..2 {
                let mut client = TcpStream::connect_timeout(&peer.into(), LIMIT).unwrap();
                client.set_read_timeout(Some(LIMIT)).unwrap();
                client.set_write_timeout(Some(LIMIT)).unwrap();
                let SocketAddr::V4(local) = client.local_addr().unwrap() else {
                    unreachable!()
                };
                let mut ready = [0];
                client.read_exact(&mut ready).unwrap();
                assert_eq!(ready, *b"R");
                assert!(owns(pid, local, peer));
                assert!(!owns(pid, peer, local));
                assert!(!owns(std::process::id(), local, peer));
                #[cfg(windows)]
                assert!(owns(std::process::id(), peer, local));
                if let Some(old) = previous {
                    assert_ne!(old, local);
                    assert!(!owns(pid, old, peer));
                }
                #[cfg(target_os = "linux")]
                if previous.is_none() {
                    profile.check_permissions(|| owns(pid, local, peer));
                }
                client.write_all(b"D").unwrap();
                assert_eq!(client.read(&mut ready).unwrap(), 0);
                assert!(!owns(pid, local, peer));
                previous = Some(local);
            }
            assert!(child.0.wait().unwrap().success());
        }
    }

    #[test]
    fn requires_default_local_service_but_never_trusts_the_port_alone() {
        let client = "127.0.0.1:49152".parse().unwrap();
        let server = "127.0.0.1:6742".parse().unwrap();
        let peer = Peer::from_connection(Some((client, server)), Some(0)).unwrap();
        assert!(peer.matches(client, server));
        assert!(!peer.matches(server, client));
        for other in [
            "127.0.0.1:6743",
            "127.0.0.2:6742",
            "192.0.2.1:6742",
            "[::1]:6742",
        ] {
            assert!(
                Peer::from_connection(Some((client, other.parse().unwrap())), Some(1)).is_none()
            );
        }
        assert!(Peer::from_connection(Some((server, server)), Some(1)).is_none());
        assert!(Peer::from_connection(None, Some(1)).is_none());
        #[cfg(target_os = "linux")]
        assert!(Peer::from_connection(Some((client, server)), None).is_none());
    }
}
