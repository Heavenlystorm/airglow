//! Creative Sound BlasterX Katana. The switch is stored on the device.
//! A one-shot explicit toggle never changes the pattern, palette, speed,
//! active profile, source, mixer, volume, equalizer or microphone state.
//! See docs/USB_EXPANSION.md for the two independent protocol sources.

use super::{Interface, Result, descriptor::Reports, transport::Link};

pub(super) const ID: (u16, u16) = (0x041e, 0x3247);
const FIRMWARE: &[u8] = b"\x5a\x07\x0f2.6.220401.080\0";
const PERSONAL: &[u8] = &[0x5a, 0x3a, 2, 0x10, 5];
const ACCEPTED: &[u8] = &[0x5a, 2, 3, 0x3a, 0, 6];
const UNSUPPORTED: &str =
    "This switch requires Katana firmware 2.6.220401.080 and the Personal profile.";
const UNCERTAIN: &str =
    "The Katana did not confirm the change. Check the lights before trying again.";

pub(super) fn eligible(info: &Interface<'_>) -> bool {
    (info.vid, info.pid) == ID
        && info.release_number == 0x0206
        && info.manufacturer == "Creative Technology Ltd"
        && info.product == "Sound BlasterX Katana"
        && info.interface == 4
        && info.usage_page >= 0xff00
        && info.output_bytes == 65
}

pub(super) fn accepts(info: &Interface<'_>, reports: &Reports) -> bool {
    eligible(info)
        && reports.collection == (info.usage_page, info.usage)
        && reports.only_output(0, 65)
        && reports.feature.is_empty()
        && reports.input.len() == 1
        && reports.input.get(&0) == Some(&64)
}

enum Step {
    Firmware,
    ActiveProfile,
    Light(bool),
}

impl Step {
    fn request(self) -> [u8; 65] {
        let mut frame = [0; 65];
        frame[1] = 0x5a;
        match self {
            Self::Firmware => frame[2..5].copy_from_slice(&[7, 1, 2]),
            Self::ActiveProfile => frame[2..5].copy_from_slice(&[0x3a, 1, 0x10]),
            Self::Light(on) => frame[2..6].copy_from_slice(&[0x3a, 2, 6, u8::from(on)]),
        }
        frame
    }
}

fn reply(link: &mut impl Link, expected: &[u8]) -> bool {
    link.read(500).is_ok_and(|data| {
        data.len() == 64
            && data.starts_with(expected)
            && data[expected.len()..].iter().all(|v| *v == 0)
    })
}

pub(super) fn set_lights(
    link: &mut impl Link,
    on: bool,
    mut verify: impl FnMut() -> Result<()>,
) -> Result<()> {
    // Treat other asynchronous events as a reason to stop, never as success.
    link.drain()?;
    link.send(&Step::Firmware.request())?;
    if !reply(link, FIRMWARE) {
        return Err(UNSUPPORTED);
    }
    verify()?;
    link.drain()?;
    link.send(&Step::ActiveProfile.request())?;
    if !reply(link, PERSONAL) {
        return Err(UNSUPPORTED);
    }
    verify()?;
    // No implicit retries. Once this report leaves, an interrupted exchange
    // may still have changed the switch on the soundbar.
    if !link.read(0)?.is_empty() {
        return Err("The soundbar is busy. Check the selected profile and try again.");
    }
    link.send(&Step::Light(on).request())
        .map_err(|_| UNCERTAIN)?;
    if !reply(link, ACCEPTED) {
        return Err(UNCERTAIN);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::transport::tests::Fake;
    use super::*;

    // Normalized prefixes in the reference transcripts. No device serial.
    fn report(bytes: &[u8]) -> Vec<u8> {
        let mut frame = vec![0; 64];
        frame[..bytes.len()].copy_from_slice(bytes);
        frame
    }
    fn transcript() -> Fake {
        Fake::with(&[
            &[],
            &report(FIRMWARE),
            &[],
            &report(PERSONAL),
            &[],
            &report(ACCEPTED),
        ])
    }

    #[test]
    fn only_a_personal_lighting_switch_is_written() {
        for on in [true, false] {
            let mut link = transcript();
            set_lights(&mut link, on, || Ok(())).unwrap();
            assert!(link.features.is_empty() && link.rx.is_empty());
            assert_eq!(link.tx.len(), 3);
            for (data, prefix) in link.tx.iter().zip([
                &[0, 0x5a, 7, 1, 2][..],
                &[0, 0x5a, 0x3a, 1, 0x10],
                &[0, 0x5a, 0x3a, 2, 6, u8::from(on)],
            ]) {
                assert_eq!(data.len(), 65);
                assert!(data.starts_with(prefix) && data[prefix.len()..].iter().all(|v| *v == 0));
            }
        }
    }

    #[test]
    fn no_mismatch_or_intervening_profile_change_can_authorize_the_toggle() {
        for index in [1, 3, 5] {
            for byte in 0..64 {
                let mut device = transcript();
                device.rx[index][byte] ^= 1;
                let error = set_lights(&mut device, false, || Ok(())).unwrap_err();
                assert_eq!(device.tx.len(), index.div_ceil(2));
                assert_eq!(error, if index == 5 { UNCERTAIN } else { UNSUPPORTED });
            }
            for len in [0, 5, 63, 65] {
                let mut device = transcript();
                device.rx[index].resize(len, 0);
                assert!(set_lights(&mut device, true, || Ok(())).is_err());
                assert_eq!(device.tx.len(), index.div_ceil(2));
            }
        }
        let mut late = transcript();
        let mut checks = 0;
        assert_eq!(
            set_lights(&mut late, false, || {
                checks += 1;
                if checks == 2 {
                    Err("New owner")
                } else {
                    Ok(())
                }
            }),
            Err("New owner")
        );
        assert_eq!(late.tx.len(), 2);
        let mut busy = transcript();
        busy.rx[4] = report(&[0x5a, 0x9c, 2, 1, 9]);
        assert!(set_lights(&mut busy, true, || Ok(())).is_err());
        assert_eq!(busy.tx.len(), 2);
        let mut cancelled = transcript();
        assert_eq!(
            set_lights(&mut cancelled, true, || Err("Cancelled")),
            Err("Cancelled")
        );
        assert_eq!(cancelled.tx.len(), 1);
    }

    #[test]
    fn never_use_audio_or_the_consumer_buttons_interface() {
        let info = Interface {
            vid: ID.0,
            pid: ID.1,
            interface: 4,
            release_number: 0x0206,
            manufacturer: "Creative Technology Ltd",
            product: "Sound BlasterX Katana",
            usage_page: 0xff00,
            usage: 1,
            output_bytes: 65,
        };
        let mut r = Reports {
            collection: (0xff00, 1),
            ..Default::default()
        };
        r.output.insert(0, 65);
        r.input.insert(0, 64);
        assert!(accepts(&info, &r));
        for n in [-1, 0, 1, 2, 3, 5] {
            assert!(!eligible(&Interface {
                interface: n,
                ..info
            }));
        }
        assert!(!eligible(&Interface {
            usage_page: 12,
            ..info
        }));
        assert!(!eligible(&Interface {
            product: "Sound Blaster Katana V2",
            ..info
        }));
        r.input.insert(0, 16);
        assert!(!accepts(&info, &r));
        r.input.insert(0, 64);
        r.feature.insert(0, 65);
        assert!(!accepts(&info, &r));
    }
}
