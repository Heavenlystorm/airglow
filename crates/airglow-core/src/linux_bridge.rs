//! Own only the SDK process started by this Airglow session. Connecting to a
//! user's existing server never gives us permission to stop or reconfigure it.
use crate::openrgb::OpenRgbStatus;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PORT: u16 = 6742;
const RETRY: Duration = Duration::from_secs(30);
pub(crate) const BINARY: &str = "/opt/airglow/openrgb/openrgb";

pub fn installed() -> bool {
    Path::new(BINARY).is_file()
}

fn wants_bridge(enabled: bool, host: &str, port: u16) -> bool {
    let host = host.trim();
    enabled
        && port == PORT
        && (host == "127.0.0.1"
            || host.eq_ignore_ascii_case("localhost")
            || host.eq_ignore_ascii_case("localhost."))
}

use airglow_setup::openrgb::seed_managed_profile;

fn prepare_profile(home: &Path) -> io::Result<std::path::PathBuf> {
    let root = crate::system::desktop_config_base(home)?.join("airglow");
    seed_managed_profile(&root.join("OpenRGB"))?;
    Ok(root)
}

fn spawn() -> io::Result<Child> {
    // OpenRGB also reads preferences before parsing --config. Override the
    // XDG root so even those early files stay out of an external installation.
    let root = prepare_profile(&crate::config::linux_config_home())?;
    let profile = root.join("OpenRGB");
    let parent = std::process::id();
    let mut cmd = Command::new(BINARY);
    cmd.args([
        "--server",
        "--server-host",
        "127.0.0.1",
        "--server-port",
        "6742",
        "--noautoconnect",
        "--loglevel",
        "error",
        "--config",
    ])
    .arg(&profile)
    .current_dir(&profile)
    .env("XDG_CONFIG_HOME", &root)
    .env("XDG_CACHE_HOME", crate::config::linux_cache_dir())
    .env("XDG_DATA_HOME", root.join("data"))
    .env("QT_QPA_PLATFORM", "offscreen")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    // SAFETY: this pre-exec hook makes only direct system calls. A parent crash
    // should not leave a second RGB controller running behind the user's back.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() as u32 != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    cmd.spawn()
}

#[derive(Default)]
pub(crate) struct BundledBridge {
    child: Option<Child>,
    retry_at: Option<Instant>,
    startup_deadline: Option<Instant>,
    failure: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum ChildAction {
    NoChild,
    Keep,
    Restart,
}

fn port_available() -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).is_ok()
}

impl BundledBridge {
    /// A process hint only. Check both the running executable and the exact
    /// socket before authorizing a change. The bridge loop reaps this child.
    pub(crate) fn owned_pid(&self) -> Option<u32> {
        self.child.as_ref().map(std::process::Child::id)
    }

    fn child_action(
        &self,
        owned_running: bool,
        connected: bool,
        explicit_rescan: bool,
        now: Instant,
        available: impl FnOnce() -> bool,
    ) -> ChildAction {
        if !owned_running {
            return ChildAction::NoChild;
        }
        // A successful handshake permanently clears this child's deadline,
        // including a valid server that currently has no lighting devices.
        // Check the port last so routine polling never tries to reserve it.
        if explicit_rescan
            && !connected
            && self.startup_deadline.is_some_and(|until| now >= until)
            && available()
        {
            return ChildAction::Restart;
        }
        ChildAction::Keep
    }

