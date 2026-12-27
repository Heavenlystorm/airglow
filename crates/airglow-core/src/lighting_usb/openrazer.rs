//! One-shot battery reads and explicit, potentially persistent static colors
//! through the current Linux session's already-running OpenRazer daemon.
//! No HID handles, D-Bus activation or OS identifiers in results.
//! See docs/USB_OPENRAZER.md for the PID audit and trust boundaries.
use super::{Light, Reading, Result};

pub(super) const PIDS: &[u16] = &[
    0x0083, 0x0094, 0x00a5, 0x00a6, 0x00b6, 0x00b7, 0x00c0, 0x00c1, 0x00c5, 0x00c7, 0x02b9,
];

pub(super) const LIGHTING_PIDS: &[u16] = &[0x0096, 0x00c7, 0x02b0, 0x02b9, 0x0f12, 0x0f17];

pub(super) fn model(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0x0083 => "Razer Basilisk X HyperSpeed",
        0x0094 => "Razer Orochi V2 (receiver)",
        0x0096 => "Razer Naga X",
        0x00a5 => "Razer Viper V2 Pro (wired)",
        0x00a6 => "Razer Viper V2 Pro (wireless)",
        0x00b6 => "Razer DeathAdder V3 Pro (wired)",
        0x00b7 => "Razer DeathAdder V3 Pro (wireless)",
        0x00c0 => "Razer Viper V3 Pro (wired)",
        0x00c1 => "Razer Viper V3 Pro (wireless)",
        0x00c5 => "Razer DeathAdder V3 HyperSpeed (wireless)",
        0x00c7 => "Razer Pro Click V2 Vertical Edition (wired)",
        0x02b0 => "Razer Huntsman V3 Pro Mini",
        0x02b9 => "Razer BlackWidow V4 Mini HyperSpeed (wired)",
        0x0f12 => "Razer Raptor 27",
        0x0f17 => "Razer Tomahawk ATX",
        _ => return None,
    })
}

const UNAVAILABLE: &str = "OpenRazer is unavailable in this Linux session.";
const CHANGED: &str = "OpenRazer devices changed or could not be verified. Rescan first.";
const NO_READING: &str = "OpenRazer has no usable battery reading. The device may be asleep.";
const SYNC: &str = "Disable effect sync in OpenRazer first. Airglow must verify that sync is off.";
const UNCERTAIN: &str = "OpenRazer did not confirm the request. The color may have been saved.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StaticColor {
    Device([u8; 3]),
    Wheel([u8; 3]),
}

impl StaticColor {
    fn select(pid: u16, lights: &[Light]) -> Result<Self> {
        let [
            Light {
                port: 0,
                fans: 1,
                rgb,
            },
        ] = lights
        else {
            return Err("Choose a single color for this OpenRazer device.");
        };
        match pid {
            0x0096 => Ok(Self::Wheel(*rgb)),
            0x00c7 | 0x02b0 | 0x02b9 | 0x0f12 | 0x0f17 => Ok(Self::Device(*rgb)),
            _ => Err(UNAVAILABLE),
        }
    }

    fn command(self) -> (&'static str, &'static str, [u8; 3]) {
        match self {
            Self::Device(rgb) => ("razer.device.lighting.chroma", "setStatic", rgb),
            Self::Wheel(rgb) => ("razer.device.lighting.scroll", "setScrollStatic", rgb),
        }
    }
}

// OpenRazer uses serials as D-Bus object path components. Keep them inside
// this request. A D-Bus or decoding error can contain the complete path.
trait Daemon {
    async fn owner(&self) -> Option<String>;
    async fn devices(&self, owner: &str) -> Option<Vec<String>>;
    async fn pair(&self, owner: &str, id: &str) -> Option<Vec<i32>>;
    async fn percent(&self, owner: &str, id: &str) -> Option<f64>;
    async fn sync_effects_enabled(&self, owner: &str) -> Option<bool>;
    // Build the proxy and finish any potentially slow local checks first.
    // Only the cheap permit/deadline check may follow the final sync query.
    async fn authorize_send(
        &self,
        owner: &str,
        check_permit: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if self.owner().await.as_deref() != Some(owner) {
            return Err(CHANGED);
        }
        if self.sync_effects_enabled(owner).await != Some(false) {
            return Err(SYNC);
        }
        check_permit()
    }

