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

fn spawn() -> io::Result<Child> {
    // OpenRGB also reads preferences before parsing --config. Override the
    // XDG root so even those early files stay out of an external installation.
    let root = crate::config::default_data_dir();
    let profile = root.join("OpenRGB");
    seed_managed_profile(&profile)?;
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

impl BundledBridge {
    pub fn reconcile(&mut self, enabled: bool, host: &str, port: u16, connected: bool) {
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
                Ok(None) | Err(_) => return,
            }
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
        if TcpListener::bind((Ipv4Addr::LOCALHOST, PORT)).is_err() {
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
