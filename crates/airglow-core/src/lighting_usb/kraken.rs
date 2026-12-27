//! Status only for the Kraken Z and 2023 families and the Plus V2.
//!
//! The transport checks ownership, input and output report IDs and sizes.
//! Interface 0 is a separate vendor interface and has no role here.
//! See docs/USB_NZXT.md for descriptor sources and variant boundaries.

use super::{Interface, Reading};

const Z3: u16 = 0x3008;
const ELITE: u16 = 0x300c;
const BASE: u16 = 0x300e;
const PLUS: u16 = 0x3014;

pub(super) fn name(pid: u16) -> Option<&'static str> {
    match pid {
        Z3 => Some("NZXT Kraken Z3"),
        ELITE => Some("NZXT Kraken Elite (2023)"),
        BASE => Some("NZXT Kraken Base (2023)"),
        PLUS => Some("NZXT Kraken Plus V2"),
        _ => None,
    }
}

/// Exact hwmon names published by nzxt-kraken3 for these USB IDs. The caller
/// must also check the device's HID location and the USB vendor.
pub(super) fn hwmon_name(pid: u16) -> Option<&'static str> {
    match pid {
        Z3 => Some("z53"),
        ELITE => Some("kraken2023elite"),
        BASE => Some("kraken2023"),
        _ => None,
    }
}

/// Both numbered status reports include their report ID in these sizes.
pub(super) fn input_len(pid: u16) -> Option<usize> {
    match pid {
        Z3 | ELITE | BASE => Some(64),
        PLUS => Some(512),
        _ => None,
    }
}

pub(super) fn accepts(info: &Interface<'_>) -> bool {
    if info.vid != 0x1e71
        || info.interface != 1
        || (info.usage_page, info.usage) != (0xff00, 1)
        || input_len(info.pid) != Some(info.output_bytes)
    {
        return false;
    }

    // The comma in the manufacturer descriptor varies by model. Both the
    // product and bcdDevice must match the specific USB identity.
    matches!(
        (
            info.pid,
            info.release_number,
            info.manufacturer,
            info.product
        ),
        (Z3, 0x0500 | 0x050b, "NZXT Inc.", "NZXT KrakenZ Device")
            | (
                ELITE,
                0x0102 | 0x0200 | 0x0201,
                "NZXT, Inc.",
                "NZXT Kraken Elite"
            )
            | (BASE, 0x0100 | 0x0200, "NZXT Inc.", "NZXT Kraken Base")
            | (PLUS, 0x0100, "NZXT, Inc.", "NZXT Kraken Plus V2")
    )
}

/// One request for the current readings. Changes no settings or intervals.
/// The Plus V2 uses 512-byte reports for this pair despite also advertising
/// shorter reports for other functions.
pub(super) fn query(pid: u16) -> Option<Vec<u8>> {
    let mut request = vec![0; input_len(pid)?];
    request[..2].copy_from_slice(&[0x74, 0x01]);
    Some(request)
}