    async fn send_color(
        &self,
        owner: &str,
        id: &str,
        color: StaticColor,
        check_permit: impl FnOnce() -> Result<()>,
    ) -> Result<()>;
}

async fn resolve(bus: &impl Daemon, owner: &str, pid: u16) -> Result<String> {
    let ids = bus.devices(owner).await.ok_or(CHANGED)?;
    if ids.len() > 32 {
        return Err(CHANGED);
    }
    let mut found = None;
    for (index, id) in ids.iter().enumerate() {
        if id.is_empty()
            || id.len() > 64
            || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || ids[..index].contains(id)
        {
            return Err(CHANGED);
        }
        let pair = bus.pair(owner, id).await.ok_or(CHANGED)?;
        let &[vid @ 1..=65535, product @ 1..=65535] = pair.as_slice() else {
            return Err(CHANGED);
        };
        if (vid, product) == (0x1532, i32::from(pid)) && found.replace(id).is_some() {
            return Err("Multiple matching devices in OpenRazer. Connect only one at a time.");
        }
    }
    found
        .cloned()
        .ok_or("OpenRazer does not report this device.")
}

// setStatic raises the daemon's effect event before it persists and applies
// the color. Sync defaults to on. Never change that preference, assume a
// missing method means off, or call a fallback setter after an error.
async fn change(
    bus: &impl Daemon,
    pid: u16,
    lights: &[Light],
    verify_local: impl FnOnce() -> Result<()>,
    check_permit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let color = StaticColor::select(pid, lights)?;
    let owner = bus
        .owner()
        .await
        .filter(|s| s.starts_with(':'))
        .ok_or(UNAVAILABLE)?;
    if bus.sync_effects_enabled(&owner).await != Some(false) {
        return Err(SYNC);
    }
    let id = resolve(bus, &owner, pid).await?;
    // Enumerating HID endpoints and other owners can stall. Revalidate
    // the daemon's identity, selection and sync after that window.
    verify_local()?;
    if bus.owner().await.as_ref() != Some(&owner) || resolve(bus, &owner, pid).await? != id {
        return Err(CHANGED);
    }
    bus.send_color(&owner, &id, color, check_permit).await
}

/// Only the selected, unambiguous product gets a battery query. Verify the
/// same owner and object again before returning the result to the UI.
async fn sample(bus: &impl Daemon, pid: u16) -> Result<Vec<Reading>> {
    if !PIDS.contains(&pid) {
        return Err(UNAVAILABLE);
    }
    let owner = bus
        .owner()
        .await
        .filter(|s| s.starts_with(':'))
        .ok_or(UNAVAILABLE)?;
    let id = resolve(bus, &owner, pid).await?;
    if bus.owner().await.as_ref() != Some(&owner) {
        return Err(CHANGED);
    }
    let value = bus.percent(&owner, &id).await.ok_or(NO_READING)?;
    // OpenRazer itself discards zero and -1. A failed transfer can leave
    // a zero-filled kernel response even when the device is fully charged.
    // getBattery scales a single byte to a percentage.
    if !((100.0 / 255.0)..=100.0).contains(&value) {
        return Err(NO_READING);
    }
    if resolve(bus, &owner, pid).await? != id || bus.owner().await.as_ref() != Some(&owner) {
        return Err(CHANGED);
    }
    Ok(vec![Reading {
        label: "Battery",
        value: value as f32,
        unit: "%",
    }])
}

