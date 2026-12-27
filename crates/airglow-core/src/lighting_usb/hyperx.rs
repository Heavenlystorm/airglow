//! Original Pulsefire Haste Wireless. Read one reported charge level.
//! No input-device interface, settings request or automatic polling.
//! Evidence and rejected variants are listed in docs/USB_HYPERX.md.
use super::{Interface, Reading, descriptor::Reports};

const RECEIVER: u16 = 0x028e;
const CABLE: u16 = 0x048e;
const BYTES: usize = 64;
const COLLECTION: (u16, u16) = (0xff00, 1);
const PRODUCT: &str = "HyperX Pulsefire Haste Wireless";
pub(super) const PIDS: &[u16] = &[RECEIVER, CABLE];

pub(super) fn model(pid: u16) -> Option<&'static str> {
    match pid {
        RECEIVER => Some("HyperX Pulsefire Haste Wireless (receiver)"),
        CABLE => Some("HyperX Pulsefire Haste Wireless (USB cable)"),
        _ => None,
    }
}

pub(super) fn eligible(info: &Interface<'_>) -> bool {
    info.vid == 0x03f0
        && matches!(
            (info.pid, info.release_number),
            (RECEIVER, 0x4109) | (CABLE, 0x1111)
        )
        && info.manufacturer == "HP, Inc"
        && info.product == PRODUCT
        && info.interface == 2
        && (info.usage_page, info.usage) == COLLECTION
}

/// Require a single application collection (enforced by Reports::parse)
/// and unnumbered 64-byte interrupt reports in both directions. The output
/// length includes hidapi's zero prefix. The input length excludes it.
pub(super) fn accepts(info: &Interface<'_>, reports: &Reports) -> bool {
    eligible(info)
        && reports.collection == COLLECTION
        && info.output_bytes == BYTES + 1
        && reports.only_output(0, BYTES + 1)
        && reports.input.len() == 1
        && reports.input.get(&0) == Some(&BYTES)
        && reports.feature.is_empty()
}

/// One explicit battery request. Repeated heartbeats can keep a link
/// active. Do not poll, retry or substitute the Haste 2 protocol.
pub(super) fn query(pid: u16) -> Option<Vec<u8>> {
    model(pid)?;
    let mut packet = vec![0; BYTES + 1];
    packet[1] = 0x51;
    Some(packet)
}

