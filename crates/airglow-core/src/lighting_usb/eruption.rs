//! Cached battery from a running Linux Eruption daemon. Listen to one public
//! broadcast only. Eruption's property getters can request interactive PolicyKit
//! authentication, so never call a method on the daemon, even to read a value.
use super::{Reading, Result};
use serde::Deserialize;

const KAIN: u16 = 0x2d5f;
const ELO: u16 = 0x3a37;
pub(super) const PIDS: &[u16] = &[KAIN, ELO];

pub(super) fn model(pid: u16) -> Option<&'static str> {
    match pid {
        KAIN => Some("ROCCAT Kain 200 AIMO"),
        ELO => Some("ROCCAT Elo 7.1 Air"),
        _ => None,
    }
}

const UNAVAILABLE: &str = "Eruption is unavailable on the local Linux system bus.";
const CHANGED: &str = "Eruption devices changed or could not be verified. Rescan first.";
const NO_READING: &str =
    "No cached battery update from Eruption. Try again when device status changes.";
const MAX_JSON: usize = 8192;
const MAX_DEVICES: usize = 32;

#[derive(Deserialize)]
struct Entry<'a> {
    index: usize,
    usb_vid: u16,
    usb_pid: u16,
    #[serde(borrow)]
    status: Status<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Status<'a> {
    transceiver_enabled: Option<&'a str>,
    battery_level_percent: Option<&'a str>,
    battery_level_raw: Option<&'a str>,
}

impl Status<'_> {
    // The two Eruption drivers map different, discrete battery codes.
    // Require both representations from one status, never substitute 0%.
    fn percent(&self, pid: u16) -> Option<u8> {
        if self.transceiver_enabled != Some("true") {
            return None;
        }
        let value = match (pid, self.battery_level_raw?) {
            (KAIN, "71") => 100,
            (KAIN, "64") => 80,
            (KAIN, "65") => 60,
            (KAIN, "66") => 40,
            (KAIN, "67") => 20,
            (KAIN, "68") => 0,
            (ELO, "4") => 100,
            (ELO, "3") => 75,
            (ELO, "2") => 50,
            (ELO, "1") => 25,
            (ELO, "0") => 0,
            _ => return None,
        };
        (self.battery_level_percent? == value.to_string()).then_some(value)
    }
}

fn decode(pid: u16, json: &str) -> Result<u8> {
    if !PIDS.contains(&pid) || json.len() > MAX_JSON {
        return Err(CHANGED);
    }
    let entries: Vec<Entry<'_>> = serde_json::from_str(json).map_err(|_| CHANGED)?;
    if entries.len() > MAX_DEVICES {
        return Err(CHANGED);
    }
    let mut matched = None;
    let mut seen = [false; MAX_DEVICES];
    for entry in &entries {
        // The daemon combines separately cached statuses with the current
        // device table. Reject orphaned slots and ambiguous reassignment.
        if entry.index >= entries.len()
            || seen[entry.index]
            || entry.usb_vid == 0
            || entry.usb_pid == 0
        {
            return Err(CHANGED);
        }
        seen[entry.index] = true;
        if (entry.usb_vid, entry.usb_pid) == (0x1e7d, pid)
            && matched.replace(&entry.status).is_some()
        {
            return Err(CHANGED);
        }
    }
    matched.ok_or(NO_READING)?.percent(pid).ok_or(NO_READING)
}

trait Broadcast {
    async fn owner(&self) -> Option<String>;
    async fn change(&self, owner: &str) -> Option<String>;
}

async fn sample(bus: &impl Broadcast, pid: u16) -> Result<Vec<Reading>> {
    if !PIDS.contains(&pid) {
        return Err(UNAVAILABLE);
    }
    let owner = bus.owner().await.ok_or(UNAVAILABLE)?;
    let json = bus.change(&owner).await.ok_or(NO_READING)?;
    let percent = decode(pid, &json)?;
    if bus.owner().await.as_deref() != Some(&owner) {
        return Err(CHANGED);
    }
    Ok(vec![Reading {
        label: "Cached Eruption battery",
        value: f32::from(percent),
        unit: "%",
    }])
}

#[cfg(target_os = "linux")]
mod system {
    use super::{Broadcast, MAX_JSON};
    use std::{future::poll_fn, os::unix::fs::MetadataExt, pin::pin};
    use zbus::{
        Connection, MatchRule, Message, MessageStream, Proxy, export::futures_core::Stream,
        message::Type,
    };

    const SERVICE: &str = "org.eruption";
    const PATH: &str = "/org/eruption/devices";
    const INTERFACE: &str = "org.eruption.Device";
    const EVENT: &str = "DeviceStatusChanged";

    pub(super) struct Local(Connection);