#[cfg(target_os = "linux")]
mod session {
    use super::*;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use zbus::{Connection, Proxy, proxy::MethodFlags::NoAutoStart};

    pub(super) struct Local {
        conn: Connection,
        uid: u32,
    }

    impl Local {
        pub(super) async fn connect() -> Option<Self> {
            // SAFETY: getuid and geteuid have no preconditions or failure case.
            let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
            if uid == 0 || uid != euid {
                return None;
            }
            // Never follow a custom bus address, launch a bus, or connect to
            // another user's session from a privileged service.
            let dir = format!("/run/user/{uid}");
            let runtime = std::fs::symlink_metadata(&dir).ok()?;
            if !runtime.is_dir() || runtime.uid() != uid || runtime.mode() & 0o077 != 0 {
                return None;
            }
            let socket = std::fs::symlink_metadata(format!("{dir}/bus")).ok()?;
            if !socket.file_type().is_socket() || socket.uid() != uid {
                return None;
            }
            let address = format!("unix:path={dir}/bus");
            let conn = zbus::connection::Builder::address(address.as_str())
                .ok()?
                .build()
                .await
                .ok()?;
            Some(Self { conn, uid })
        }
    }

    impl Daemon for Local {
        async fn owner(&self) -> Option<String> {
            let bus = Proxy::new(
                &self.conn,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
            )
            .await
            .ok()?;
            // GetNameOwner never starts the service. Only a pinned unique
            // destination receives subsequent requests, even after a restart.
            let name: String = bus.call("GetNameOwner", &("org.razer",)).await.ok()?;
            let uid: u32 = bus
                .call("GetConnectionUnixUser", &(name.as_str(),))
                .await
                .ok()?;
            (uid == self.uid).then_some(name)
        }

        async fn devices(&self, owner: &str) -> Option<Vec<String>> {
            Proxy::new(&self.conn, owner, "/org/razer", "razer.devices")
                .await
                .ok()?
                .call_with_flags("getDevices", NoAutoStart.into(), &())
                .await
                .ok()?
        }

        async fn pair(&self, owner: &str, id: &str) -> Option<Vec<i32>> {
            let path = format!("/org/razer/device/{id}");
            Proxy::new(&self.conn, owner, path.as_str(), "razer.device.misc")
                .await
                .ok()?
                .call_with_flags("getVidPid", NoAutoStart.into(), &())
                .await
                .ok()?
        }

        async fn percent(&self, owner: &str, id: &str) -> Option<f64> {
            let path = format!("/org/razer/device/{id}");
            Proxy::new(&self.conn, owner, path.as_str(), "razer.device.power")
                .await
                .ok()?
                .call_with_flags("getBattery", NoAutoStart.into(), &())
                .await
                .ok()?
        }

        async fn sync_effects_enabled(&self, owner: &str) -> Option<bool> {
            Proxy::new(&self.conn, owner, "/org/razer", "razer.devices")
                .await
                .ok()?
                .call_with_flags("getSyncEffects", NoAutoStart.into(), &())
                .await
                .ok()?
        }

        async fn send_color(
            &self,
            owner: &str,
            id: &str,
            color: StaticColor,
            check_permit: impl FnOnce() -> Result<()>,
        ) -> Result<()> {
            let path = format!("/org/razer/device/{id}");
            let (interface, method, [red, green, blue]) = color.command();
            let device = Proxy::new(&self.conn, owner, path.as_str(), interface)
                .await
                .map_err(|_| CHANGED)?;
            // No intermediate I/O before the one pinned call. OpenRazer
            // expects three D-Bus bytes (yyy). Its empty reply confirms
            // daemon acceptance only.
            self.authorize_send(owner, check_permit).await?;
            device
                .call_with_flags::<_, _, ()>(method, NoAutoStart.into(), &(red, green, blue))
                .await
                .ok()
                .flatten()
                .ok_or(UNCERTAIN)
        }
    }
}

