//! Display-only projection of an existing local LibreHardwareMonitor owner.
//! A label or path by itself cannot identify a product. Serial-bearing stems
//! group readings in memory only. See docs/USB_EXPANSION.md for driver sources.

use super::{Product, Protocol, Reading, Target, fans};
use crate::sensors::{SensorReading, SensorSnapshot};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

fn hex(value: &str) -> Option<u16> {
    if value.len() != 4 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(value, 16).ok()
}

pub(super) fn supported(pair: super::Pair) -> bool {
    matches!(
        pair,
        fans::RAZER
            | fans::ARCTIC
            | (0x0c70, 0xf00e | 0xf010 | 0xf012)
            | (0x1e71, 0x3008 | 0x300c | 0x300e)
    )
}

fn escaped_match(target: &Target, reported: &str) -> bool {
    // LHM 0.9.6 uses Uri.EscapeDataString on the OS device path when
    // HidSharp cannot fetch a serial. Compare to enumeration, never open
    // or decode a path from the monitor. Require the complete collection.
    let path = target.path.as_bytes();
    if path.is_empty() || path.len() > 1024 || !supported(target.product.pair) {
        return false;
    }
    let mut encoded = String::new();
    for &byte in path {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    if path.starts_with(b"/") {
        encoded == reported
    } else {
        encoded.eq_ignore_ascii_case(reported)
    }
}

/// Ownership is a weaker claim than a valid measurement. An unknown
/// channel, stale sample, or invalid unit must not invite another USB client.
pub(super) fn claims(snapshot: &SensorSnapshot, target: &Target) -> bool {
    if !snapshot.lhm_connected || !supported(target.product.pair) {
        return false;
    }
    snapshot.readings.iter().any(|sensor| {
        let mut fields = sensor.id.split('/');
        if fields.next() != Some("")
            || !fields
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("usbhid"))
        {
            return false;
        }
        let Some(first) = fields.next() else {
            return false;
        };
        let Some(pid) = fields.next() else {
            return false;
        };
        if let (Some(vid), Some(pid)) = (hex(first), hex(pid)) {
            (vid, pid) == target.product.pair
        } else {
            escaped_match(target, first)
        }
    })
}

fn stem(id: &str, targets: &[Target]) -> Option<Product> {
    let mut fields = id.split('/');
    if !fields.next()?.is_empty() || !fields.next()?.eq_ignore_ascii_case("usbhid") {
        return None;
    }
    let first = fields.next()?;
    let Some(pid) = fields.next() else {
        let mut matched = targets.iter().filter(|target| escaped_match(target, first));
        let target = matched.next()?;
        return (matched.next().is_none() && target.unique()).then_some(target.product);
    };
    let product = Product::lookup((hex(first)?, hex(pid)?))?;
    if !supported(product.pair) {
        return None;
    }
    let instance = fields.next()?;
    if instance.len() > 512 || fields.next().is_some() {
        return None;
    }
    if instance.is_empty() {
        // Several USB fan controllers do not expose iSerial. There must be
        // exactly one matching, unambiguous OS allocation for this pair.
        let mut found = targets.iter().filter(|t| t.product == product);
        return (found.next()?.unique() && found.next().is_none()).then_some(product);
    }
    if instance.trim().is_empty() {
        return None;
    }
    Some(product)
}

fn field<'a>(r: &'a SensorReading, targets: &[Target]) -> Option<(&'a str, Product, Reading)> {
    let (path, index) = r.id.rsplit_once('/')?;
    if index.len() > 2
        || index.starts_with('0') && index.len() > 1
        || !index.bytes().all(|v| v.is_ascii_digit())
    {
        return None;
    }
    let index = index.parse::<usize>().ok()?;
    let (id, kind) = path.rsplit_once('/')?;
    if !kind.eq_ignore_ascii_case(&r.sensor_type) {
        return None;
    }
    let product = stem(id, targets)?;
    let value = r.value;
    if !value.is_finite() {
        return None;
    }
    let (label, unit) = match (
        product.protocol,
        product.pair.1,
        r.sensor_type.as_ref(),
        index,
    ) {
        (Protocol::Razer, _, "fan", 0..=7) => (fans::CHANNELS[index], "rpm"),
        // LHM 0.9.6 uses one-based sensor identifiers in this driver only.
        (Protocol::Arctic, _, "fan", 1..=10) => (fans::CHANNELS[index - 1], "rpm"),
        (Protocol::Aqua, 0xf010, "temperature", 0..=3) => (
            ["Sensor 1", "Sensor 2", "Sensor 3", "Sensor 4"][index],
            "°C",
        ),
        (Protocol::Aqua, 0xf012, "flow", 0)
            if (0.0..6553.5).contains(&value) && value != 3276.7 =>
        {
            ("Flow", "L/h")
        }
        (Protocol::Aqua, 0xf012, "level", 0) if (0.0..=100.0).contains(&value) => {
            ("Water quality", "%")
        }
        (Protocol::Aqua, 0xf012, "conductivity", 0) if (2.0..=200.0).contains(&value) => {
            ("Conductivity", "µS/cm")
        }
        (Protocol::Aqua, 0xf012, "temperature", 1) => ("External", "°C"),
        (
            Protocol::Aqua | Protocol::Kraken,
            0xf012 | 0xf00e | 0x3008 | 0x300c | 0x300e,
            "temperature",
            0,
        ) => ("Coolant", "°C"),
        (Protocol::Aqua | Protocol::Kraken, 0xf00e | 0x3008 | 0x300c | 0x300e, "fan", 0) => {
            ("Pump", "rpm")
        }
        (Protocol::Aqua | Protocol::Kraken, 0xf00e | 0x3008 | 0x300c | 0x300e, "fan", 1) => {
            ("Fan", "rpm")
        }
        _ => return None,
    };
    if (unit == "rpm" && (!(0.0..65535.0).contains(&value) || value.fract() != 0.0))
        || (unit == "°C" && !(-55.0..=150.0).contains(&value))
    {
        return None;
    }
    Some((id, product, Reading { label, unit, value }))
}

