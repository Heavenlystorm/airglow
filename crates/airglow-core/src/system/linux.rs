//! Desktop queries run only while an enabled feature requests them. Each source
//! has its own sleeping worker so a slow X server cannot block lock detection,
//! the UI or the render loop.

use super::KnownConflict;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use x11rb::connection::Connection as _;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

pub(super) fn probes_disabled() -> bool {
    cfg!(test) || crate::engine::hardware_output_disabled()
}

// Advisory only. Never offer to terminate another user's bridge or a fan
// control daemon, even if the caller runs as a privileged user.
pub(super) const EXTERNAL_OPENRGB: KnownConflict = KnownConflict {
    exe: "openrgb",
    name: "OpenRGB (external)",
    conflicts_with: "lighting through its own profiles or effects",
    is_service: true,
    path_must_have: Some("openrgb"),
    only_for_vendor: None,
};

pub(super) const COOLERCONTROL: KnownConflict = KnownConflict {
    exe: "coolercontrold",
    name: "CoolerControl",
    conflicts_with: "fan speeds and cooler lighting",
    is_service: true,
    path_must_have: None,
    only_for_vendor: None,
};

pub(super) const CKB_NEXT: KnownConflict = KnownConflict {
    exe: "ckb-next-daemon",
    name: "ckb-next",
    conflicts_with: "Corsair keyboard and mouse lighting",
    is_service: true,
    path_must_have: None,
    only_for_vendor: Some("corsair"),
};

pub(super) fn external_openrgb(exe: Option<&Path>) -> bool {
    exe.is_some_and(|path| {
        path.is_absolute()
            && Path::new(crate::linux_bridge::BINARY)
                .parent()
                .is_some_and(|bundle| !path.starts_with(bundle))
            && path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("openrgb"))
    })
}

const MAX_AGE: Duration = Duration::from_secs(2);
const RETRY_DELAY: Duration = Duration::from_secs(10);
const REFRESH_DELAY: Duration = Duration::from_millis(350);

struct Reading<T> {
    value: Option<T>,
    started: Instant,
    retry_at: Instant,
}

impl<T: Copy> Reading<T> {
    fn fresh(&self, now: Instant) -> Option<T> {
        self.value
            .filter(|_| now.saturating_duration_since(self.started) < MAX_AGE)
    }
}

struct Sensor<T> {
    requests: mpsc::SyncSender<()>,
    reading: Arc<Mutex<Reading<T>>>,
}

impl<T: Copy + Send + 'static> Sensor<T> {
    fn start<F: FnMut() -> Option<T>>(
        name: &str,
        init: impl FnOnce() -> F + Send + 'static,
    ) -> Option<Self> {
        let (requests, rx) = mpsc::sync_channel(1);
        let now = Instant::now();
        let reading = Arc::new(Mutex::new(Reading {
            value: None,
            started: now,
            retry_at: now,
        }));
        let output = Arc::clone(&reading);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut read = init();
                while rx.recv().is_ok() {
                    let started = Instant::now();
                    let value = read();
                    let Ok(mut slot) = output.lock() else { break };
                    let retry_at = if value.is_some() {
                        started + REFRESH_DELAY
                    } else {
                        Instant::now() + RETRY_DELAY
                    };
                    *slot = Reading {
                        value,
                        started,
                        retry_at,
                    };
                }
            })
            .ok()?;
        Some(Self { requests, reading })
    }

    fn sample(&self) -> Option<T> {
        let mut slot = self.reading.try_lock().ok()?;
        let now = Instant::now();
        if now >= slot.retry_at && self.requests.try_send(()).is_ok() {
            // Coalesce requests while the worker is busy.
            slot.retry_at = now + MAX_AGE;
        }
        slot.fresh(now)
    }
}

// A bare ":0" makes x11rb try TCP if the socket fails. Force the UNIX
// transport and reject hostnames, forwarded displays and Xwayland. Xwayland
// idle time cannot represent input used by native Wayland applications.
fn local_display(display: &str, session: &str, wayland: bool, ssh: bool) -> Option<String> {
    if wayland || ssh || !matches!(session, "" | "x11") {
        return None;
    }
    let suffix = display
        .strip_prefix(':')
        .or_else(|| display.strip_prefix("unix/:"))
        .or_else(|| display.strip_prefix("unix:"))?;
    let (display, screen) = suffix.split_once('.').unwrap_or((suffix, "0"));
    let number = |s: &str| {
        if !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse::<u16>().ok()
    };
    Some(format!("unix/:{}.{}", number(display)?, number(screen)?))
}

fn x11_idle(display: &str, session: &mut Option<(RustConnection, u32)>) -> Option<u32> {
    if session.is_none() {
        let (conn, screen) = x11rb::connect(Some(display)).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        conn.screensaver_query_version(1, 1).ok()?.reply().ok()?;
        *session = Some((conn, root));
    }
    let (conn, root) = session.as_ref()?;
    let reply = conn.screensaver_query_info(*root).ok()?.reply().ok()?;
    Some(reply.ms_since_user_input)
}

pub(super) fn idle_millis() -> Option<u32> {
    if probes_disabled() {
        return None;
    }
    static IDLE: OnceLock<Option<Sensor<u32>>> = OnceLock::new();
    IDLE.get_or_init(|| {
        let set = |key| std::env::var_os(key).is_some_and(|s| !s.is_empty());
        let display = local_display(
            &std::env::var("DISPLAY").ok()?,
            &std::env::var("XDG_SESSION_TYPE").unwrap_or_default(),
            set("WAYLAND_DISPLAY") || set("WAYLAND_SOCKET"),
            set("SSH_CONNECTION") || set("SSH_CLIENT") || set("SSH_TTY"),
        )?;
        Sensor::start("airglow-idle", move || {
            let mut session = None;
            move || {
                let result = x11_idle(&display, &mut session);
                if result.is_none() {
                    session = None;
                }
                result
            }
        })
    })
    .as_ref()?
    .sample()
}

