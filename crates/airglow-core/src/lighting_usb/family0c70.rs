//! Passive Aqua Computer USB status reports. Offsets include the report ID.
//!
//! The caller verifies VID 0x0c70 and selects the HID input collection. There
//! are deliberately no feature requests, output packets or pump commands here.
//! See docs/USB_0C70.md for source layouts and sample provenance.

use super::Reading;

const D5_NEXT: u16 = 0xf00e;
const FARBWERK_NANO: u16 = 0xf00f;
const FARBWERK_360: u16 = 0xf010;
const HIGH_FLOW_NEXT: u16 = 0xf012;

pub(super) fn name(pid: u16) -> Option<&'static str> {
    Some(match pid {
        D5_NEXT => "Aqua Computer D5 NEXT",
        FARBWERK_NANO => "Aqua Computer farbwerk nano",
        FARBWERK_360 => "Aqua Computer farbwerk 360",
        HIGH_FLOW_NEXT => "Aqua Computer high flow NEXT",
        _ => return None,
    })
}

/// HID input report 0x01 including its ID. The nano has no verified layout.
pub(super) fn input_len(pid: u16) -> Option<usize> {
    match pid {
        D5_NEXT => Some(158),
        FARBWERK_360 => Some(182),
        HIGH_FLOW_NEXT => Some(164),
        _ => None,
    }
}

