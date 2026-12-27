//! SWAFAN EX LEDFanBox direct lighting. See docs/USB_THERMALTAKE.md for the
//! different levels of evidence for each PID and for the ownership rules.
use super::Interface;

pub(super) const PORTS: u8 = 5;
pub(super) const LEDS_PER_FAN: usize = 20;
pub(super) const MAX_LEDS: usize = 3 * LEDS_PER_FAN;
pub(super) const MAX_TOTAL_LEDS: usize = 6 * LEDS_PER_FAN;
pub(super) const REFRESH_MS: u64 = 2_000;

const REPORT_BYTES: usize = 193;
const DIRECT: u8 = 0x24;

pub(super) fn name(pid: u16) -> Option<&'static str> {
    // Do not claim other selectors (notably OpenRGB's 232B) by range.
    match pid {
        0x232c | 0x232d | 0x232e | 0x233a => Some("Thermaltake LEDFanBox (SWAFAN EX)"),
        _ => None,
    }
}

pub(super) fn accepts(info: &Interface<'_>) -> bool {
    info.vid == 0x264a
        && name(info.pid).is_some()
        && info.manufacturer == "TT"
        && info.product == "LEDFanBox"
        && info.release_number == 0x0100
        && info.interface == 0
        && info.usage_page == 0xff00
        && info.usage == 1
        && info.output_bytes == REPORT_BYTES
}

/// Controller-wide. Send once after consent and validation of the whole
/// configuration, before its first Direct packet. Never use as a probe.
pub(super) fn init(pid: u16) -> Option<Vec<u8>> {
    name(pid)?;
    let mut report = vec![0; REPORT_BYTES];
    report[..3].copy_from_slice(&[0, 0xfe, 0x33]);
    Some(report)
}

/// One entire selected chain, using the zero-based Airglow port. The caller
/// enforces MAX_TOTAL_LEDS over the box before attempting initialization.
pub(super) fn packet(pid: u16, port: u8, colors: &[[u8; 3]]) -> Option<Vec<u8>> {
    name(pid)?;
    if port >= PORTS
        || colors.is_empty()
        || colors.len() > MAX_LEDS
        || !colors.len().is_multiple_of(LEDS_PER_FAN)
    {
        return None;
    }
    let mut report = vec![0; REPORT_BYTES];
    report[..5].copy_from_slice(&[0, 0x32, 0x52, port + 1, DIRECT]);
    for (out, &[red, green, blue]) in report[5..].as_chunks_mut::<3>().0.iter_mut().zip(colors) {
        *out = [green, red, blue];
    }
    Some(report)
}