/// Reject ambiguous charge and mode fields. The heartbeat declares nine
/// bytes of data. Ignore opaque trailing fields and never estimate a value.
pub(super) fn readings(pid: u16, report: &[u8]) -> Option<Vec<Reading>> {
    if report.len() != BYTES || !report.starts_with(&[0x51, 0, 0, 9]) {
        return None;
    }
    let percent = match (pid, report[5], report[4]) {
        // A 2.4 GHz receiver can report a charging mouse, including a
        // cached status while it sleeps. Never infer freshness or mode.
        (RECEIVER, 0 | 1, level @ 1..=100) | (CABLE, 1, level @ 1..=100) => level,
        (CABLE, 2, 100) => 100,
        _ => return None,
    };
    Some(vec![Reading {
        label: "Reported battery",
        value: f32::from(percent),
        unit: "%",
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(pid: u16) -> Interface<'static> {
        Interface {
            vid: 0x03f0,
            pid,
            release_number: if pid == 0x028e { 0x4109 } else { 0x1111 },
            manufacturer: "HP, Inc",
            product: "HyperX Pulsefire Haste Wireless",
            usage_page: 0xff00,
            usage: 1,
            interface: 2,
            output_bytes: 65,
        }
    }

    // Synthetic vendor collection built from the documented I/O shape.
    const DESCRIPTOR: &[u8] = &[
        6, 0, 0xff, 9, 1, 0xa1, 1, 0x75, 8, 0x95, 64, 0x81, 2, 0x91, 2, 0xc0,
    ];

    #[test]
    fn only_the_recorded_cable_and_receiver_can_match() {
        let reports = Reports::parse(DESCRIPTOR).unwrap();
        assert_eq!(PIDS, &[0x028e, 0x048e]);
        for &pid in PIDS {
            assert!(accepts(&device(pid), &reports));
            for other in [
                Interface {
                    vid: 0x0951,
                    ..device(pid)
                },
                Interface {
                    release_number: 0,
                    ..device(pid)
                },
                Interface {
                    product: "HyperX Pulsefire Haste 2",
                    ..device(pid)
                },
                Interface {
                    manufacturer: "",
                    ..device(pid)
                },
                Interface {
                    interface: 1,
                    ..device(pid)
                },
                Interface {
                    usage_page: 1,
                    ..device(pid)
                },
                Interface {
                    usage: 2,
                    ..device(pid)
                },
            ] {
                assert!(!eligible(&other));
                assert!(!accepts(&other, &reports));
            }
            assert!(!accepts(
                &Interface {
                    output_bytes: 64,
                    ..device(pid)
                },
                &reports
            ));
        }
        assert!(!eligible(&Interface {
            pid: CABLE,
            ..device(RECEIVER)
        }));
        assert!(!eligible(&Interface {
            pid: RECEIVER,
            ..device(CABLE)
        }));
    }

    #[test]
    fn reject_other_collections_feature_reports_and_numbered_io() {
        let info = device(CABLE);
        let mut reports = Reports::parse(DESCRIPTOR).unwrap();
        assert!(Reports::parse(&[DESCRIPTOR, DESCRIPTOR].concat()).is_none());
        reports.collection = (1, 2);
        assert!(!accepts(&info, &reports));
        reports.collection = COLLECTION;
        reports.feature.insert(0, 65);
        assert!(!accepts(&info, &reports));
        reports.feature.clear();
        reports.input.insert(0, 63);
        assert!(!accepts(&info, &reports));
        reports.input.insert(0, 64);
        reports.output.insert(1, 65);
        assert!(!accepts(&info, &reports));
        reports.output.remove(&1);
        reports.input.insert(1, 64);
        assert!(!accepts(&info, &reports));
        reports.input.remove(&0);
        assert!(!accepts(&info, &reports));
    }

    fn heartbeat(percent: u8, state: u8) -> [u8; 64] {
        let mut data = [0; 64];
        data[..13].copy_from_slice(&[0x51, 0, 0, 9, percent, state, 0x0a, 0x1d, 0, 0, 0x10, 2, 4]);
        data
    }

    #[test]
    fn getter_and_reports_are_specific_to_the_original_haste_wireless() {
        let mut expected = [0; 65];
        expected[1] = 0x51;
        for &pid in PIDS {
            assert_eq!(query(pid).unwrap(), expected);
        }
        for pid in [0x1727, 0x0f8f, 0x0b97, 0x0d97, 0x0f98, 0x0ab5] {
            assert!(!eligible(&device(pid)));
            assert_eq!(query(pid), None);
            assert!(readings(pid, &heartbeat(50, 1)).is_none());
        }
        for (pid, percent, state) in [
            (RECEIVER, 100, 0),
            (RECEIVER, 1, 0),
            (CABLE, 85, 1),
            (CABLE, 100, 2),
        ] {
            let got = readings(pid, &heartbeat(percent, state)).unwrap();
            assert_eq!(got.len(), 1);
            assert_eq!(got[0].label, "Reported battery");
            assert_eq!(got[0].value, f32::from(percent));
            assert_eq!(got[0].unit, "%");
        }
    }

    #[test]
    fn receiver_can_answer_while_mouse_is_charging() {
        // Documented receiver heartbeat prefix with synthetic trailing bytes.
        let mut reply = [0; 64];
        reply[..13].copy_from_slice(&[0x51, 0, 0, 9, 0x54, 1, 0x0a, 0x18, 0, 0x64, 0x10, 2, 4]);
        assert_eq!(readings(RECEIVER, &reply).unwrap()[0].value, 84.0);
    }

    #[test]
    fn no_estimates_or_guesses_for_unknown_levels_or_wrong_mode() {
        for (pid, percent, state) in [
            (RECEIVER, 0, 0),
            (CABLE, 255, 1),
            (CABLE, 101, 1),
            (RECEIVER, 83, 3),
            (RECEIVER, 100, 2),
            (CABLE, 83, 0),
            (CABLE, 83, 2),
            (CABLE, 100, 3),
        ] {
            assert!(readings(pid, &heartbeat(percent, state)).is_none());
        }
        let good = heartbeat(75, 0);
        for n in 0..good.len() {
            assert!(readings(RECEIVER, &good[..n]).is_none());
        }
        assert!(readings(RECEIVER, &[good.as_slice(), &[0]].concat()).is_none());
        for pos in 0..4 {
            let mut bad = good;
            bad[pos] ^= 2;
            assert!(readings(RECEIVER, &bad).is_none());
        }
    }
}