// Query just the logind lock hint using the local system socket. A direct
// Properties.Get avoids a cached value on the caller-relative aliases,
// which do not emit PropertiesChanged signals.
async fn read_lock(bus: &mut Option<zbus::Connection>) -> Option<bool> {
    if bus.is_none() {
        *bus = Some(
            zbus::connection::Builder::address("unix:path=/run/dbus/system_bus_socket")
                .ok()?
                .build()
                .await
                .ok()?,
        );
    }
    let bus = bus.as_ref()?;
    for path in [
        "/org/freedesktop/login1/session/self",
        "/org/freedesktop/login1/session/auto",
    ] {
        let Ok(reply) = bus
            .call_method(
                Some("org.freedesktop.login1"),
                path,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.freedesktop.login1.Session", "LockedHint"),
            )
            .await
        else {
            continue;
        };
        let value = reply
            .body()
            .deserialize::<zbus::zvariant::OwnedValue>()
            .ok()?;
        return bool::try_from(value).ok();
    }
    None
}

pub(super) fn locked_hint() -> Option<bool> {
    if probes_disabled() {
        return None;
    }
    static LOCK: OnceLock<Option<Sensor<bool>>> = OnceLock::new();
    LOCK.get_or_init(|| {
        Sensor::start("airglow-lock", || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok();
            let mut bus = None;
            move || {
                let locked = runtime.as_ref()?.block_on(async {
                    tokio::time::timeout(Duration::from_millis(350), read_lock(&mut bus))
                        .await
                        .ok()
                        .flatten()
                });
                if locked.is_none() {
                    bus = None;
                }
                locked
            }
        })
    })
    .as_ref()?
    .sample()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_warnings_exclude_the_bundle_and_are_advisory_only() {
        use super::super::detect_conflicting_apps_from_list;
        let mut running = vec![
            ("openrgb".into(), Some(crate::linux_bridge::BINARY.into())),
            (
                "openrgb".into(),
                Some("/opt/airglow/openrgb/openrgb (deleted)".into()),
            ),
            ("openrgb".into(), Some("/usr/bin/unrelated".into())),
            ("openrgb".into(), None),
            ("ckb-next-daemon".into(), None),
        ];
        assert!(detect_conflicting_apps_from_list(&running, Some(&["nzxt"])).is_empty());
        running.extend([
            ("openrgb".into(), Some("/usr/bin/OpenRGB".into())),
            ("openrgb".into(), Some("/usr/local/bin/openrgb".into())),
            ("coolercontrold".into(), None),
        ]);
        let apps = detect_conflicting_apps_from_list(&running, Some(&["Corsair"]));
        assert_eq!(apps.len(), 3);
        assert!(apps.iter().all(|app| app.is_service));
        assert!(apps.iter().any(|app| app.name == EXTERNAL_OPENRGB.name));
        assert!(apps.iter().any(|app| app.name == CKB_NEXT.name));
        assert!(apps.iter().any(|app| app.name == COOLERCONTROL.name));
    }

    #[test]
    fn idle_is_limited_to_local_unix_x11_displays() {
        for (raw, expected) in [
            (":0", "unix/:0.0"),
            (":5.2", "unix/:5.2"),
            ("unix/:1", "unix/:1.0"),
            ("unix:12.0", "unix/:12.0"),
        ] {
            assert_eq!(
                local_display(raw, "x11", false, false).as_deref(),
                Some(expected)
            );
        }
        for raw in [
            "host:0",
            "localhost:10.0",
            "127.0.0.1:0",
            "tcp/:0",
            "unix/host:0",
            "unix:/tmp/X",
            "::1",
            ":1.-2",
            ":+0",
            ":2.3.4",
            ":999999",
            "",
            ":",
        ] {
            assert_eq!(local_display(raw, "", false, false), None);
        }
        assert!(local_display(":0", "wayland", false, false).is_none());
        assert!(local_display(":0", "", true, false).is_none());
        assert!(local_display(":0", "x11", false, true).is_none());
    }

    #[test]
    fn sensor_reads_are_requested_on_demand_and_coalesced() {
        let (requests, rx) = mpsc::sync_channel(1);
        let now = Instant::now();
        let sensor = Sensor {
            requests,
            reading: Arc::new(Mutex::new(Reading {
                value: Some(87_000_u32),
                started: now,
                retry_at: now,
            })),
        };
        assert!(rx.try_recv().is_err());
        assert_eq!(sensor.sample(), Some(87_000));
        assert!(rx.try_recv().is_ok());
        assert_eq!(sensor.sample(), Some(87_000));
        assert!(rx.try_recv().is_err());
        // A failed probe suppresses further handshakes until its retry delay.
        {
            let mut slot = sensor.reading.lock().unwrap();
            slot.value = None;
            slot.retry_at = now + RETRY_DELAY;
        }
        assert_eq!(sensor.sample(), None);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn missing_or_expired_samples_never_trigger_automations() {
        let started = Instant::now();
        let mut sample = Reading {
            value: Some(true),
            started,
            retry_at: started,
        };
        assert_eq!(sample.fresh(started), Some(true));
        assert_eq!(sample.fresh(started + MAX_AGE), None);
        sample.value = None;
        assert_eq!(sample.fresh(started), None);
        assert!(idle_millis().is_none());
        assert!(locked_hint().is_none());
        assert_eq!(super::super::idle_seconds(), 0.0);
        assert!(!super::super::is_workstation_locked());
    }
}