#[cfg(target_os = "linux")]
fn runtime() -> Result<tokio::runtime::Runtime> {
    if cfg!(test)
        || crate::engine::hardware_output_disabled()
        || tokio::runtime::Handle::try_current().is_ok()
    {
        return Err(UNAVAILABLE);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| UNAVAILABLE)
}

/// Call once from the USB worker following explicit selection, never on scan.
#[cfg(target_os = "linux")]
pub(super) fn battery(pid: u16) -> Result<Vec<Reading>> {
    if !PIDS.contains(&pid) {
        return Err(UNAVAILABLE);
    }
    runtime()?.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let bus = session::Local::connect().await.ok_or(UNAVAILABLE)?;
            sample(&bus, pid).await
        })
        .await
        .map_err(|_| UNAVAILABLE)?
    })
}

/// One request after the user accepts persistence. Never renew on resume,
/// resend after a timeout, or restore a color through a replacement daemon.
#[cfg(target_os = "linux")]
pub(super) fn set_static(
    pid: u16,
    lights: &[Light],
    verify_local: impl FnOnce() -> Result<()>,
    check_permit: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if !LIGHTING_PIDS.contains(&pid) {
        return Err(UNAVAILABLE);
    }
    runtime()?.block_on(async {
        let attempted = std::cell::Cell::new(false);
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        tokio::time::timeout_at(deadline, async {
            let bus = session::Local::connect().await.ok_or(UNAVAILABLE)?;
            change(&bus, pid, lights, verify_local, || {
                check_permit()?;
                // A synchronous worker check can outlast the async timer.
                if crate::engine::hardware_output_disabled()
                    || tokio::time::Instant::now() >= deadline
                {
                    return Err(UNAVAILABLE);
                }
                attempted.set(true);
                Ok(())
            })
            .await
        })
        .await
        .map_err(|_| {
            if attempted.get() {
                UNCERTAIN
            } else {
                UNAVAILABLE
            }
        })?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::Cell,
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    struct Fake {
        owner_change: Option<usize>,
        owner_calls: Cell<usize>,
        inventories: Cell<usize>,
        objects: Vec<&'static str>,
        replacement: Option<Vec<&'static str>>,
        pair: Option<Vec<i32>>,
        value: Option<f64>,
        queries: Cell<usize>,
        sync: [Option<bool>; 2],
        sync_calls: Cell<usize>,
        sent: Cell<Option<StaticColor>>,
        fail_after_send: bool,
    }

    fn daemon(pid: u16) -> Fake {
        Fake {
            owner_change: None,
            owner_calls: Cell::new(0),
            inventories: Cell::new(0),
            objects: vec!["OTHER", "PRIVATE"],
            replacement: None,
            pair: Some(vec![0x1532, i32::from(pid)]),
            value: Some(51.5),
            queries: Cell::new(0),
            sync: [Some(false); 2],
            sync_calls: Cell::new(0),
            sent: Cell::new(None),
            fail_after_send: false,
        }
    }

    impl Daemon for Fake {
        async fn owner(&self) -> Option<String> {
            let call = self.owner_calls.get();
            self.owner_calls.set(call + 1);
            match self.owner_change {
                Some(0) => None,
                Some(n) if n == call => Some(":1.11".into()),
                _ => Some(":1.10".into()),
            }
        }

        async fn devices(&self, owner: &str) -> Option<Vec<String>> {
            assert_eq!(owner, ":1.10");
            let call = self.inventories.get();
            self.inventories.set(call + 1);
            let ids = if call == 0 {
                &self.objects
            } else {
                self.replacement.as_ref().unwrap_or(&self.objects)
            };
            Some(ids.iter().map(|s| s.to_string()).collect())
        }

        async fn pair(&self, owner: &str, id: &str) -> Option<Vec<i32>> {
            assert_eq!(owner, ":1.10");
            if id == "OTHER" {
                Some(vec![0x1532, 0x00b2])
            } else {
                self.pair.clone()
            }
        }

        async fn percent(&self, owner: &str, id: &str) -> Option<f64> {
            assert_eq!(owner, ":1.10");
            assert_eq!(id, "PRIVATE");
            self.queries.set(self.queries.get() + 1);
            self.value
        }

        async fn sync_effects_enabled(&self, owner: &str) -> Option<bool> {
            assert_eq!(owner, ":1.10");
            let call = self.sync_calls.get();
            self.sync_calls.set(call + 1);
            self.sync[call]
        }

        async fn send_color(
            &self,
            owner: &str,
            id: &str,
            color: StaticColor,
            check_permit: impl FnOnce() -> Result<()>,
        ) -> Result<()> {
            assert_eq!(owner, ":1.10");
            assert_eq!(id, "PRIVATE");
            self.authorize_send(owner, check_permit).await?;
            assert_eq!(self.sync_calls.get(), 2);
            assert_eq!(self.owner_calls.get(), 3);
            assert_eq!(self.inventories.get(), 2);
            assert_eq!(self.sent.replace(Some(color)), None, "retried a write");
            if self.fail_after_send {
                Err(UNCERTAIN)
            } else {
                Ok(())
            }
        }
    }

    // Mocks complete immediately and never construct a runtime or a connection.
    fn ready<T>(future: impl Future<Output = T>) -> T {
        let Poll::Ready(value) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
            panic!("unexpected I/O in mock");
        };
        value
    }

    fn read(bus: &Fake, pid: u16) -> Result<Vec<Reading>> {
        ready(sample(bus, pid))
    }

    const LIGHT: Light = Light {
        port: 0,
        fans: 1,
        rgb: [0, 77, 255],
    };

    #[test]
    fn exact_models_get_one_fixed_request_and_no_battery_or_peer_query_for_color() {
        assert_eq!(
            LIGHTING_PIDS,
            [0x0096, 0x00c7, 0x02b0, 0x02b9, 0x0f12, 0x0f17]
        );
        for pid in 0..=u16::MAX {
            assert_eq!(
                StaticColor::select(pid, &[LIGHT]).is_ok(),
                LIGHTING_PIDS.contains(&pid)
            );
        }
        for &pid in LIGHTING_PIDS {
            let bus = daemon(pid);
            let approved = Cell::new(false);
            ready(change(
                &bus,
                pid,
                &[LIGHT],
                || Ok(()),
                || {
                    assert!(bus.sent.get().is_none());
                    assert!(!approved.replace(true));
                    Ok(())
                },
            ))
            .unwrap();
            assert!(approved.get());
            assert_eq!(bus.queries.get(), 0);
            let expected = if pid == 0x0096 {
                ("razer.device.lighting.scroll", "setScrollStatic", LIGHT.rgb)
            } else {
                ("razer.device.lighting.chroma", "setStatic", LIGHT.rgb)
            };
            assert_eq!(bus.sent.get().unwrap().command(), expected);
        }
    }

    #[test]
    fn malformed_or_unsupported_selections_never_even_resolve_an_owner() {
        for (pid, lights) in [
            (0x0f28, vec![LIGHT]),
            (0x0083, vec![LIGHT]),
            (0x0096, vec![Light { port: 1, ..LIGHT }]),
            (0x00c7, vec![]),
            (0x02b0, vec![LIGHT, LIGHT]),
            (0x02b9, vec![Light { fans: 0, ..LIGHT }]),
            (0x0f12, vec![Light { fans: 2, ..LIGHT }]),
        ] {
            let bus = daemon(pid);
            assert!(
                ready(change(
                    &bus,
                    pid,
                    &lights,
                    || unreachable!(),
                    || unreachable!()
                ))
                .is_err()
            );
            assert_eq!(bus.owner_calls.get(), 0);
        }
    }

    #[test]
    fn enabled_unknown_or_changed_sync_refuses_every_color_route() {
        for &pid in LIGHTING_PIDS {
            for sync in [
                [None, None],
                [Some(true), Some(false)],
                [Some(false), None],
                [Some(false), Some(true)],
            ] {
                let bus = Fake {
                    sync,
                    ..daemon(pid)
                };
                assert_eq!(
                    ready(change(&bus, pid, &[LIGHT], || Ok(()), || unreachable!())),
                    Err(SYNC)
                );
                assert!(bus.sent.get().is_none());
            }
        }
    }

    #[test]
    fn stale_owner_ambiguous_malformed_or_replaced_device_blocks_color() {
        let pid = 0x00c7;
        let reject = |bus: Fake| {
            let error =
                ready(change(&bus, pid, &[LIGHT], || Ok(()), || unreachable!())).unwrap_err();
            assert!(!error.contains("PRIVATE"));
            assert!(bus.sent.get().is_none());
        };
        for step in 0..=2 {
            reject(Fake {
                owner_change: Some(step),
                ..daemon(pid)
            });
        }
        for objects in [
            vec![],
            vec!["PRIVATE", "ANOTHER"],
            vec!["PRIVATE", "PRIVATE"],
            vec!["PRIVATE/bad"],
            vec!["OTHER"],
        ] {
            reject(Fake {
                objects,
                ..daemon(pid)
            });
        }
        for replacement in [vec![], vec!["OTHER", "REPLACEMENT"], vec!["PRIVATE", "NEW"]] {
            reject(Fake {
                replacement: Some(replacement),
                ..daemon(pid)
            });
        }
        reject(Fake {
            pair: Some(vec![0x1532, 0x02b9]),
            ..daemon(pid)
        });
        reject(Fake {
            pair: Some(vec![0x1531, i32::from(pid)]),
            ..daemon(pid)
        });
        reject(Fake {
            pair: None,
            ..daemon(pid)
        });
    }

    #[test]
    fn slow_local_scan_precedes_fresh_owner_object_and_sync_checks() {
        for &pid in LIGHTING_PIDS {
            for mode in 0..5 {
                let bus = Fake {
                    owner_change: (mode == 1).then_some(2),
                    replacement: (mode == 2).then_some(vec!["OTHER", "REPLACEMENT"]),
                    sync: [Some(false), Some(mode == 3)],
                    ..daemon(pid)
                };
                let checked = Cell::new(false);
                let result = ready(change(
                    &bus,
                    pid,
                    &[LIGHT],
                    || {
                        assert_eq!(bus.owner_calls.get(), 1);
                        assert_eq!(bus.inventories.get(), 1);
                        assert_eq!(bus.sync_calls.get(), 1);
                        checked.set(true);
                        if mode == 0 {
                            Err("OS owner changed")
                        } else {
                            Ok(())
                        }
                    },
                    || {
                        assert!(checked.get());
                        assert_eq!(bus.owner_calls.get(), 3);
                        assert_eq!(bus.inventories.get(), 2);
                        assert_eq!(bus.sync_calls.get(), 2);
                        assert_eq!(mode, 4);
                        Ok(())
                    },
                ));
                assert!(checked.get());
                assert_eq!(
                    result,
                    match mode {
                        0 => Err("OS owner changed"),
                        1 | 2 => Err(CHANGED),
                        3 => Err(SYNC),
                        _ => Ok(()),
                    }
                );
                assert_eq!(bus.sent.get().is_some(), mode == 4);
            }
        }
    }

    #[test]
    fn cancellation_and_uncertain_reply_do_not_replay() {
        for &pid in LIGHTING_PIDS {
            let bus = daemon(pid);
            assert_eq!(
                ready(change(&bus, pid, &[LIGHT], || Ok(()), || Err("Cancelled"))),
                Err("Cancelled")
            );
            assert!(bus.sent.get().is_none());
            let bus = Fake {
                fail_after_send: true,
                ..daemon(pid)
            };
            assert_eq!(
                ready(change(&bus, pid, &[LIGHT], || Ok(()), || Ok(()))),
                Err(UNCERTAIN)
            );
            assert!(bus.sent.get().is_some());
        }
    }

    #[test]
    fn exact_battery_models_produce_one_anonymous_measurement() {
        assert_eq!(PIDS.len(), 11);
        for pid in 0..=u16::MAX {
            assert_eq!(
                model(pid).is_some(),
                PIDS.contains(&pid) || LIGHTING_PIDS.contains(&pid)
            );
        }
        for &pid in PIDS {
            let bus = daemon(pid);
            let readings = read(&bus, pid).unwrap();
            assert_eq!(
                readings,
                [Reading {
                    label: "Battery",
                    value: 51.5,
                    unit: "%"
                }]
            );
            assert_eq!(bus.inventories.get(), 2);
            assert_eq!(bus.queries.get(), 1);
            assert_eq!(bus.sync_calls.get(), 0);
            assert!(bus.sent.get().is_none());
        }
        for pid in [0x0096, 0x00b2, 0x00c4, 0x02ba, 0x0f3c] {
            let bus = daemon(pid);
            assert_eq!(read(&bus, pid), Err(UNAVAILABLE));
            assert_eq!(bus.owner_calls.get(), 0);
        }
    }

    #[test]
    fn ambiguous_or_malformed_inventory_never_queries_power() {
        for objects in [
            vec![],
            vec!["OTHER"],
            vec!["PRIVATE", "ANOTHER"],
            vec!["PRIVATE", "PRIVATE"],
            vec!["PRIVATE/other"],
            vec![""],
            vec!["PRIVATE"; 33],
        ] {
            let bus = Fake {
                objects,
                ..daemon(0x0083)
            };
            let error = read(&bus, 0x0083).unwrap_err();
            assert!(!error.contains("PRIVATE"));
            assert_eq!(bus.queries.get(), 0);
        }
        for pair in [
            None,
            Some(vec![]),
            Some(vec![0x1532, 0x0083, 0]),
            Some(vec![0x1532, -1]),
            Some(vec![0x1532, 0x10083]),
            Some(vec![0x1531, 0x0083]),
            Some(vec![0x1532, 0x0094]),
        ] {
            let bus = Fake {
                pair,
                ..daemon(0x0083)
            };
            assert!(read(&bus, 0x0083).is_err());
            assert_eq!(bus.queries.get(), 0);
        }
    }

    #[test]
    fn changes_in_owner_or_device_discard_the_result_without_retry() {
        for step in 0..=2 {
            let bus = Fake {
                owner_change: Some(step),
                ..daemon(0x02b9)
            };
            assert!(read(&bus, 0x02b9).is_err());
            assert_eq!(bus.queries.get(), usize::from(step == 2));
        }
        for replacement in [vec![], vec!["NEW"], vec!["PRIVATE", "NEW"]] {
            let bus = Fake {
                replacement: Some(replacement),
                ..daemon(0x02b9)
            };
            assert!(read(&bus, 0x02b9).is_err());
            assert_eq!(bus.queries.get(), 1);
        }
    }

    #[test]
    fn bad_or_missing_battery_values_do_not_look_like_empty_batteries() {
        for value in [
            None,
            Some(-1.0),
            Some(0.0),
            Some(f64::MIN_POSITIVE),
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(101.0),
        ] {
            let bus = Fake {
                value,
                ..daemon(0x00a6)
            };
            assert_eq!(read(&bus, 0x00a6), Err(NO_READING));
        }
        let bus = Fake {
            value: Some(100.0),
            ..daemon(0x00a6)
        };
        assert_eq!(read(&bus, 0x00a6).unwrap()[0].value, 100.0);
    }
}