    impl Local {
        pub(super) async fn connect() -> Option<Self> {
            // SAFETY: getuid and geteuid have no preconditions or failure case.
            let (uid, euid) = unsafe { (libc::getuid(), libc::geteuid()) };
            if uid == 0 || uid != euid {
                return None;
            }
            // Never use an environment-supplied address or a session bus.
            for path in ["/run", "/run/dbus"] {
                let dir = std::fs::symlink_metadata(path).ok()?;
                if !dir.is_dir() || dir.uid() != 0 || dir.mode() & 0o022 != 0 {
                    return None;
                }
            }
            let socket = tokio::net::UnixStream::connect("/run/dbus/system_bus_socket")
                .await
                .ok()?;
            if socket.peer_cred().ok()?.uid() != 0 {
                return None;
            }
            let conn = zbus::connection::Builder::unix_stream(socket)
                .build()
                .await
                .ok()?;
            Some(Self(conn))
        }
    }

    fn filter(owner: &str) -> Option<MatchRule<'_>> {
        if !owner.starts_with(':') {
            return None;
        }
        Some(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(owner)
                .ok()?
                .path(PATH)
                .ok()?
                .interface(INTERFACE)
                .ok()?
                .member(EVENT)
                .ok()?
                .build(),
        )
    }

    fn payload(rule: &MatchRule<'_>, msg: &Message) -> Option<String> {
        let header = msg.header();
        let body = msg.body();
        if !rule.matches(msg).ok()?
            || header.destination().is_some()
            || header.unix_fds().unwrap_or_default() != 0
            || body.len() > MAX_JSON + 5
        {
            return None;
        }
        let json = body.deserialize::<&str>().ok()?;
        // D-Bus string = u32 length, UTF-8 data, one NUL terminator.
        (json.len() + 5 == body.len()).then(|| json.to_owned())
    }

    impl Broadcast for Local {
        async fn owner(&self) -> Option<String> {
            // Only the bus broker receives method calls. Name-owner lookup
            // cannot auto-start Eruption or enter its authorization path.
            let bus = Proxy::new(
                &self.0,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
            )
            .await
            .ok()?;
            let unique: String = bus.call("GetNameOwner", &(SERVICE,)).await.ok()?;
            let uid: u32 = bus
                .call("GetConnectionUnixUser", &(unique.as_str(),))
                .await
                .ok()?;
            (uid == 0 && unique.starts_with(':')).then_some(unique)
        }

        async fn change(&self, owner: &str) -> Option<String> {
            let rule = filter(owner)?;
            let messages = MessageStream::for_match_rule(rule.clone(), &self.0, Some(1))
                .await
                .ok()?;
            let mut messages = pin!(messages);
            let msg = poll_fn(|cx| messages.as_mut().poll_next(cx)).await?.ok()?;
            payload(&rule, &msg)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn accepts_only_one_broadcast_string_from_the_pinned_owner() {
            let rule = filter(":1.23").unwrap();
            let event = || {
                Message::signal(PATH, INTERFACE, EVENT)
                    .unwrap()
                    .sender(":1.23")
                    .unwrap()
            };
            let value = "[{}]";
            let msg = event().build(&value).unwrap();
            assert_eq!(payload(&rule, &msg).as_deref(), Some(value));
            assert!(filter(SERVICE).is_none());
            assert!(payload(&filter(":1.24").unwrap(), &msg).is_none());
            for other in [
                event().destination(":1.2").unwrap().build(&value).unwrap(),
                event()
                    .member("DeviceHotplug")
                    .unwrap()
                    .build(&value)
                    .unwrap(),
                event()
                    .path("/org/eruption")
                    .unwrap()
                    .build(&value)
                    .unwrap(),
                event()
                    .interface("org.eruption.Status")
                    .unwrap()
                    .build(&value)
                    .unwrap(),
                event().build(&(value, value)).unwrap(),
                event().build(&"X".repeat(MAX_JSON + 1)).unwrap(),
            ] {
                assert!(payload(&rule, &other).is_none());
            }
        }
    }
}

