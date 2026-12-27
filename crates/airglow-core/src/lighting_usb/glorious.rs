//! One battery feature exchange on the Model O- Wireless receiver.
//! See docs/USB_GLORIOUS.md for measured data, timing and limitations.

use super::{Interface, Reading, descriptor::Reports};

pub(super) const ID: (u16, u16) = (0x258a, 0x2024);
pub(super) const DELAY_MS: u64 = 100;
const COLLECTION: (u16, u16) = (0xffff, 0);
const BYTES: usize = 65;

/// Interface 1 also has usage page FFFF, but shares a collection set with
/// keyboard functions. The configuration interface uses local usage zero.
pub(super) fn eligible(info: &Interface<'_>) -> bool {
    (info.vid, info.pid) == ID
        && info.release_number == 0x0100
        && info.manufacturer == "Glorious"
        && info.product == "Model O- Wireless"
        && info.interface == 2
        && (info.usage_page, info.usage) == COLLECTION
}

/// Require a dedicated feature collection. Reports::parse rejects multiple
/// top-level collections. Never select by feature length or vendor alone.
pub(super) fn accepts(info: &Interface<'_>, reports: &Reports) -> bool {
    eligible(info)
        && reports.collection == COLLECTION
        && reports.feature.len() == 1
        && reports.feature.get(&0) == Some(&BYTES)
        && reports.input.is_empty()
        && reports.output.is_empty()
        && info.output_bytes == 0
}

/// One SET_FEATURE, then one GET_FEATURE after DELAY_MS. The first byte is
/// hidapi's zero prefix. The other unassigned bytes remain zero.
pub(super) fn request() -> [u8; BYTES] {
    let mut report = [0; BYTES];
    report[3] = 2;
    report[4] = 2;
    report[6] = 0x83;
    report
}

