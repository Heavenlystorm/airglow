//! Fixed color on the N7 Z790's four proprietary NZXT RGB headers.
//! See docs/USB_NZXT.md for descriptor provenance and the limits of the evidence.
use super::Interface;

const N7_Z790: u16 = 0x201d;
const REPORT_BYTES: usize = 64;
pub(super) const PORTS: u8 = 4;

/// Read the version, then the lighting accessory layout. Neither request
/// configures the controller. Use only after the descriptor passes.
pub(super) const PREFLIGHT: [[u8; REPORT_BYTES]; 2] = {
    let mut reports = [[0; REPORT_BYTES]; 2];
    reports[0][0] = 0x10;
    reports[0][1] = 0x01;
    reports[1][0] = 0x20;
    reports[1][1] = 0x03;
    reports
};

/// Require a fresh reply to each step on the same handle. Ignore device IDs
/// and accessory names. Never infer the count from the last populated port.
pub(super) fn verified(step: usize, reply: &[u8]) -> bool {
    if reply.len() != REPORT_BYTES {
        return false;
    }
    match step {
        0 => reply.starts_with(&[0x11, 0x01]) && reply[17..20] == [1, 1, 0],
        1 => reply.starts_with(&[0x21, 0x03]) && reply[14] == PORTS,
        _ => false,
    }
}

/// Labels also cover two unverified candidates for the read-only device list.
/// Only `accepts` authorizes an interface for the lighting path.
pub(super) fn name(pid: u16) -> Option<&'static str> {
    match pid {
        0x200c => Some("NZXT N7 Z590 (unverified)"),
        0x2016 => Some("NZXT N7 Z690 (unverified)"),
        N7_Z790 => Some("NZXT N7 Z790"),
        _ => None,
    }
}

pub(super) fn accepts(info: &Interface<'_>) -> bool {
    info.vid == 0x1e71
        && info.pid == N7_Z790
        && info.release_number == 0x0101
        && info.manufacturer == "NZXT, Inc."
        && info.product == "NZXT Motherboard"
        && info.interface == 0
        && info.usage_page == 0xff00
        && info.usage == 1
        && info.output_bytes == REPORT_BYTES
}