/// One explicit request. The caller verifies the unique OS device allocation
/// before and after the wait. No bus connection during enumeration or tests.
#[cfg(target_os = "linux")]
pub(super) fn battery(pid: u16) -> Result<Vec<Reading>> {
    if cfg!(test)
        || crate::engine::hardware_output_disabled()
        || !PIDS.contains(&pid)
        || tokio::runtime::Handle::try_current().is_ok()
    {
        return Err(UNAVAILABLE);
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| UNAVAILABLE)?;
    runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(4), async {
            let bus = system::Local::connect().await.ok_or(UNAVAILABLE)?;
            sample(&bus, pid).await
        })
        .await
        .map_err(|_| NO_READING)?
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn entry(index: usize, pid: u16, raw: u8, percent: u8) -> String {
        serde_json::json!({
            "index": index,
            "usb_vid": 0x1e7d,
            "usb_pid": pid,
            "status": {
                "battery-level-raw": raw.to_string(),
                "battery-level-percent": percent.to_string(),
                "transceiver-enabled": "true"
            }
        })
        .to_string()
    }

    #[test]
    fn exact_models_and_independent_driver_scales() {
        for (pid, scale) in [
            (
                KAIN,
                &[(71, 100), (64, 80), (65, 60), (66, 40), (67, 20), (68, 0)][..],
            ),
            (ELO, &[(4, 100), (3, 75), (2, 50), (1, 25), (0, 0)]),
        ] {
            assert!(model(pid).is_some());
            for &(raw, percent) in scale {
                let json = format!("[{}]", entry(0, pid, raw, percent));
                assert_eq!(decode(pid, &json), Ok(percent));
                assert!(decode(pid, &format!("[{}]", entry(0, pid, raw, percent ^ 1))).is_err());
            }
        }
        assert_eq!(model(0x2d60), None);
        assert!(decode(KAIN, &format!("[{}]", entry(0, KAIN, 4, 100))).is_err());
        assert!(decode(ELO, &format!("[{}]", entry(0, ELO, 71, 100))).is_err());
    }

    #[test]
    fn no_cross_device_merge_or_guessing_on_reassignment() {
        let mouse = entry(0, KAIN, 64, 80);
        let headset = entry(1, ELO, 1, 25);
        let json = format!("[{headset},{mouse}]");
        assert_eq!(decode(KAIN, &json), Ok(80));
        assert_eq!(decode(ELO, &json), Ok(25));
        for other in [
            entry(1, KAIN, 64, 80),
            entry(0, ELO, 3, 75),
            entry(2, ELO, 3, 75),
            entry(1, 0, 3, 75),
        ] {
            assert_eq!(decode(KAIN, &format!("[{mouse},{other}]")), Err(CHANGED));
        }
        assert!(decode(KAIN, &json.replace("7805", "7804")).is_err());
        assert!(decode(0x2d60, &json).is_err());
    }

    #[test]
    fn malformed_stale_or_disconnected_data_never_implies_a_reading() {
        let json = format!("[{}]", entry(0, ELO, 2, 50));
        for bad in [
            "[]".into(),
            "private invalid payload".into(),
            format!("{} ", " ".repeat(MAX_JSON)),
            json.replace("\"true\"", "true"),
            json.replace("true", "false"),
            json.replace("\"true\"", "null"),
            json.replace("\"50\"", "\"50.0\""),
            json.replace("\"50\"", "\"unknown\""),
            json.replace("\"50\"", "\"101\""),
            json.replace("\"50\"", "\"50\",\"battery-level-percent\":\"50\""),
            json.replace("battery-level-raw", "other"),
            json.replace("transceiver-enabled", "other"),
            json.replace("battery-level-percent", "other"),
            format!(
                "[{}]",
                (0..=MAX_DEVICES)
                    .map(|i| entry(i, 100 + i as u16, 2, 50))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        ] {
            assert!(matches!(decode(ELO, &bad), Err(CHANGED | NO_READING)));
        }
    }

    struct Fake {
        owners: Cell<[Option<&'static str>; 2]>,
        update: Option<String>,
    }

    impl Broadcast for Fake {
        async fn owner(&self) -> Option<String> {
            let [now, next] = self.owners.get();
            self.owners.set([next, None]);
            now.map(str::to_owned)
        }

        async fn change(&self, owner: &str) -> Option<String> {
            assert_eq!(owner, ":1.37");
            self.update.clone()
        }
    }

    #[tokio::test]
    async fn pin_one_unchanged_owner_and_require_a_new_event() {
        let mut bus = Fake {
            owners: Cell::new([Some(":1.37"); 2]),
            update: Some(format!("[{}]", entry(0, KAIN, 65, 60))),
        };
        let readings = sample(&bus, KAIN).await.unwrap();
        assert_eq!(readings.len(), 1);
        assert_eq!(readings[0].value, 60.0);
        assert_eq!(readings[0].unit, "%");
        assert_eq!(readings[0].label, "Cached Eruption battery");
        assert_eq!(sample(&bus, KAIN).await.unwrap_err(), UNAVAILABLE);
        for changed in [None, Some(":1.38")] {
            bus.owners.set([Some(":1.37"), changed]);
            assert_eq!(sample(&bus, KAIN).await.unwrap_err(), CHANGED);
        }
        bus.owners.set([Some(":1.37"); 2]);
        bus.update = None;
        assert_eq!(sample(&bus, KAIN).await.unwrap_err(), NO_READING);
        assert_eq!(sample(&bus, 0x2d00).await.unwrap_err(), UNAVAILABLE);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tests_never_connect_to_a_real_bus() {
        assert_eq!(battery(ELO).unwrap_err(), UNAVAILABLE);
    }
}
