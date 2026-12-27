//! Toughpower i1650W. Only the exact TTI model can enter a read loop.
//! The complete command vocabulary is three literal read requests. No
//! serial-number request, configuration, lighting, power or fan controls.
//! Published descriptor and telemetry sources are in docs/USB_EXPANSION.md.

use super::{Interface, Reading, Result, descriptor::Reports, transport::Link};

pub(super) const ID: (u16, u16) = (0x264a, 0x2329);
const MODEL: &[u8] = b"TTI-2000DH3FCP-3\0";
const REJECTED: &str = "The PSU did not return a matching i1650W status. Monitoring stopped.";

pub(super) fn eligible(info: &Interface<'_>) -> bool {
    (info.vid, info.pid) == ID
        && info.interface == 0
        && info.manufacturer == "TT"
        && info.product == "TTI"
        && (info.usage_page, info.usage) == (0xff00, 1)
        && info.output_bytes == 65
}

pub(super) fn accepts(info: &Interface<'_>, reports: &Reports) -> bool {
    eligible(info)
        && reports.collection == (0xff00, 1)
        && reports.only_output(0, 65)
        && reports.feature.is_empty()
        && reports.input.len() == 1
        && reports.input.get(&0) == Some(&64)
}

#[derive(Clone, Copy)]
enum Request {
    Model,
    Temperature,
    Rpm,
}

impl Request {
    fn exchange(self, link: &mut impl Link) -> Result<Vec<u8>> {
        let header = match self {
            Self::Model => [0xfe, 0x31],
            Self::Temperature => [0x31, 0x3a],
            Self::Rpm => [0x31, 0x3b],
        };
        let mut query = [0; 65];
        query[1..3].copy_from_slice(&header);
        link.drain()?;
        link.send(&query)?;
        let reply = link.read(250)?;
        if reply.len() != 64 || !reply.starts_with(&header) {
            return Err(REJECTED);
        }
        Ok(reply)
    }
}

pub(super) fn confirm(link: &mut impl Link) -> Result<()> {
    let reply = Request::Model.exchange(link)?;
    if !reply[2..].starts_with(MODEL) {
        return Err(REJECTED);
    }
    Ok(())
}

fn linear11(reply: &[u8], rpm: bool) -> f32 {
    let raw = i16::from_le_bytes([reply[2], reply[3]]);
    let exponent = raw >> 11;
    // The verified i1650W uses all eleven unsigned bits for fan speed.
    let mantissa = if rpm { raw & 0x7ff } else { (raw << 5) >> 5 };
    f32::from(mantissa) * 2f32.powi(i32::from(exponent))
}

pub(super) fn sample(link: &mut impl Link) -> Result<Vec<Reading>> {
    let temperature = linear11(&Request::Temperature.exchange(link)?, false);
    if !(-40.0..=150.).contains(&temperature) {
        return Err(REJECTED);
    }
    let rpm = linear11(&Request::Rpm.exchange(link)?, true);
    if !(0.0..=20000.).contains(&rpm) {
        return Err(REJECTED);
    }
    Ok(vec![
        Reading {
            label: "PSU",
            unit: "°C",
            value: temperature,
        },
        Reading {
            label: "Fan",
            unit: "rpm",
            value: rpm,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::super::transport::tests::Fake;
    use super::*;
    const DESCRIPTOR: &[u8] = &[
        6, 0, 255, 9, 1, 161, 1, 25, 1, 41, 64, 21, 0, 38, 255, 0, 117, 8, 149, 64, 129, 0, 25, 1,
        41, 64, 21, 0, 38, 255, 0, 117, 8, 149, 64, 145, 0, 192,
    ];

    #[test]
    fn published_tti_layout_has_no_feature_or_extra_reports() {
        let info = Interface {
            vid: ID.0,
            pid: ID.1,
            manufacturer: "TT",
            product: "TTI",
            release_number: 0,
            interface: 0,
            usage_page: 0xff00,
            usage: 1,
            output_bytes: 65,
        };
        let mut r = Reports::parse(DESCRIPTOR).unwrap();
        assert!(accepts(&info, &r));
        assert!(!accepts(
            &Interface {
                product: "DPS-A PSU",
                ..info
            },
            &r
        ));
        assert!(!accepts(
            &Interface {
                pid: 0x232c,
                ..info
            },
            &r
        ));
        assert!(!accepts(
            &Interface {
                interface: 1,
                ..info
            },
            &r
        ));
        assert!(!accepts(
            &Interface {
                manufacturer: "",
                ..info
            },
            &r
        ));
        r.feature.insert(0, 65);
        assert!(!accepts(&info, &r));
        r.feature.clear();
        r.input.insert(2, 64);
        assert!(!accepts(&info, &r));
    }

    fn padded(prefix: &[u8]) -> [u8; 64] {
        let mut data = [0; 64];
        data[..prefix.len()].copy_from_slice(prefix);
        data
    }

    #[test]
    fn reads_only_the_model_and_two_metrics_and_obeys_their_distinct_encodings() {
        let mut fake = Fake::with(&[
            &[],
            &padded(b"\xfe\x31TTI-2000DH3FCP-3\0"),
            &[],
            &padded(&[0x31, 0x3a, 0x27, 0]),
            &[],
            &padded(&[0x31, 0x3b, 0xf5, 8]),
        ]);
        confirm(&mut fake).unwrap();
        let data = sample(&mut fake).unwrap();
        assert_eq!((data[0].value, data[1].value), (39., 490.));
        assert_eq!(fake.tx.len(), 3);
        for (packet, head) in
            fake.tx
                .iter()
                .zip([[0, 0xfe, 0x31], [0, 0x31, 0x3a], [0, 0x31, 0x3b]])
        {
            assert_eq!(packet.len(), 65);
            assert!(packet.starts_with(&head));
            assert!(packet[3..].iter().all(|n| *n == 0));
        }
        assert!(fake.features.is_empty());
        // Negative exponent with signed temperature, plus high fan RPM.
        assert_eq!(linear11(&[0, 0, 0xfb, 0xff], false), -2.5);
        assert_eq!(linear11(&[0, 0, 0xb0, 0x0c], true), 2400.);
    }

    #[test]
    fn unrelated_stale_or_partial_frames_never_become_readings() {
        for prefix in [
            b"\xfe\x31TTI-2000DH3FCP-2".as_slice(),
            b"\xfe\x31TTI-2000DH3FCP-31",
            b"\x31\x3fTTI-2000DH3FCP-3",
        ] {
            let mut fake = Fake::with(&[&[], &padded(prefix)]);
            assert!(confirm(&mut fake).is_err());
            assert_eq!(fake.tx.len(), 1);
        }
        for response in [
            &padded(&[0x31, 0x3b, 0xf5, 8])[..],
            &[0x31, 0x3a, 0x27, 0],
            &padded(&[0x31, 0x3a, 0xff, 0x7f])[..],
        ] {
            let mut fake = Fake::with(&[&[], response]);
            assert!(sample(&mut fake).is_err());
            assert_eq!(fake.tx.len(), 1);
        }
        let mut fake = Fake::with(&[&padded(&[0x31, 0x3a, 0x27, 0])]);
        assert!(sample(&mut fake).is_err());
    }
}