pub(super) fn readings(pid: u16, report: &[u8]) -> Option<Vec<Reading>> {
    // An ACK (ff 01) can arrive ahead of a requested sample and has plausible
    // looking temperature bytes. Periodic 75 02 messages are also unsolicited.
    if report.len() != input_len(pid)? || !report.starts_with(&[0x75, 0x01]) {
        return None;
    }

    // Ignore device identifiers, duty values and every unrelated field.
    let tenths = report[16];
    let coolant = u16::from(report[15]) * 10 + u16::from(tenths);
    let pump = u16::from_le_bytes([report[17], report[18]]);
    let fan = u16::from_le_bytes([report[23], report[24]]);
    // Reject malformed decimals and the ff ff device-fault marker. An
    // otherwise empty reply must not manufacture three zero readings.
    if tenths > 9 || coolant > 1000 || (coolant == 0 && pump == 0 && fan == 0) {
        return None;
    }

    let mut result = vec![Reading {
        label: "Coolant",
        value: f32::from(coolant) / 10.0,
        unit: "°C",
    }];
    for (label, speed) in [("Pump", pump), ("Fan", fan)] {
        if speed != u16::MAX {
            result.push(Reading {
                label,
                value: f32::from(speed),
                unit: "rpm",
            });
        }
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn interface(pid: u16) -> Interface<'static> {
        let (release_number, manufacturer, product, output_bytes) = match pid {
            0x3008 => (0x050b, "NZXT Inc.", "NZXT KrakenZ Device", 64),
            0x300c => (0x0201, "NZXT, Inc.", "NZXT Kraken Elite", 64),
            0x300e => (0x0200, "NZXT Inc.", "NZXT Kraken Base", 64),
            0x3014 => (0x0100, "NZXT, Inc.", "NZXT Kraken Plus V2", 512),
            _ => panic!("missing descriptor fixture"),
        };
        Interface {
            vid: 0x1e71,
            pid,
            release_number,
            manufacturer,
            product,
            interface: 1,
            usage_page: 0xff00,
            usage: 1,
            output_bytes,
        }
    }

    fn result(pid: u16, report: &[u8]) -> Vec<(&'static str, f32, &'static str)> {
        readings(pid, report)
            .unwrap()
            .into_iter()
            .map(|r| (r.label, r.value, r.unit))
            .collect()
    }

    #[test]
    fn published_kraken_base_descriptor_has_the_status_pair() {
        let descriptor = include_str!("nzxt/kraken-base-0200.hex")
            .split_ascii_whitespace()
            .map(|pair| u8::from_str_radix(pair, 16).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(descriptor.len(), 893);
        let reports = super::super::descriptor::Reports::parse(&descriptor).unwrap();
        let base = interface(0x300e);
        assert_eq!(reports.collection, (base.usage_page, base.usage));
        assert_eq!(reports.output.get(&0x74), Some(&base.output_bytes));
        assert_eq!(reports.input.get(&0x75).copied(), input_len(base.pid));
        assert!(!reports.input.contains_key(&0x74));
        assert!(!reports.output.contains_key(&0x75));
    }

    #[test]
    fn exact_hid_interfaces_and_kernel_names() {
        for (pid, label, hwmon) in [
            (0x3008, "NZXT Kraken Z3", Some("z53")),
            (0x300c, "NZXT Kraken Elite (2023)", Some("kraken2023elite")),
            (0x300e, "NZXT Kraken Base (2023)", Some("kraken2023")),
            (0x3014, "NZXT Kraken Plus V2", None),
        ] {
            assert_eq!(name(pid), Some(label));
            assert_eq!(hwmon_name(pid), hwmon);
            let info = interface(pid);
            assert!(accepts(&info));
            assert_eq!(input_len(pid), Some(info.output_bytes));
            let command = query(pid).unwrap();
            assert_eq!(command.len(), info.output_bytes);
            assert_eq!(&command[..2], &[0x74, 0x01]);
            assert!(command[2..].iter().all(|&b| b == 0));

            for other in [
                Interface {
                    interface: 0,
                    ..interface(pid)
                },
                Interface {
                    interface: -1,
                    ..interface(pid)
                },
                Interface {
                    vid: 0x1e70,
                    ..interface(pid)
                },
                Interface {
                    release_number: 0xffff,
                    ..interface(pid)
                },
                Interface {
                    usage_page: 0xff01,
                    ..interface(pid)
                },
                Interface {
                    usage: 2,
                    ..interface(pid)
                },
                Interface {
                    manufacturer: "NZXT",
                    ..interface(pid)
                },
                Interface {
                    product: "NZXT Kraken",
                    ..interface(pid)
                },
                Interface {
                    output_bytes: info.output_bytes - 1,
                    ..interface(pid)
                },
                Interface {
                    output_bytes: if pid == 0x3014 { 64 } else { 512 },
                    ..interface(pid)
                },
            ] {
                assert!(!accepts(&other));
            }
        }
        for (pid, release_number) in [
            (0x3008, 0x0500),
            (0x300c, 0x0102),
            (0x300c, 0x0200),
            (0x300e, 0x0100),
        ] {
            assert!(accepts(&Interface {
                release_number,
                ..interface(pid)
            }));
        }
        // The Elite and Base share parts of the protocol and revisions.
        assert!(!accepts(&Interface {
            pid: 0x300c,
            ..interface(0x300e)
        }));
        assert!(!accepts(&Interface {
            pid: 0x300e,
            ..interface(0x300c)
        }));
    }

    #[test]
    fn no_status_query_or_decode_for_other_products() {
        for pid in [0x2007, 0x2014, 0x201d, 0x3009, 0x3012, 0x3015] {
            assert!(name(pid).is_none());
            assert!(hwmon_name(pid).is_none());
            assert!(input_len(pid).is_none());
            assert!(query(pid).is_none());
            assert!(readings(pid, &[0; 64]).is_none());
            assert!(!accepts(&Interface {
                pid,
                ..interface(0x3008)
            }));
        }
    }

    #[test]
    fn z3_public_sample_without_any_device_identifiers() {
        // Only the measurement fields from liquidctl's Z3_SAMPLE_STATUS.
        let mut sample = [0; 64];
        sample[..2].copy_from_slice(&[0x75, 0x01]);
        sample[15..19].copy_from_slice(&[24, 3, 0x69, 3]);
        assert_eq!(
            result(0x3008, &sample),
            [
                ("Coolant", 24.3, "°C"),
                ("Pump", 873.0, "rpm"),
                ("Fan", 0.0, "rpm")
            ]
        );
    }

    #[test]
    fn only_temperature_and_tachometers_on_both_report_sizes() {
        // Synthetic non-symmetric speeds, unrelated fields deliberately noisy.
        for (pid, size) in [(0x3008, 64), (0x300c, 64), (0x300e, 64), (0x3014, 512)] {
            let mut sample = vec![0x5a; size];
            sample[..2].copy_from_slice(&[0x75, 0x01]);
            sample[15..19].copy_from_slice(&[45, 1, 0x34, 0x09]);
            sample[23..25].copy_from_slice(&[0x23, 0x04]);
            assert_eq!(
                result(pid, &sample),
                [
                    ("Coolant", 45.1, "°C"),
                    ("Pump", 2356.0, "rpm"),
                    ("Fan", 1059.0, "rpm")
                ]
            );

            sample[17..19].fill(0);
            sample[23..25].fill(0xff);
            assert_eq!(
                result(pid, &sample),
                [("Coolant", 45.1, "°C"), ("Pump", 0.0, "rpm")]
            );
            sample[17..19].fill(0xff);
            assert_eq!(result(pid, &sample), [("Coolant", 45.1, "°C")]);
        }
    }

    #[test]
    fn no_false_coolant_from_acks_other_reports_or_invalid_temperatures() {
        for (pid, size) in [(0x3008, 64), (0x3014, 512)] {
            let mut sample = vec![0; size];
            sample[..2].copy_from_slice(&[0x75, 1]);
            assert!(readings(pid, &sample).is_none());
            sample[15] = 45;
            assert!(readings(pid, &sample).is_some());
            for len in 0..size {
                assert!(readings(pid, &sample[..len]).is_none());
            }
            sample.push(0);
            assert!(readings(pid, &sample).is_none());
            sample.pop();
            for header in [[0xff, 1], [0x75, 2], [0x74, 1], [0x11, 1], [0x77, 1]] {
                sample[..2].copy_from_slice(&header);
                sample[15] = 1;
                assert!(readings(pid, &sample).is_none());
            }
            sample[..2].copy_from_slice(&[0x75, 1]);
            for bad in [[0xff, 0xff], [24, 10], [100, 1], [101, 0]] {
                sample[15..17].copy_from_slice(&bad);
                assert!(readings(pid, &sample).is_none());
            }
        }
    }
}