/// A valid report can contain no connected probes. Preserve that distinction
/// so the caller can clear previously displayed readings after a disconnect.
pub(super) fn readings(pid: u16, report: &[u8]) -> Option<Vec<Reading>> {
    if report.len() != input_len(pid)? || report[0] != 0x01 {
        return None;
    }
    // All offsets below are fixed within the exact input length for each PID.
    let word = |at: usize| u16::from_be_bytes([report[at], report[at + 1]]);
    // Reject blank/erased packets without collecting the adjacent serial number.
    if matches!(word(0x0d), 0 | 0xffff) {
        return None;
    }

    let mut values = Vec::with_capacity(5);
    let mut add = |label, value, unit| values.push(Reading { label, value, unit });
    let temperature = |raw| {
        // Signed hundredths. 0x7fff is the disconnected-probe sentinel.
        (raw != 0x7fffu16).then_some((raw as i16) as f32 / 100.0)
    };
    match pid {
        D5_NEXT => {
            if let Some(value) = temperature(word(0x57)) {
                add("Coolant", value, "°C");
            }
            // The fan precedes the pump on the wire. A stopped output reads 0.
            for (at, label) in [(0x74, "Pump"), (0x67, "Fan")] {
                let rpm = word(at);
                if !matches!(rpm, 0x7fff | 0xffff) {
                    add(label, f32::from(rpm), "rpm");
                }
            }
        }
        FARBWERK_360 => {
            // Software values at 0x3a and above can be stale or host-generated.
            for (at, label) in [
                (0x32, "Sensor 1"),
                (0x34, "Sensor 2"),
                (0x36, "Sensor 3"),
                (0x38, "Sensor 4"),
            ] {
                if let Some(value) = temperature(word(at)) {
                    add(label, value, "°C");
                }
            }
        }
        HIGH_FLOW_NEXT => {
            // Linux exposes these as fan1..3, but none is a tachometer.
            let flow = word(0x51);
            if !matches!(flow, 0x7fff | 0xffff) {
                add("Flow", f32::from(flow) / 10.0, "L/h");
            }
            for (at, label) in [(0x55, "Coolant"), (0x57, "External")] {
                if let Some(value) = temperature(word(at)) {
                    add(label, value, "°C");
                }
            }
            let quality = word(0x59);
            if quality <= 10_000 {
                add("Water quality", f32::from(quality) / 100.0, "%");
            }
            let conductivity = word(0x5f);
            // The manufacturer's measuring range is 2–200 µS/cm.
            if (20..=2000).contains(&conductivity) {
                add("Conductivity", f32::from(conductivity) / 10.0, "µS/cm");
            }
        }
        _ => return None,
    }
    Some(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(len: usize, firmware: u16) -> Vec<u8> {
        let mut bytes = vec![0; len];
        bytes[0] = 1;
        bytes[13..15].copy_from_slice(&firmware.to_be_bytes());
        bytes
    }

    fn result(pid: u16, report: &[u8]) -> Vec<(&'static str, f32, &'static str)> {
        readings(pid, report)
            .expect("valid status")
            .into_iter()
            .map(|r| (r.label, r.value, r.unit))
            .collect()
    }

    #[test]
    fn exact_models_and_lengths_do_not_imply_nano_io() {
        for (pid, model, size) in [
            (0xf00e, "Aqua Computer D5 NEXT", Some(158)),
            (0xf00f, "Aqua Computer farbwerk nano", None),
            (0xf010, "Aqua Computer farbwerk 360", Some(182)),
            (0xf012, "Aqua Computer high flow NEXT", Some(164)),
        ] {
            assert_eq!(name(pid), Some(model));
            assert_eq!(input_len(pid), size);
        }
        // Original (non-360) farbwerk and OCTO are distinct devices.
        for pid in [0xf00a, 0xf011, 0xffff] {
            assert_eq!(name(pid), None);
            assert_eq!(input_len(pid), None);
        }
        for pid in [0xf00a, 0xf00f, 0xf011, 0xffff] {
            assert!(readings(pid, &status(182, 1022)).is_none());
        }
    }

    #[test]
    fn wrong_id_truncation_padding_and_erased_status_fail_closed() {
        for (pid, len) in [(0xf00e, 158), (0xf010, 182), (0xf012, 164)] {
            let mut good = status(len, 1023);
            for end in 0..len {
                assert!(readings(pid, &good[..end]).is_none());
            }
            for other in [0xf00e, 0xf010, 0xf012] {
                if pid != other {
                    assert!(readings(other, &good).is_none());
                }
            }
            for fw in [0, u16::MAX] {
                assert!(readings(pid, &status(len, fw)).is_none());
            }
            for id in [0, 2, 3, 4, 8, 12, 255] {
                good[0] = id;
                assert!(readings(pid, &good).is_none());
            }
            good[0] = 1;
            good.push(0);
            assert!(readings(pid, &good).is_none());
        }
    }

    #[test]
    fn d5_pump_and_fan_are_distinct_and_zero_is_a_reading() {
        // Selected facts from liquidctl's published D5 fixture, no serial.
        let mut b = status(158, 1023);
        b[0x57..0x59].copy_from_slice(&[0x09, 0xd2]);
        b[0x67..0x69].copy_from_slice(&[0x01, 0x6d]);
        b[0x74..0x76].copy_from_slice(&[0x07, 0xb8]);
        assert_eq!(
            result(0xf00e, &b),
            [
                ("Coolant", 25.14, "°C"),
                ("Pump", 1976.0, "rpm"),
                ("Fan", 365.0, "rpm"),
            ]
        );
        b[0x57..0x59].copy_from_slice(&[0x7f, 0xff]);
        b[0x67..0x69].fill(0);
        b[0x74..0x76].fill(0);
        assert_eq!(
            result(0xf00e, &b),
            [("Pump", 0.0, "rpm"), ("Fan", 0.0, "rpm")]
        );
    }

    #[test]
    fn farbwerk_reads_four_physical_probes_and_clears_missing_ones() {
        let mut b = status(182, 1022);
        // Probe values from liquidctl's farbwerk 360 fixture. A fifth,
        // host-fed value (52 °C) immediately follows the four physical ones.
        b[0x32..0x3c].copy_from_slice(&[10, 60, 10, 71, 10, 111, 9, 248, 20, 80]);
        assert_eq!(
            result(0xf010, &b),
            [
                ("Sensor 1", 26.2, "°C"),
                ("Sensor 2", 26.31, "°C"),
                ("Sensor 3", 26.71, "°C"),
                ("Sensor 4", 25.52, "°C"),
            ]
        );
        for pair in b[0x32..0x3a].as_chunks_mut::<2>().0 {
            pair.copy_from_slice(&[0x7f, 0xff]);
        }
        assert!(result(0xf010, &b).is_empty());
        b[0x36..0x38].copy_from_slice(&(-125i16).to_be_bytes());
        assert_eq!(result(0xf010, &b), [("Sensor 3", -1.25, "°C")]);
    }

    #[test]
    fn high_flow_uses_physical_units_and_omits_disconnected_probe() {
        // aqdctl capture 85, first sample, checked against accompanying hwmon.
        let mut b = status(164, 1017);
        b[0x51..0x5b].copy_from_slice(&[8, 17, 8, 17, 10, 56, 127, 255, 33, 235]);
        b[0x5f..0x61].copy_from_slice(&[0, 177]);
        assert_eq!(
            result(0xf012, &b),
            [
                ("Flow", 206.5, "L/h"),
                ("Coolant", 26.16, "°C"),
                ("Water quality", 86.83, "%"),
                ("Conductivity", 17.7, "µS/cm"),
            ]
        );
        b[0x51..0x53].fill(0);
        b[0x57..0x59].copy_from_slice(&[0x08, 0xfc]);
        b[0x59..0x5b].copy_from_slice(&10_001u16.to_be_bytes());
        b[0x5f..0x61].copy_from_slice(&2001u16.to_be_bytes());
        assert_eq!(
            result(0xf012, &b),
            [
                ("Flow", 0.0, "L/h"),
                ("Coolant", 26.16, "°C"),
                ("External", 23.0, "°C"),
            ]
        );
    }
}