    pub fn reconcile(
        &mut self,
        enabled: bool,
        host: &str,
        port: u16,
        connected: bool,
        explicit_rescan: bool,
    ) {
        if !wants_bridge(enabled, host, port) {
            self.stop();
            self.retry_at = None;
            self.failure = None;
            return;
        }
        let now = Instant::now();
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    self.startup_deadline = None;
                    self.failure =
                        Some("The included OpenRGB service stopped. Airglow will retry.".into());
                    self.retry_at = Some(now + RETRY);
                }
                Ok(None) => {}
                Err(_) => return,
            }
        }
        if connected {
            self.startup_deadline = None;
        }
        match self.child_action(
            self.child.is_some(),
            connected,
            explicit_rescan,
            now,
            port_available,
        ) {
            ChildAction::NoChild => {}
            ChildAction::Keep => return,
            ChildAction::Restart => self.stop(),
        }
        if connected {
            self.failure = None;
            return;
        }
        if self.retry_at.is_some_and(|at| now < at) {
            return;
        }
        if !installed() {
            self.failure = Some("The included OpenRGB service is missing. Reinstall the full Airglow package to restore it.".into());
            self.retry_at = Some(now + RETRY);
            return;
        }
        // Never start or manage a server as root. If another process already
        // owns the local endpoint, let the SDK client connect to that process.
        // SAFETY: geteuid has no preconditions or failure case.
        if unsafe { libc::geteuid() } == 0 {
            self.failure = Some(
                "Sign in as a regular desktop user to start the included OpenRGB service.".into(),
            );
            self.retry_at = Some(now + RETRY);
            return;
        }
        if !port_available() {
            self.failure = Some("Port 6742 is busy. Airglow will use an existing OpenRGB server if available. Close the other app to start the included OpenRGB service.".into());
            self.retry_at = Some(now + Duration::from_secs(3));
            return;
        }
        match spawn() {
            Ok(child) => {
                self.child = Some(child);
                self.startup_deadline = Some(now + Duration::from_secs(8));
                self.failure = None;
                self.retry_at = None;
            }
            Err(error) => {
                self.failure = Some(format!(
                    "Couldn't start the included OpenRGB service ({error})."
                ));
                self.retry_at = Some(now + RETRY);
            }
        }
    }

    /// A first asynchronous probe can finish before the new server starts
    /// listening. Keep this brief startup period distinct from a failed scan.
    pub fn observe(&mut self, mut status: OpenRgbStatus, now: Instant) -> OpenRgbStatus {
        if status.connected {
            self.startup_deadline = None;
            self.failure = None;
        } else if let Some(message) = &self.failure {
            status.message.clone_from(message);
        } else if self.startup_deadline.is_some_and(|until| now < until) {
            status.starting = true;
            status.message = "Starting the included OpenRGB service.".into();
        }
        status
    }

    fn stop(&mut self) {
        self.startup_deadline = None;
        if let Some(mut child) = self.child.take() {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            // SAFETY: a live or unreaped child exclusively owns this PID. Do
            // not look up or signal other processes by name.
            unsafe {
                libc::kill(child.id() as i32, libc::SIGTERM);
            }
            for _ in 0..15 {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            // A driver stuck in kernel I/O can outlive SIGKILL. Never hold
            // the thermal control thread waiting for that device to return.
            let _ = std::thread::Builder::new()
                .name("rgb-reaper".to_owned())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

impl Drop for BundledBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airglow_setup::openrgb::NATIVE_DETECTORS;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn startup_is_bounded_and_a_valid_empty_inventory_ends_it() {
        let now = Instant::now();
        let mut bridge = BundledBridge {
            startup_deadline: Some(now + Duration::from_secs(8)),
            failure: None,
            child: None,
            retry_at: None,
        };
        let mut probe = OpenRgbStatus {
            starting: false,
            connected: false,
            controller_count: 0,
            message: "Probe failed".into(),
            controllers: Vec::new(),
        };
        assert!(bridge.observe(probe.clone(), now).starting);
        assert!(
            !bridge
                .observe(probe.clone(), now + Duration::from_secs(8))
                .starting
        );
        bridge.failure = Some("Port busy".into());
        assert_eq!(bridge.observe(probe.clone(), now).message, "Port busy");
        probe.connected = true;
        let online = bridge.observe(probe, now);
        assert!(online.connected && !online.starting && !online.has_controllers());
        assert!(bridge.failure.is_none() && bridge.startup_deadline.is_none());
    }

    #[test]
    fn bridge_recovery_requires_an_explicit_rescan_after_deadline_on_a_free_port() {
        let deadline = Instant::now() + Duration::from_secs(8);
        let bridge = BundledBridge {
            startup_deadline: Some(deadline),
            child: None,
            retry_at: None,
            failure: None,
        };
        let before = deadline - Duration::from_millis(1);
        let later = deadline + Duration::from_secs(45);
        let no_probe = || panic!("ordinary polling must not try to reserve the port");
        assert_eq!(
            bridge.child_action(true, false, false, later, no_probe),
            ChildAction::Keep
        );
        assert_eq!(
            bridge.child_action(true, false, true, before, no_probe),
            ChildAction::Keep
        );
        assert_eq!(
            bridge.child_action(true, false, true, later, || false),
            ChildAction::Keep
        );
        assert_eq!(
            bridge.child_action(true, false, true, deadline, || true),
            ChildAction::Restart
        );
    }

    #[test]
    fn bridge_recovery_never_restarts_external_or_previously_live_sessions() {
        let now = Instant::now();
        let mut bridge = BundledBridge {
            startup_deadline: Some(now),
            child: None,
            retry_at: None,
            failure: None,
        };
        let no_probe = || panic!("a live or external server must be left alone");
        assert_eq!(
            bridge.child_action(false, true, true, now, no_probe),
            ChildAction::NoChild
        );
        assert_eq!(
            bridge.child_action(false, false, true, now, no_probe),
            ChildAction::NoChild
        );
        assert_eq!(
            bridge.child_action(true, true, true, now, no_probe),
            ChildAction::Keep
        );
        bridge.observe(
            OpenRgbStatus {
                starting: false,
                connected: true,
                controller_count: 0,
                message: String::new(),
                controllers: Vec::new(),
            },
            now,
        );
        assert_eq!(
            bridge.child_action(true, false, true, now + RETRY, no_probe),
            ChildAction::Keep
        );
    }

    #[test]
    fn only_enabled_default_loopback_endpoints_are_managed() {
        for local in ["127.0.0.1", "localhost", "LOCALHOST."] {
            assert!(wants_bridge(true, local, PORT));
            assert!(!wants_bridge(false, local, PORT));
            assert!(!wants_bridge(true, local, 6743));
        }
        for other in [
            "",
            "127.0.0.2",
            "::1",
            "localhost.example",
            "0.0.0.0",
            "192.168.0.3",
        ] {
            assert!(!wants_bridge(true, other, PORT));
        }
    }

    #[test]
    fn linked_xdg_base_prepares_only_the_private_bridge_profile() {
        use std::os::unix::fs::{DirBuilderExt, symlink};
        let scratch = std::env::temp_dir().join(format!(
            "airglow-linked-xdg-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::DirBuilder::new().mode(0o700).create(&scratch).unwrap();
        let home = scratch.join("config");
        let base = scratch.join("private");
        fs::DirBuilder::new().mode(0o700).create(&base).unwrap();
        symlink("private", &home).unwrap();
        let root = prepare_profile(&home).unwrap();
        assert_eq!(root, base.canonicalize().unwrap().join("airglow"));
        let private = root.join("OpenRGB");
        let settings = private.join("OpenRGB.json");
        assert!(settings.is_file());
        assert!(!base.join("OpenRGB").exists());
        fs::remove_file(&settings).unwrap();
        let foreign = scratch.join("foreign");
        fs::create_dir(&foreign).unwrap();
        let other = foreign.join("OpenRGB.json");
        fs::write(&other, b"preserve").unwrap();
        symlink(&other, &settings).unwrap();
        assert!(prepare_profile(&home).is_err());
        fs::remove_file(&settings).unwrap();
        fs::remove_dir(&private).unwrap();
        symlink(&foreign, &private).unwrap();
        assert!(prepare_profile(&home).is_err());
        fs::remove_file(&private).unwrap();
        fs::remove_dir(&root).unwrap();
        symlink(&foreign, &root).unwrap();
        assert!(prepare_profile(&home).is_err());
        assert!(!foreign.join("OpenRGB").exists());
        assert_eq!(fs::read(&other).unwrap(), b"preserve");
        fs::remove_dir_all(scratch).unwrap();
    }

    #[test]
    fn private_profile_excludes_native_controllers_and_respects_existing_files() {
        let dir = std::env::temp_dir().join(format!(
            "airglow-rgb-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir(&dir).unwrap();
        let private = dir.join("airglow/OpenRGB");
        seed_managed_profile(&private).unwrap();
        let path = private.join("OpenRGB.json");
        let value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(value["Server"]["default_host"], "127.0.0.1");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o077, 0);
        for &name in NATIVE_DETECTORS {
            assert_eq!(value["Detectors"]["detectors"][name], false);
        }
        fs::write(
            &path,
            br#"{"keep": 42, "Server": {"default_host": "0.0.0.0"}}"#,
        )
        .unwrap();
        seed_managed_profile(&private).unwrap();
        let repaired: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(repaired["keep"], 42);
        assert_eq!(repaired["Server"]["default_host"], "127.0.0.1");
        assert_eq!(
            repaired["Detectors"]["detectors"]["NZXT RGB & Fan Controller"],
            false
        );
        assert!(
            repaired["Detectors"]["detectors"]
                .get("NZXT RGB & Fan Controller (six-channel)")
                .is_none()
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
