//! One-shot, unsaved static lighting on the wired Rival 3 Gen 2 strip.
//! See docs/USB_STEELSERIES.md for the evidence and limits of this route.

use super::{Interface, descriptor::Reports};

pub(super) const ID: (u16, u16) = (0x1038, 0x1870);
pub(super) const PORTS: u8 = 3;
// Rivalcfg's default spacing, also used in the independent Linux hardware run.
pub(super) const SPACING_MS: u64 = 50;
const MODEL: &str = "SteelSeries Rival 3 Gen 2";
const COLOR: u8 = 0x21;
const PAYLOAD: usize = 64;

pub(super) fn name(pid: u16) -> Option<&'static str> {
    (pid == ID.1).then_some(MODEL)
}

/// Restrict enumeration to the configuration interface. Interface 2 also
/// carries 64-byte reports, but it is a separate vendor event channel.
pub(super) fn eligible(info: &Interface<'_>) -> bool {
    (info.vid, info.pid) == ID
        && info.release_number == 0x0101
        && info.manufacturer == "SteelSeries"
        && info.product == MODEL
        && info.interface == 3
        && info.usage_page == 0xffc0
        && info.usage != 0
}

/// The published descriptor analysis specifies the vendor page, but not
/// its local usage. Require the exact same single application collection
/// on the open handle as in the OS enumeration. No numbered reports.
pub(super) fn accepts(info: &Interface<'_>, reports: &Reports) -> bool {
    eligible(info)
        && reports.collection == (info.usage_page, info.usage)
        && info.output_bytes == PAYLOAD + 1
        && reports.only_output(0, PAYLOAD + 1)
        && reports.input.len() == 1
        && reports.input.get(&0) == Some(&PAYLOAD)
        && reports.feature.len() == 1
        && reports.feature.get(&0) == Some(&515) // 514 bytes plus hidapi's zero prefix
}

/// RGB triplets occupy fixed positions even when just one zone is selected.
/// Strip order from the top is 0, 1, 2. Never change global brightness or save.
pub(super) fn packet(pid: u16, port: u8, colors: &[[u8; 3]]) -> Option<Vec<u8>> {
    let [color] = colors else { return None };
    if pid != ID.1 || port >= PORTS {
        return None;
    }
    let mut data = vec![0; PAYLOAD + 1];
    data[1] = COLOR; // Byte 0 is hidapi's unnumbered report prefix.
    data[2] = 1 << port;
    let start = 3 + usize::from(port) * 3;
    data[start..start + 3].copy_from_slice(color);
    Some(data)
}

/// Check the first reply to each command before sending another. The
/// device echoes the opcode only, without confirming the visible color.
pub(super) fn ack(report: &[u8]) -> bool {
    report.len() == PAYLOAD && report[0] == COLOR && report[1..].iter().all(|&b| b == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Interface<'static> {
        Interface {
            vid: 0x1038,
            pid: 0x1870,
            manufacturer: "SteelSeries",
            product: "SteelSeries Rival 3 Gen 2",
            release_number: 0x0101,
            usage_page: 0xffc0,
            usage: 1,
            interface: 3,
            output_bytes: 65,
        }
    }

    fn shape() -> Reports {
        // Synthetic descriptor for the published report lengths. The local
        // usage is a fixture value. This is not a physical descriptor dump.
        Reports::parse(&[
            0x06, 0xc0, 0xff, 0x09, 1, 0xa1, 1, 0x75, 8, 0x95, 64, 0x81, 2, 0x91, 2, 0x96, 2, 2,
            0xb1, 2, 0xc0,
        ])
        .unwrap()
    }

    #[test]
    fn only_the_reviewed_configuration_interface_can_send() {
        let reports = shape();
        assert!(accepts(&info(), &reports));
        assert_eq!(name(0x1870), Some("SteelSeries Rival 3 Gen 2"));
        for other in [
            Interface {
                vid: 0x1039,
                ..info()
            },
            Interface {
                pid: 0x1872,
                ..info()
            },
            Interface {
                release_number: 0x0100,
                ..info()
            },
            Interface {
                manufacturer: "",
                ..info()
            },
            Interface {
                product: "SteelSeries Rival 3",
                ..info()
            },
            Interface {
                interface: 2,
                ..info()
            },
            Interface {
                usage_page: 0xff00,
                ..info()
            },
            Interface { usage: 0, ..info() },
        ] {
            assert!(!eligible(&other));
            assert!(!accepts(&other, &reports));
        }
        assert!(!accepts(&Interface { usage: 2, ..info() }, &reports));
        assert!(!accepts(
            &Interface {
                output_bytes: 64,
                ..info()
            },
            &reports
        ));
    }

    #[test]
    fn reject_missing_extra_numbered_or_resized_reports() {
        for index in 0..3 {
            for alteration in 0..4 {
                let mut reports = shape();
                let map = match index {
                    0 => &mut reports.input,
                    1 => &mut reports.output,
                    _ => &mut reports.feature,
                };
                let length = map[&0];
                match alteration {
                    0 => map.clear(),
                    1 => {
                        map.insert(1, length);
                    }
                    2 => {
                        map.insert(0, length - 1);
                    }
                    _ => {
                        map.remove(&0);
                        map.insert(1, length);
                    }
                }
                assert!(!accepts(&info(), &reports));
            }
        }
    }

    #[test]
    fn static_masks_address_only_one_positional_rgb_triplet() {
        assert_eq!(SPACING_MS, 50);
        for (port, prefix) in [
            (0, &[0, 0x21, 1, 0x81, 0x23, 0xf6][..]),
            (1, &[0, 0x21, 2, 0, 0, 0, 0x81, 0x23, 0xf6]),
            (2, &[0, 0x21, 4, 0, 0, 0, 0, 0, 0, 0x81, 0x23, 0xf6]),
        ] {
            let mut expected = [0; 65];
            expected[..prefix.len()].copy_from_slice(prefix);
            assert_eq!(
                packet(0x1870, port, &[[0x81, 0x23, 0xf6]]).unwrap(),
                expected
            );
        }
        for pid in [0x1824, 0x182e, 0x184c, 0x1872] {
            assert!(packet(pid, 0, &[[1; 3]]).is_none());
            assert_eq!(name(pid), None);
        }
        assert!(packet(ID.1, 0, &[]).is_none());
        assert!(packet(ID.1, 0, &[[1; 3]; 2]).is_none());
        for port in PORTS..=u8::MAX {
            assert!(packet(ID.1, port, &[[0; 3]]).is_none());
        }
    }

    #[test]
    fn require_one_exact_unnumbered_color_ack() {
        let mut reply = [0; 65];
        reply[0] = 0x21;
        assert!(ack(&reply[..64]));
        assert!(!ack(&reply));
        for n in 0..64 {
            assert!(!ack(&reply[..n]));
            let mut changed = reply;
            changed[n] ^= 1;
            assert!(!ack(&changed[..64]));
        }
    }
}