/// One numbered HID Output report, after interface and report-ID validation.
/// A single channel bit identifies NZXT_RGB1..4. No broadcast or generic ARGB.
pub(super) fn packet(pid: u16, port: u8, colors: &[[u8; 3]]) -> Option<Vec<u8>> {
    let &[[red, green, blue]] = colors else {
        return None;
    };
    if pid != N7_Z790 || port >= PORTS {
        return None;
    }

    let channel = 1u8 << port;
    let mut report = vec![0; REPORT_BYTES];
    // 0x2a is the report ID. Mode zero and 32 00 select the fixed preset.
    report[..7].copy_from_slice(&[0x2a, 0x04, channel, channel, 0, 0x32, 0]);
    report[7..10].copy_from_slice(&[green, red, blue]);
    // The fixed preset always uses one color and the literal 08, even on a
    // longer chain. All other slots and the last four bytes stay zero.
    report[55..60].copy_from_slice(&[0, 1, 0, 8, 3]);
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn board() -> Interface<'static> {
        Interface {
            vid: 0x1e71,
            pid: 0x201d,
            release_number: 0x0101,
            manufacturer: "NZXT, Inc.",
            product: "NZXT Motherboard",
            usage_page: 0xff00,
            usage: 1,
            interface: 0,
            output_bytes: 64,
        }
    }

    #[test]
    fn queries_must_match_exact_firmware_and_channel_count() {
        for (request, header) in PREFLIGHT.iter().zip([[0x10, 1], [0x20, 3]]) {
            assert_eq!(request.len(), 64);
            assert_eq!(request[..2], header);
            assert!(request[2..].iter().all(|&b| b == 0));
        }
        // Synthetic responses. The observed four occupied NZXT headers are
        // represented independently of the count required by our guard.
        let mut firmware = [0; 64];
        firmware[..2].copy_from_slice(&[0x11, 1]);
        firmware[17..20].copy_from_slice(&[1, 1, 0]);
        let mut topology = [0; 64];
        topology[..2].copy_from_slice(&[0x21, 3]);
        topology[14] = 4;
        topology[15] = 0x13;
        topology[21] = 0x15;
        topology[27] = 0x15;
        topology[33] = 0x15;
        for (step, mut response) in [firmware, topology].into_iter().enumerate() {
            assert!(verified(step, &response));
            assert!(!verified(1 - step, &response));
            assert!(!verified(2, &response));
            assert!(!verified(step, &response[..63]));
            assert!(!verified(step, &[response.as_slice(), &[0]].concat()));
            response[1] ^= 1;
            assert!(!verified(step, &response));
        }
        for index in 17..20 {
            let mut other = firmware;
            other[index] += 1;
            assert!(!verified(0, &other));
        }
        for count in [0, 2, 3, 5, 6, 255] {
            topology[14] = count;
            assert!(!verified(1, &topology));
        }
    }

    #[test]
    fn exact_board_identity_and_revision_only() {
        assert_eq!(name(0x201d), Some("NZXT N7 Z790"));
        assert!(accepts(&board()));
        for other in [
            Interface {
                vid: 0x1e70,
                ..board()
            },
            Interface {
                release_number: 0x0100,
                ..board()
            },
            Interface {
                release_number: 0x0102,
                ..board()
            },
            Interface {
                manufacturer: "",
                ..board()
            },
            Interface {
                manufacturer: "NZXT",
                ..board()
            },
            Interface {
                product: "NZXT Motherboard Bootloader",
                ..board()
            },
            Interface {
                product: "NZXT RGB & Fan Controller",
                ..board()
            },
            Interface {
                interface: -1,
                ..board()
            },
            Interface {
                interface: 1,
                ..board()
            },
            Interface {
                usage_page: 0xff01,
                ..board()
            },
            Interface {
                usage: 2,
                ..board()
            },
            Interface {
                output_bytes: 63,
                ..board()
            },
            Interface {
                output_bytes: 65,
                ..board()
            },
        ] {
            assert!(!accepts(&other));
        }
    }

    #[test]
    fn unsupported_boards_and_related_controllers_stay_unclaimed() {
        assert_eq!(name(0x200c), Some("NZXT N7 Z590 (unverified)"));
        assert_eq!(name(0x2016), Some("NZXT N7 Z690 (unverified)"));
        assert_eq!(name(0x2012), None);
        for pid in [
            0x2005, 0x200b, 0x200c, 0x2012, 0x2016, 0x2017, 0x201b, 0x2021, 0x2022,
        ] {
            assert!(!accepts(&Interface { pid, ..board() }));
            assert_eq!(packet(pid, 0, &[[1, 2, 3]]), None);
        }
    }

    #[test]
    fn one_fixed_grb_color_addresses_only_the_chosen_nzxt_header() {
        // Expected bytes from the documented static format, including the
        // numbered HID output ID, unused color slots and transport padding.
        for (port, bit) in [(0, 1), (1, 2), (2, 4), (3, 8)] {
            let bytes = packet(0x201d, port, &[[0x7d, 0x24, 0xee]]).unwrap();
            assert_eq!(bytes.len(), 64);
            assert_eq!(
                &bytes[..10],
                &[0x2a, 4, bit, bit, 0, 0x32, 0, 0x24, 0x7d, 0xee]
            );
            assert_eq!(&bytes[10..55], &[0; 45]);
            assert_eq!(&bytes[55..], &[0, 1, 0, 8, 3, 0, 0, 0, 0]);
        }
    }

    #[test]
    fn fixed_black_and_white_use_the_same_preset() {
        for value in [0, 255] {
            let bytes = packet(0x201d, 3, &[[value; 3]]).unwrap();
            assert_eq!(&bytes[..7], &[0x2a, 4, 8, 8, 0, 0x32, 0]);
            assert_eq!(&bytes[7..10], &[value; 3]);
            assert_eq!(bytes[56], 1);
        }
    }

    #[test]
    fn no_broadcast_empty_frame_or_pixel_stream() {
        assert!(packet(0x201d, 0, &[]).is_none());
        assert!(packet(0x201d, 0, &[[1, 2, 3]; 2]).is_none());
        assert!(packet(0x201d, 0, &[[1, 2, 3]; 40]).is_none());
        for port in 4..=u8::MAX {
            assert!(packet(0x201d, port, &[[1, 2, 3]]).is_none());
        }
    }
}
