//! Finite USB exemptions for two wildcard HID detectors in the *pinned*
//! backend. A user's catalog or report must never add a permission.
use crate::native;
use serde::Deserialize;
use std::fmt::Write;

const REVISION: &str = "8e16de27858cf2be6af54a33ce003df74cb9fd3e";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry<T> {
    schema: String,
    vendor_id: String,
    detector: String,
    openrgb_revision: String,
    usage_page: Option<String>,
    usage: Option<String>,
    devices: Vec<T>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keyboard {
    product_id: String,
    model: String,
    upstream_id: String,
    layout_patch: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Peripheral {
    product_id: String,
    model: String,
    source: String,
    lighting: Vec<String>,
    note: String,
}

fn check<T>(data: &Registry<T>, name: &str, vid: &str, detector: &str) {
    assert_eq!(data.schema, format!("airglow.{name}.v1"));
    assert_eq!(data.vendor_id, vid);
    assert_eq!(data.detector, detector);
    assert_eq!(
        data.openrgb_revision, REVISION,
        "Review the compiled detector and repeat the USB trials"
    );
    assert!(!data.devices.is_empty() && data.devices.len() <= 64);
}

fn pid_after(prev: u16, raw: &str) -> u16 {
    let pid = u16::from_str_radix(raw, 16).expect("exact hexadecimal product ID");
    assert_eq!(format!("{pid:04X}"), raw);
    assert!(
        pid > prev && pid != u16::MAX,
        "duplicate, out-of-order or placeholder PID"
    );
    pid
}

pub fn emit(out: &mut String) {
    let keys: Registry<Keyboard> =
        native::parse("keychron", include_str!("../keychron.json")).unwrap();
    let mice_and_keys: Registry<Peripheral> =
        native::parse("logitech", include_str!("../logitech.json")).unwrap();
    check(&keys, "keychron", "3434", "Keychron RGB QMK/ZMK Keyboard");
    check(&mice_and_keys, "logitech", "046D", "Logitech HID++ 2.0");
    assert_eq!(keys.usage_page.as_deref(), Some("FF60"));
    assert_eq!(keys.usage.as_deref(), Some("0061"));
    assert!(mice_and_keys.usage.is_none() && mice_and_keys.usage_page.is_none());
    out.push_str("pub const BRIDGE_USB: &[BridgeUsb] = &[\n");
    let mut pid = 0;
    for device in keys.devices {
        pid = pid_after(pid, &device.product_id);
        assert!(device.model.starts_with("Keychron ") && native::text(&device.model));
        assert!(
            device.upstream_id.starts_with("KEYCHRON_") && device.upstream_id.ends_with("_PID")
        );
        assert!(
            device
                .upstream_id
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
        );
        assert_eq!(device.layout_patch, pid != 0x0130);
        writeln!(out,"BridgeUsb {{ vid: 0x3434, pid: {pid}, model: {:?}, detector: {:?}, requirement: {:?} }},",
            device.model, keys.detector, "Requires a positive Keychron RGB firmware handshake and a nonempty LED layout.").unwrap();
    }
    pid = 0;
    for device in mice_and_keys.devices {
        pid = pid_after(pid, &device.product_id);
        assert!(device.model.starts_with("Logitech ") && native::text(&device.model));
        assert!(native::source(&device.source) && native::text(&device.note));
        let ids = device
            .lighting
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert!(matches!(
            ids.as_slice(),
            ["8070", "8080"] | ["8071"] | ["8071", "8081"]
        ));
        writeln!(out,"BridgeUsb {{ vid: 0x046d, pid: {pid}, model: {:?}, detector: {:?}, requirement: {:?} }},",
            device.model, mice_and_keys.detector, device.note).unwrap();
    }
    out.push_str("];\n");
}