/// Accept only the observed awake receiver response. There is no sequence
/// number. Even a matching report cannot prove when the level was measured.
/// Never substitute a cached value, infer charging or log the opaque tail.
pub(super) fn parse(reply: &[u8]) -> Option<Vec<Reading>> {
    if reply.len() != BYTES || !reply.starts_with(&[0, 0xa1, 0, 2, 2, 0, 0x83, 0]) {
        return None;
    }
    let level = reply[8];
    if !(1..=100).contains(&level) {
        return None;
    }
    Some(vec![Reading {
        label: "Reported battery",
        value: f32::from(level),
        unit: "%",
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receiver() -> Interface<'static> {
        Interface {
            vid: 0x258a,
            pid: 0x2024,
            release_number: 0x0100,
            manufacturer: "Glorious",
            product: "Model O- Wireless",
            usage_page: 0xffff,
            usage: 0,
            interface: 2,
            output_bytes: 0,
        }
    }

    // Synthetic example of the required shape and published descriptor
    // length. The owner published the HID class header, not these items.
    const SINGLE_FEATURE: [u8; 20] = [
        0x06, 0xff, 0xff, 0x09, 0, 0xa1, 1, 0x15, 0, 0x25, 0xff, 0x75, 8, 0x95, 64, 0x09, 1, 0xb1,
        2, 0xc0,
    ];

    #[test]
    fn only_the_recorded_receiver_and_vendor_interface_match() {
        let reports = Reports::parse(&SINGLE_FEATURE).unwrap();
        assert_eq!(reports.collection, (0xffff, 0));
        assert_eq!(reports.feature.get(&0), Some(&65));
        assert!(accepts(&receiver(), &reports));
        for pid in [0x2013, 0x2014, 0x2022, 0x2023, 0x2025, 0x2026, 0x2027] {
            assert!(!eligible(&Interface { pid, ..receiver() }));
        }
        for other in [
            Interface {
                vid: 0,
                ..receiver()
            },
            Interface {
                release_number: 0x0101,
                ..receiver()
            },
            Interface {
                manufacturer: "",
                ..receiver()
            },
            Interface {
                product: "Model O Wireless",
                ..receiver()
            },
            Interface {
                interface: -1,
                ..receiver()
            },
            Interface {
                interface: 0,
                ..receiver()
            },
            Interface {
                interface: 1,
                ..receiver()
            },
            Interface {
                usage: 1,
                ..receiver()
            },
            Interface {
                usage_page: 0xff00,
                ..receiver()
            },
        ] {
            assert!(!eligible(&other));
            assert!(!accepts(&other, &reports));
        }
        assert!(!accepts(
            &Interface {
                output_bytes: 65,
                ..receiver()
            },
            &reports
        ));
    }

    #[test]
    fn reject_shared_numbered_and_wrong_length_reports() {
        let good = || Reports::parse(&SINGLE_FEATURE).unwrap();
        for wrong in [0, 64, 66] {
            let mut r = good();
            r.feature.insert(0, wrong);
            assert!(!accepts(&receiver(), &r));
        }
        let mut r = good();
        r.feature.insert(1, 65);
        assert!(!accepts(&receiver(), &r));
        r.feature.remove(&0);
        assert!(!accepts(&receiver(), &r));
        for command in [0x81, 0x91] {
            let mut bytes = SINGLE_FEATURE.to_vec();
            bytes.splice(19..19, [9, 2, command, 2]);
            let shared = Reports::parse(&bytes).unwrap();
            assert!(!accepts(&receiver(), &shared));
        }
        let mut other = good();
        other.collection.1 = 1;
        assert!(!accepts(&receiver(), &other));
        assert!(Reports::parse(&SINGLE_FEATURE.repeat(2)).is_none());
    }

    #[test]
    fn status_request_is_zero_padded_and_never_its_own_reply() {
        let data = request();
        assert_eq!(data.len(), 65);
        assert_eq!(&data[..7], &[0, 0, 0, 2, 2, 0, 0x83]);
        assert!(data[7..].iter().all(|&b| b == 0));
        assert!(parse(&data).is_none());
        assert_eq!(DELAY_MS, 100);
    }

    // HaloBattery #221 published prefixes. The remaining bytes are padding
    // for the offline test only. No raw owner diagnostics are bundled.
    fn awake() -> [u8; 65] {
        let mut reply = [0; 65];
        reply[..12].copy_from_slice(&[0, 0xa1, 0, 2, 2, 0, 0x83, 0, 0x26, 0, 0, 0]);
        reply
    }

    #[test]
    fn receiver_reports_38_percent_but_sleeps_with_cable_attached() {
        let sample = awake();
        let data = parse(&sample).unwrap();
        assert_eq!(data.len(), 1);
        assert_eq!(data[0].label, "Reported battery");
        assert_eq!(data[0].unit, "%");
        assert_eq!(data[0].value, 38.0);
        let mut sleeping = [0; 65];
        sleeping[..9].copy_from_slice(&[0, 0xa4, 0, 2, 2, 0, 0x83, 0, 0]);
        assert!(parse(&sleeping).is_none());
        sleeping[8] = 38;
        assert!(parse(&sleeping).is_none());
    }

    #[test]
    fn reject_partial_shifted_stale_and_unrelated_frames() {
        let sample = awake();
        for n in 0..sample.len() {
            assert!(parse(&sample[..n]).is_none());
        }
        assert!(parse(&sample[1..]).is_none());
        assert!(parse(&[sample.as_slice(), &[0]].concat()).is_none());
        for pos in 0..8 {
            for byte in 0..=u8::MAX {
                if byte != sample[pos] {
                    let mut bad = sample;
                    bad[pos] = byte;
                    assert!(parse(&bad).is_none());
                }
            }
        }
        for level in 0..=u8::MAX {
            let mut reply = sample;
            reply[8] = level;
            assert_eq!(parse(&reply).is_some(), (1..=100).contains(&level));
        }
    }
}