/// Status echoes the command only. Serialize each write/read pair on a single
/// handle. Abandon the session on any mismatch, short write or timeout.
pub(super) fn acknowledged(sent: &[u8], reply: &[u8]) -> bool {
    if sent.len() != REPORT_BYTES {
        return false;
    }
    match sent {
        [0, 0xfe, 0x33, tail @ ..] if tail.iter().all(|&b| b == 0) => {}
        [0, 0x32, 0x52, 1..=PORTS, DIRECT, ..] => {}
        _ => return false,
    }
    // HID libraries may include the leading zero report ID. Fail closed on
    // unknown status, including 0xfe observed with hardware effects.
    let data = reply.strip_prefix(&[0]).unwrap_or(reply);
    data.len() <= 64 && data.starts_with(&[sent[1], sent[2], 0xfc])
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIDS: [u16; 4] = [0x232c, 0x232d, 0x232e, 0x233a];

    fn box_info(pid: u16) -> Interface<'static> {
        Interface {
            vid: 0x264a,
            pid,
            manufacturer: "TT",
            product: "LEDFanBox",
            release_number: 0x0100,
            interface: 0,
            usage_page: 0xff00,
            usage: 1,
            output_bytes: 193,
        }
    }

    #[test]
    fn selectors_do_not_authorize_siblings_or_aliases() {
        for pid in PIDS {
            let info = || box_info(pid);
            assert!(accepts(&info()));
            for other in [
                Interface {
                    vid: 0x264b,
                    ..info()
                },
                Interface {
                    manufacturer: "",
                    ..info()
                },
                Interface {
                    manufacturer: "Thermaltake",
                    ..info()
                },
                Interface {
                    product: "LedBox",
                    ..info()
                },
                Interface {
                    product: "LEDFanBox Boot",
                    ..info()
                },
                Interface {
                    release_number: 0x0101,
                    ..info()
                },
                Interface {
                    release_number: 0,
                    ..info()
                },
                Interface {
                    interface: -1,
                    ..info()
                },
                Interface {
                    interface: 1,
                    ..info()
                },
                Interface {
                    usage_page: 1,
                    ..info()
                },
                Interface { usage: 2, ..info() },
                Interface {
                    output_bytes: 65,
                    ..info()
                },
                Interface {
                    output_bytes: 192,
                    ..info()
                },
                Interface {
                    output_bytes: 194,
                    ..info()
                },
            ] {
                assert!(!accepts(&other));
            }
        }
        for pid in [0x2199, 0x2261, 0x232b, 0x232f, 0x2339, 0x233b, 0xffff] {
            assert!(!accepts(&box_info(pid)));
            assert!(name(pid).is_none());
            assert!(init(pid).is_none());
            assert!(packet(pid, 0, &[[1, 2, 3]; 20]).is_none());
        }
    }

    #[test]
    fn each_direct_report_addresses_one_chain_and_clears_the_tail() {
        for pid in PIDS {
            let start = init(pid).unwrap();
            assert_eq!(start.len(), 193);
            assert_eq!(start[..3], [0, 0xfe, 0x33]);
            assert!(start[3..].iter().all(|&b| b == 0));
            for port in 0..5 {
                for n in [60, 40, 20] {
                    let mut colors = vec![[1, 2, 3]; n];
                    colors[n - 1] = [4, 5, 6];
                    let report = packet(pid, port, &colors).unwrap();
                    let mut expected = vec![0, 0x32, 0x52, port + 1, 0x24];
                    expected.extend([2, 1, 3].repeat(n - 1));
                    expected.extend([5, 4, 6]);
                    expected.resize(193, 0);
                    assert_eq!(report, expected);
                }
            }
        }
    }

    #[test]
    fn only_complete_swafan_ex_chains_fit() {
        for n in 0..=121 {
            assert_eq!(
                packet(0x232e, 4, &vec![[0; 3]; n]).is_some(),
                matches!(n, 20 | 40 | 60)
            );
        }
        for port in [5, u8::MAX] {
            assert!(packet(0x232c, port, &[[0; 3]; 20]).is_none());
        }
        assert_eq!(MAX_TOTAL_LEDS, 120);
        assert_eq!(REFRESH_MS, 2_000);
    }

    #[test]
    fn acknowledgements_require_the_right_command_and_success_status() {
        let start = init(0x233a).unwrap();
        let rgb = packet(0x233a, 2, &[[42; 3]; 60]).unwrap();
        let mut padded = [0; 65];
        padded[1..4].copy_from_slice(&[0x32, 0x52, 0xfc]);
        assert!(acknowledged(&start, &[0xfe, 0x33, 0xfc]));
        assert!(acknowledged(&rgb, &padded));
        assert!(acknowledged(&rgb, &padded[1..]));
        assert!(!acknowledged(&start, &padded));
        for bad in [
            &[][..],
            &[0x32, 0x52],
            &[0x32, 0x52, 0xfe],
            &[0xfe, 0x33, 0xfc],
            &[0x32, 0x51, 0xfc],
            &[0x33, 0x50, 5, 0, 1],
            &[0x33, 0x51, 1, 0xff, 60, 0x67, 5],
            &[0x01, 0x32, 0x52, 0xfc],
        ] {
            assert!(!acknowledged(&rgb, bad));
        }
        assert!(!acknowledged(&rgb, &[padded.as_slice(), &[0]].concat()));
        assert!(!acknowledged(&rgb[..5], &padded));
        let mut other = rgb;
        other[2] = 0x51;
        assert!(!acknowledged(&other, &[0x32, 0x51, 0xfc]));
    }
}
