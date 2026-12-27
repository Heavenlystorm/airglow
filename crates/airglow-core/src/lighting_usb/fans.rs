//! RPM display only. Neither route is a fan actuator. The ARCTIC emits a
//! periodic interrupt report. The Razer requires a feature *query*, so its
//! endpoint must be idle and the user must explicitly request monitoring.

use super::{Interface, Reading, descriptor::Reports};

pub(super) const ARCTIC: (u16, u16) = (0x3904, 0xf001);
pub(super) const RAZER: (u16, u16) = (0x1532, 0x0f3c);
pub(super) const CHANNELS: [&str; 10] = [
    "Fan 1", "Fan 2", "Fan 3", "Fan 4", "Fan 5", "Fan 6", "Fan 7", "Fan 8", "Fan 9", "Fan 10",
];

fn rpm(port: u8, value: u16) -> Reading {
    Reading {
        label: CHANNELS[usize::from(port)],
        value: f32::from(value),
        unit: "rpm",
    }
}

pub(super) fn arctic(report: &[u8]) -> Option<Vec<Reading>> {
    // Includes report ID, then ten 0–100 duty values, ten LE tachometers and a
    // reserved byte. Ignore ACK 02; no PWM, subscription, or GET_REPORT.
    if report.len() != 32 || report[0] != 1 || report[1..11].iter().any(|&v| v > 100) {
        return None;
    }
    let mut readings = Vec::with_capacity(CHANNELS.len());
    for (i, pair) in report[11..31].as_chunks::<2>().0.iter().enumerate() {
        let value = u16::from_le_bytes([pair[0], pair[1]]);
        if value != u16::MAX {
            readings.push(rpm(i as u8, value));
        }
    }
    Some(readings)
}

pub(super) const RAZER_REPORT: usize = 91;

pub(super) fn razer_interface(info: &Interface<'_>, reports: &Reports) -> bool {
    (info.vid, info.pid) == RAZER
        && info.interface == 0 // 1 is the keyboard interface
        && info.manufacturer == "Razer"
        && info.product == "Razer PWM PC Fan Controller"
        && info.release_number == 0x0200
        && info.usage_page >= 0xff00
        && reports.feature.len() == 1
        && reports.feature.get(&0) == Some(&RAZER_REPORT)
}

fn check_byte(bytes: &[u8]) -> u8 {
    bytes[3..89].iter().fold(0, |sum, next| sum ^ next)
}

/// Only the status request for a single tachometer. There is deliberately no
/// generic command parameter and no write for mode, PWM or fan configuration.
pub(super) fn query(port: u8, sequence: u8) -> Option<[u8; RAZER_REPORT]> {
    if port >= 8 || sequence >= 32 {
        return None;
    }
    let mut bytes = [0; RAZER_REPORT];
    bytes[2] = sequence;
    bytes[6..11].copy_from_slice(&[6, 0x0d, 0x81, 1, 5 + port]);
    bytes[89] = check_byte(&bytes);
    Some(bytes)
}

#[derive(Debug, PartialEq)]
pub(super) enum Response {
    Busy,
    New(Reading),
}

pub(super) fn response(port: u8, sequence: u8, data: &[u8]) -> Option<Response> {
    let request = query(port, sequence)?;
    if data.len() != RAZER_REPORT || data[0] != 0 || data[89] != check_byte(data) {
        return None;
    }
    // A previous response may still be visible while the next one is
    // prepared. Never attribute it to another port or keep retrying forever.
    if data[1] == 1 || data[2] != sequence {
        return Some(Response::Busy);
    }
    if data[1] != 2 || data[3..11] != request[3..11] {
        return None;
    }
    let value = u32::from_be_bytes(data[11..15].try_into().ok()?);
    let value = u16::try_from(value).ok()?;
    (value != u16::MAX).then(|| Response::New(rpm(port, value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_little_endian_tachometers_no_acks_or_short_frames() {
        let mut data = [0u8; 32];
        data[0] = 1;
        data[1..11].fill(42);
        data[11..13].copy_from_slice(&1250u16.to_le_bytes());
        data[29..31].copy_from_slice(&3100u16.to_le_bytes());
        let readings = arctic(&data).unwrap();
        assert_eq!(readings.len(), 10);
        assert_eq!(readings[0], rpm(0, 1250));
        assert_eq!(readings[5], rpm(5, 0));
        assert_eq!(readings[9], rpm(9, 3100));
        data[15..17].fill(255);
        assert_eq!(arctic(&data).unwrap().len(), 9);
        assert!(arctic(&data[..31]).is_none());
        assert!(arctic(&[2, 1]).is_none());
        data[1] = 101;
        assert!(arctic(&data).is_none());
        data[1] = 10;
        data[0] = 2;
        assert!(arctic(&data).is_none());
    }

    #[test]
    fn only_a_checked_rpm_query_for_the_requested_channel() {
        for sequence in 0..32 {
            for port in 0..8 {
                let mut data = query(port, sequence).unwrap();
                assert_eq!(
                    &data[..11],
                    &[0, 0, sequence, 0, 0, 0, 6, 13, 129, 1, port + 5]
                );
                assert!(data[11..89].iter().all(|v| *v == 0));
                assert_eq!(data[89], 0x8b ^ (port + 5));
                data[1] = 2;
                data[11..15].copy_from_slice(&1350u32.to_be_bytes());
                data[89] = check_byte(&data);
                assert_eq!(
                    response(port, sequence, &data),
                    Some(Response::New(rpm(port, 1350)))
                );
                assert_eq!(response(port, sequence ^ 1, &data), Some(Response::Busy));
                assert!(response(port ^ 1, sequence, &data).is_none());
                assert!(response(port, sequence, &data[..90]).is_none());
                data[11] = 1;
                assert!(response(port, sequence, &data).is_none());
                data[89] = check_byte(&data);
                assert!(response(port, sequence, &data).is_none());
            }
        }
        assert!(query(8, 1).is_none());
        assert!(query(0, 32).is_none());
    }
}
