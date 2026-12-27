//! UNI FAN SL Redragon. One explicit static update, no sync, fan mode,
//! curve, merge or save changes. These registers belong to the SL family
//! only. In particular A106 is not the SL-Infinity N.

use super::{Interface, Light, descriptor::Reports, output::Transfer};

pub(super) const ID: (u16, u16) = (0x0cf2, 0xa106);
pub(super) const PORTS: u8 = 4;
pub(super) const MAX_FANS: u8 = 4;
const DATA_SIZE: usize = 353;
const LEDS_PER_FAN: usize = 16;

pub(super) fn accepts(info: &Interface<'_>, reports: &Reports) -> bool {
    (info.vid, info.pid) == ID
        && info.interface == 1
        && (info.usage_page, info.usage) == (0xff72, 0xa1)
        && reports.only_output(0xe0, DATA_SIZE)
        && reports.feature.len() == 1
        && matches!(reports.feature.get(&0xe0), Some(7..=65))
        && reports.input.len() == 1
        && reports.input.get(&0xe0) == Some(&65)
}

// The SL has a shared per-LED RGB budget. Truncating all three components
// towards zero keeps the sum within the limit even at full white.
fn capped_rbg([red, green, blue]: [u8; 3]) -> [u8; 3] {
    let total = u32::from(red) + u32::from(green) + u32::from(blue);
    [red, blue, green].map(|v| (u32::from(v) * 460 / total.max(460)) as u8)
}

pub(super) fn frame(lights: &[Light], feature_len: usize) -> Option<Vec<Transfer>> {
    if lights.is_empty() || lights.len() > usize::from(PORTS) || !(7..=65).contains(&feature_len) {
        return None;
    }
    let feature = |prefix: &[u8]| {
        let mut bytes = vec![0; feature_len];
        bytes[..prefix.len()].copy_from_slice(prefix);
        Transfer::Feature(bytes)
    };
    let mut selected = [false; PORTS as usize];
    let mut plan = vec![];
    for light in lights {
        let slot = selected.get_mut(usize::from(light.port))?;
        if *slot || !(1..=MAX_FANS).contains(&light.fans) {
            return None;
        }
        *slot = true;
        // Set just the lighting quantity on the requested ports. Register
        // 0x31 is the fan control register and must never be sent.
        plan.push(feature(&[0xe0, 0x10, 0x32, (light.port << 4) + light.fans]));
    }
    for light in lights {
        let mut output = vec![0; DATA_SIZE];
        output[..2].copy_from_slice(&[0xe0, 0x30 + light.port]);
        let pixel = capped_rbg(light.rgb);
        // Keep the remaining LEDs and padding black. No guessed fan count.
        for led in output[2..]
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .take(usize::from(light.fans) * LEDS_PER_FAN)
        {
            led.copy_from_slice(&pixel);
        }
        plan.push(Transfer::Output(output));
        plan.push(feature(&[0xe0, 0x10 + light.port, 1, 0, 0, 0, 0]));
    }
    plan.push(feature(&[0xe0, 0x60, 0, 1]));
    Some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sl_only_gated_on_the_full_collection() {
        let info = Interface {
            vid: ID.0,
            pid: ID.1,
            interface: 1,
            release_number: 1,
            product: "",
            manufacturer: "",
            usage_page: 0xff72,
            usage: 0xa1,
            output_bytes: DATA_SIZE,
        };
        let mut r = Reports::default();
        r.output.insert(0xe0, DATA_SIZE);
        r.feature.insert(0xe0, 9);
        r.input.insert(0xe0, 65);
        assert!(accepts(&info, &r));
        assert!(!accepts(
            &Interface {
                pid: 0xa100,
                ..info
            },
            &r
        ));
        assert!(!accepts(
            &Interface {
                pid: 0x5254,
                ..info
            },
            &r
        ));
        assert!(!accepts(
            &Interface {
                interface: 0,
                ..info
            },
            &r
        ));
        assert!(!accepts(
            &Interface {
                usage: 0xa2,
                ..info
            },
            &r
        ));
        r.input.insert(2, 65);
        assert!(!accepts(&info, &r));
        r.input.remove(&2);
        r.output.insert(0xe0, 65);
        assert!(!accepts(&info, &r));
    }

    #[test]
    fn packed_quantity_rbg_data_and_one_latch_for_selected_ports() {
        let first = Light {
            port: 0,
            fans: 1,
            rgb: [200, 30, 75],
        };
        let last = Light {
            port: 3,
            fans: 4,
            rgb: [255; 3],
        };
        let tx = frame(&[first, last], 7).unwrap();
        assert_eq!(tx.len(), 7);
        assert_eq!(tx[0], Transfer::Feature(vec![0xe0, 0x10, 0x32, 1, 0, 0, 0]));
        assert_eq!(
            tx[1],
            Transfer::Feature(vec![0xe0, 0x10, 0x32, 0x34, 0, 0, 0])
        );
        for (index, port, len, rgb) in [(2, 0x30, 16, [200, 75, 30]), (4, 0x33, 64, [153; 3])] {
            let Transfer::Output(bytes) = &tx[index] else {
                panic!()
            };
            assert_eq!(bytes.len(), DATA_SIZE);
            assert_eq!(&bytes[..2], &[0xe0, port]);
            assert_eq!(&bytes[2..2 + len * 3], rgb.repeat(len));
            assert!(bytes[2 + len * 3..].iter().all(|&b| b == 0));
        }
        assert_eq!(tx[3], Transfer::Feature(vec![0xe0, 0x10, 1, 0, 0, 0, 0]));
        assert_eq!(tx[5], Transfer::Feature(vec![0xe0, 0x13, 1, 0, 0, 0, 0]));
        assert_eq!(tx[6], Transfer::Feature(vec![0xe0, 0x60, 0, 1, 0, 0, 0]));
        assert!(frame(&[first, first], 9).is_none());
        assert!(frame(&[Light { port: 4, ..first }], 9).is_none());
        assert!(frame(&[Light { fans: 5, ..first }], 9).is_none());
        assert!(frame(&[first], 6).is_none());
    }
}