pub(super) fn groups_with_targets(
    snapshot: &SensorSnapshot,
    local: bool,
    targets: &[Target],
) -> BTreeMap<String, (Product, Vec<Reading>)> {
    let mut result = BTreeMap::new();
    if !local
        || snapshot.native.is_some()
        || !snapshot.online
        || !snapshot.lhm_connected
        || snapshot.is_cached_fallback
    {
        return result;
    }
    let mut duplicate = BTreeSet::new();
    for sensor in &snapshot.readings {
        let Some((id, product, reading)) = field(sensor, targets) else {
            continue;
        };
        let row = result
            .entry(id.to_owned())
            .or_insert_with(|| (product, Vec::<Reading>::new()));
        if row.1.iter().any(|other| other.label == reading.label) {
            duplicate.insert(id);
        } else {
            row.1.push(reading);
        }
    }
    for id in duplicate {
        result.remove(id);
    }
    for (_, values) in result.values_mut() {
        values.sort_by_key(|r| fans::CHANNELS.iter().position(|v| *v == r.label));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lighting_usb::{Capability, Environment, Service, Target};
    use std::{sync::Arc, time::Instant};

    #[test]
    fn unrenderable_local_measurements_retain_an_owner_without_matching_other_products() {
        let mut sample = owner("1532/0F3C", &[("Fan", 99, "720 RPM")]);
        let target = Target::fixture(fans::RAZER, "/dev/hidraw7");
        assert!(groups(&sample, true).is_empty());
        assert!(claims(&sample, &target));
        assert!(!claims(
            &sample,
            &Target::fixture(fans::ARCTIC, "/dev/hidraw8")
        ));
        sample.readings[0].id = "/usbhid/%2Fdev%2Fhidraw7/fan/99".into();
        assert!(claims(&sample, &target));
        assert!(!claims(
            &sample,
            &Target::fixture(fans::RAZER, "/dev/hidraw70")
        ));
        sample.lhm_connected = false;
        assert!(!claims(&sample, &target));
    }

    fn groups(s: &SensorSnapshot, local: bool) -> BTreeMap<String, (Product, Vec<Reading>)> {
        groups_with_targets(s, local, &[])
    }

    fn owner(pair: &str, values: &[(&str, usize, &str)]) -> SensorSnapshot {
        use serde_json::json;
        let part = format!("/usbhid/{pair}/test-unit");
        let fields = values
            .iter()
            .map(|(kind, index, value)| {
                json!({
                    "SensorId":format!("{part}/{kind}/{index}"), "Type":kind,
                    "Text":"arbitrary", "Value":value,
                })
            })
            .collect::<Vec<_>>();
        let json = json!({"Text":"PC","Children":[{"Text":"some cooler","HardwareId":part,"Children":fields}]});
        let mut sample = crate::sensors::parse_lhm_bytes(json.to_string().as_bytes()).unwrap();
        sample.online = true;
        sample.lhm_connected = true;
        sample
    }

    #[test]
    fn exact_owners_reuse_current_sensor_data_and_never_repeat_scaling() {
        let values = [
            ("Fan", 0, "1250 RPM"),
            ("Fan", 1, "563 RPM"),
            ("Fan", 7, "77 RPM"),
            ("Fan", 8, "88 RPM"),
            ("Fan", 10, "100 RPM"),
            ("Fan", 11, "333 RPM"),
            ("Temperature", 0, "86 F"),
            ("Temperature", 1, "31 C"),
            ("Temperature", 3, "29 C"),
            ("Temperature", 4, "21 C"),
            ("Control", 0, "99 %"),
            ("Level", 0, "86.83 %"),
            ("Flow", 0, "206.5 L/h"),
            ("Conductivity", 0, "17.7 µS/cm"),
        ];
        for pair in [
            "1E71/3008",
            "1e71/300c",
            "1e71/300E",
            "0c70/f00E",
            "0c70/f010",
            "0c70/f012",
            "1532/0F3C",
            "3904/F001",
        ] {
            let input = owner(pair, &values);
            let before = input.clone();
            let found = groups(&input, true);
            assert_eq!(found.len(), 1, "{pair}");
            let (product, readings) = found.values().next().unwrap();
            let expected: &[(&str, f32)] = match product.pair {
                fans::ARCTIC => &[
                    ("Fan 1", 563.),
                    ("Fan 7", 77.),
                    ("Fan 8", 88.),
                    ("Fan 10", 100.),
                ],
                fans::RAZER => &[("Fan 1", 1250.), ("Fan 2", 563.), ("Fan 8", 77.)],
                (0x0c70, 0xf010) => &[("Sensor 1", 30.), ("Sensor 2", 31.), ("Sensor 4", 29.)],
                (0x0c70, 0xf012) => &[
                    ("Flow", 206.5),
                    ("Coolant", 30.),
                    ("External", 31.),
                    ("Conductivity", 17.7),
                    ("Water quality", 86.83),
                ],
                _ => &[("Coolant", 30.), ("Pump", 1250.), ("Fan", 563.)],
            };
            assert_eq!(readings.len(), expected.len(), "{pair} {readings:?}");
            for &(label, value) in expected {
                assert!(
                    readings
                        .iter()
                        .any(|r| r.label == label && (r.value - value).abs() < 0.001),
                    "{pair} {readings:?}"
                );
            }
            assert_eq!(input, before);
            assert!(groups(&input, false).is_empty());
        }
    }

    #[test]
    fn ambiguous_stale_or_unrecognized_sensor_ids_never_grant_a_reading() {
        for pair in [
            "1532/0F3D",
            "1E71/3014",
            "0C70/F00F",
            "0C70/F010",
            "1E71/3008/extra",
            "1E71/300X",
            "1E71/3008/",
            "1e71/+008",
            "0000/3008",
        ] {
            assert!(groups(&owner(pair, &[("fan", 0, "90 RPM")]), true).is_empty());
        }
        let mut s = owner(
            "1e71/3008",
            &[
                ("fan", 0, "90 RPM"),
                ("fan", 1, "NA"),
                ("temperature", 0, "327.67 C"),
            ],
        );
        assert_eq!(groups(&s, true).values().next().unwrap().1.len(), 1);
        s.is_cached_fallback = true;
        assert!(groups(&s, true).is_empty());
        s.is_cached_fallback = false;
        s.readings.push(s.readings[0].clone());
        assert!(groups(&s, true).is_empty());
        s.readings.last_mut().unwrap().id = "/usbhid/1e71/3008/second/fan/0".into();
        assert_eq!(groups(&s, true).len(), 2);
    }

    #[test]
    fn missing_serial_requires_exactly_one_local_target_or_exact_escaped_os_path() {
        let mut sample = owner("1532/0F3C", &[("fan", 0, "1251 RPM")]);
        sample.readings[0].id = "/usbhid/1532/0F3C//fan/0".into();
        let target = Target::fixture(fans::RAZER, r"\\?\hid#vid_1532&pid_0f3c&mi_00#one");
        let other = Target::fixture(fans::RAZER, r"\\?\hid#vid_1532&pid_0f3c&mi_00#two");
        assert!(groups(&sample, true).is_empty());
        let single = std::slice::from_ref(&target);
        assert!(groups_with_targets(&sample, false, single).is_empty());
        let found = groups_with_targets(&sample, true, single);
        assert_eq!(found.values().next().unwrap().1[0].label, "Fan 1");
        assert!(groups_with_targets(&sample, true, &[target.clone(), other.clone()]).is_empty());
        sample.readings[0].id =
            "/usbhid/%5C%5C%3F%5Chid%23vid_1532%26pid_0f3c%26mi_00%23one/fan/0".into();
        assert_eq!(groups_with_targets(&sample, true, single).len(), 1);
        assert!(groups_with_targets(&sample, true, &[other]).is_empty());
        assert!(groups(&sample, true).is_empty());
        sample.readings[0].id = sample.readings[0].id.replace("mi_00", "mi_01");
        assert!(groups_with_targets(&sample, true, single).is_empty());
    }

    #[test]
    fn live_local_sensor_owner_suppresses_duplicate_raw_target_and_redacts_identity() {
        let sensors = Arc::new(owner("1E71/3008", &[("fan", 0, "90 RPM")]));
        let make = |local| Environment {
            blocked: false,
            lights_on: true,
            sdk_pending: false,
            peer: None,
            sensors_fresh: true,
            sdk: &[],
            conflicts: &[],
            lhm_local: local,
            sensors: &sensors,
        };
        let mut service = Service::default();
        service.discover(&[Target::fixture((0x1e71, 0x3008), "one")]);
        service.tick(make(true), Instant::now());
        assert_eq!(service.snapshot.len(), 1);
        let row = &service.snapshot[0];
        assert_eq!(row.capability, Capability::LocalMonitor);
        assert!(!format!("{row:?}").contains("test-unit"));
        let key = row.key;
        service.tick(make(false), Instant::now());
        let next = &service.snapshot[0];
        assert_ne!(key, next.key);
        assert_eq!(next.capability, Capability::Query);
        assert!(next.readings.is_empty());
    }
}
