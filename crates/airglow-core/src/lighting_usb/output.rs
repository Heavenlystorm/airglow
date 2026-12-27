//! Build the complete, bounded plan before the first transfer. No generic
//! user-supplied HID commands or saved configuration enter this module.

use super::{Light, Product, Protocol, Result, lianli, nzxt, thermaltake, transport::Link};

const INVALID: &str = "Check the selected ports and the number of connected fans.";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Transfer {
    Feature(Vec<u8>),
    Output(Vec<u8>),
}

#[derive(Debug)]
pub(super) struct Plan {
    product: Product,
    packets: Vec<Transfer>,
}

pub(super) fn validate(product: Product, lights: &[Light]) -> Result<()> {
    let kind = product.capability();
    if lights.is_empty() || lights.len() > usize::from(kind.ports()) {
        return Err(INVALID);
    }
    let mut total = 0u16;
    let mut used = 0u16;
    for light in lights {
        if light.port >= kind.ports()
            || used & (1 << light.port) != 0
            || !(1..=kind.max_per_port()).contains(&light.fans)
        {
            return Err(INVALID);
        }
        total += u16::from(light.fans);
        used |= 1 << light.port;
    }
    if total > u16::from(kind.max_total()) {
        return Err("A SWAFAN EX controller accepts at most six fans in total.");
    }
    Ok(())
}

impl Plan {
    pub(super) fn build(product: Product, lights: &[Light], feature_len: usize) -> Result<Self> {
        validate(product, lights)?;
        let pid = product.pair.1;
        let mut lights = lights.to_vec();
        lights.sort_by_key(|l| l.port);
        let packets = match product.protocol {
            Protocol::LianLi => lianli::frame(&lights, feature_len).ok_or(INVALID)?,
            Protocol::Thermal | Protocol::N7 | Protocol::SteelSeries => {
                let mut packets = vec![];
                for light in lights {
                    let bytes = if product.protocol == Protocol::Thermal {
                        let count = usize::from(light.fans) * thermaltake::LEDS_PER_FAN;
                        thermaltake::packet(pid, light.port, &vec![light.rgb; count])
                    } else if product.protocol == Protocol::SteelSeries {
                        super::steelseries::packet(pid, light.port, &[light.rgb])
                    } else {
                        nzxt::packet(pid, light.port, &[light.rgb])
                    };
                    packets.push(Transfer::Output(bytes.ok_or(INVALID)?));
                }
                packets
            }
            _ => return Err(INVALID),
        };
        Ok(Self { product, packets })
    }

    pub(super) fn begin(&self, link: &mut impl Link) -> Result<()> {
        match self.product.protocol {
            Protocol::N7 => {
                // Both queries are read-only and use the exact same handle
                // as the subsequent static commands. Never infer a topology.
                for (i, request) in nzxt::PREFLIGHT.iter().enumerate() {
                    link.drain()?;
                    link.send(request)?;
                    // Allow up to two seconds for each slow board response.
                    // Check cancellation on every slice. No retransmission
                    // and no skipping a malformed or unexpected packet.
                    let mut reply = Vec::new();
                    for _ in 0..20 {
                        reply = link.read(100)?;
                        if !reply.is_empty() {
                            break;
                        }
                    }
                    if !nzxt::verified(i, &reply) {
                        return Err(
                            "Expected N7 Z790 firmware 1.1.0 and four NZXT headers. Color was not sent.",
                        );
                    }
                    link.pause(150)?;
                }
            }
            Protocol::Thermal => {
                let init = thermaltake::init(self.product.pair.1).ok_or(INVALID)?;
                thermal_exchange(link, &init)?;
            }
            Protocol::LianLi | Protocol::SteelSeries => (),
            _ => return Err(INVALID),
        }
        self.send_frame(link)
    }

    pub(super) fn refresh(&self, link: &mut impl Link) -> Result<()> {
        if self.product.protocol != Protocol::Thermal {
            return Err(INVALID);
        }
        self.send_frame(link)
    }

    fn send_frame(&self, link: &mut impl Link) -> Result<()> {
        for (i, packet) in self.packets.iter().enumerate() {
            if i > 0 {
                link.pause(match self.product.protocol {
                    Protocol::N7 => 150,
                    Protocol::LianLi => 20,
                    Protocol::SteelSeries => super::steelseries::SPACING_MS,
                    _ => 5,
                })?;
            }
            match packet {
                Transfer::Feature(bytes) => link.feature(bytes)?,
                Transfer::Output(bytes) if self.product.protocol == Protocol::Thermal => {
                    thermal_exchange(link, bytes)?
                }
                Transfer::Output(bytes) if self.product.protocol == Protocol::SteelSeries => {
                    link.drain()?;
                    link.send(bytes)?;
                    if !super::steelseries::ack(&link.read(300)?) {
                        return Err(
                            "Missing Rival 3 Gen 2 acknowledgement. No further zones were changed.",
                        );
                    }
                }
                Transfer::Output(bytes) => link.send(bytes)?,
            }
        }
        Ok(())
    }
}

fn thermal_exchange(link: &mut impl Link, packet: &[u8]) -> Result<()> {
    link.drain()?;
    link.send(packet)?;
    let reply = link.read(250)?;
    if !thermaltake::acknowledged(packet, &reply) {
        return Err("No matching LEDFanBox acknowledgement. Refresh stopped.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lighting_usb::transport::tests::Fake;

    const LIGHT: Light = Light {
        port: 0,
        fans: 1,
        rgb: [68, 128, 42],
    };

    #[test]
    fn rejects_bad_ports_and_overloaded_box_before_init() {
        let p = Product::lookup((0x264a, 0x232d)).unwrap();
        for lights in [
            vec![],
            vec![LIGHT, LIGHT],
            vec![Light { port: 5, ..LIGHT }],
            vec![Light { fans: 0, ..LIGHT }],
            vec![Light { fans: 4, ..LIGHT }],
            vec![
                LIGHT,
                Light {
                    port: 1,
                    fans: 3,
                    ..LIGHT
                },
                Light {
                    port: 2,
                    fans: 3,
                    ..LIGHT
                },
            ],
        ] {
            assert!(Plan::build(p, &lights, 0).is_err());
        }
        for p in super::super::REVIEWED
            .iter()
            .copied()
            .filter_map(Product::lookup)
        {
            if p.capability().ports() == 0 {
                assert!(Plan::build(p, &[LIGHT], 7).is_err());
            }
        }
    }

    #[test]
    fn refuses_bad_ack_and_short_write_without_retrying_or_touching_another_port() {
        let p = Product::lookup((0x264a, 0x232d)).unwrap();
        let plan = Plan::build(p, &[LIGHT, Light { port: 4, ..LIGHT }], 0).unwrap();
        let mut fake = Fake::with(&[&[], &[0xfe, 0x33, 0xfc], &[], &[0x32, 0x52, 0xfe]]);
        assert!(plan.begin(&mut fake).is_err());
        assert_eq!(fake.tx.len(), 2);
        let mut short = Fake {
            short: true,
            ..Default::default()
        };
        assert!(plan.begin(&mut short).is_err());
        assert_eq!(short.tx.len(), 1);
    }

    #[test]
    fn repeated_frames_only_use_direct_color_and_selected_ports() {
        for pid in [0x232c, 0x232d, 0x232e, 0x233a] {
            let p = Product::lookup((0x264a, pid)).unwrap();
            let plan = Plan::build(
                p,
                &[Light {
                    port: 3,
                    fans: 2,
                    ..LIGHT
                }],
                0,
            )
            .unwrap();
            let mut fake = Fake::with(&[
                &[],
                &[0xfe, 0x33, 0xfc],
                &[],
                &[0x32, 0x52, 0xfc],
                &[],
                &[0x32, 0x52, 0xfc],
            ]);
            plan.begin(&mut fake).unwrap();
            plan.refresh(&mut fake).unwrap();
            assert_eq!(fake.tx.len(), 3);
            assert_eq!(fake.tx[1], fake.tx[2]);
            assert_eq!(&fake.tx[1][..8], &[0, 0x32, 0x52, 4, 0x24, 128, 68, 42]);
            assert!(fake.tx[1][125..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn lian_li_applies_once_and_never_uses_a_fan_duty_register() {
        let p = Product::lookup(lianli::ID).unwrap();
        let plan = Plan::build(
            p,
            &[Light {
                port: 2,
                fans: 2,
                ..LIGHT
            }],
            9,
        )
        .unwrap();
        let mut link = Fake::default();
        plan.begin(&mut link).unwrap();
        assert_eq!(link.waits, [20, 20, 20]);
        assert_eq!(link.features.len(), 3);
        assert_eq!(link.tx.len(), 1);
        assert_eq!(&link.features[0][..4], &[0xe0, 0x10, 0x32, 0x22]);
        assert_eq!(&link.tx[0][..5], &[0xe0, 0x32, 68, 42, 128]);
        assert_eq!(link.tx[0].len(), 353);
        assert_eq!(&link.features[1][..3], &[0xe0, 0x12, 1]);
        assert_eq!(&link.features[2][..4], &[0xe0, 0x60, 0, 1]);
        assert!(plan.refresh(&mut link).is_err());
        assert_eq!(link.features.len(), 3);
        let mut short = Fake {
            short: true,
            ..Default::default()
        };
        assert!(plan.begin(&mut short).is_err());
        assert_eq!(short.features.len(), 1);
    }

    #[test]
    fn rival_zones_require_an_echo_each_and_never_save() {
        let plan = Plan::build(
            Product::lookup(super::super::steelseries::ID).unwrap(),
            &[Light { port: 2, ..LIGHT }, LIGHT],
            0,
        )
        .unwrap();
        let mut ack = [0; 64];
        ack[0] = 0x21;
        let mut link = Fake::with(&[&[], &ack, &[], &ack]);
        plan.begin(&mut link).unwrap();
        assert_eq!(link.tx.len(), 2);
        assert_eq!(link.waits, [50]);
        assert!(link.features.is_empty());
        for (packet, mask) in link.tx.iter().zip([1, 4]) {
            assert_eq!(packet.len(), 65);
            assert_eq!(&packet[..3], &[0, 0x21, mask]);
        }
        let mut bad = Fake::with(&[&[], &[0x21], &[], &ack]);
        assert!(plan.begin(&mut bad).is_err());
        assert_eq!(bad.tx.len(), 1);
        assert!(plan.refresh(&mut bad).is_err());
    }

    #[test]
    fn preexisting_input_cannot_acknowledge_a_future_command() {
        for pair in [(0x264a, 0x232d), (0x1e71, 0x201d)] {
            let plan = Plan::build(Product::lookup(pair).unwrap(), &[LIGHT], 0).unwrap();
            let mut busy = Fake::with(&[&[0xfe, 0x33, 0xfc][..]; 8]);
            assert!(plan.begin(&mut busy).is_err());
            assert!(busy.tx.is_empty());
            let mut stale = Fake::with(&[&[0xfe, 0x33, 0xfc], &[0x32, 0x52, 0xfc], &[]]);
            assert!(plan.begin(&mut stale).is_err());
            assert_eq!(stale.tx.len(), 1);
        }
    }

    #[test]
    fn n7_preflight_must_finish_before_applying_a_color() {
        let p = Product::lookup((0x1e71, 0x201d)).unwrap();
        let plan = Plan::build(p, &[LIGHT], 0).unwrap();
        let mut fake = Fake::default();
        assert!(plan.begin(&mut fake).is_err());
        assert_eq!(fake.tx.len(), 1);
        assert!(plan.refresh(&mut fake).is_err());
        let mut fw = [0; 64];
        fw[..2].copy_from_slice(&[0x11, 1]);
        fw[17..20].copy_from_slice(&[1, 1, 0]);
        let mut headers = [0; 64];
        headers[..2].copy_from_slice(&[0x21, 3]);
        headers[14] = 4;
        let mut fake = Fake::with(&[&[], &fw, &[], &headers]);
        plan.begin(&mut fake).unwrap();
        assert_eq!(fake.tx.len(), 3);
        assert_eq!(&fake.tx[2][..4], &[0x2a, 4, 1, 1]);
        assert_eq!(fake.waits, [150, 150]);
        let mut delayed = Fake::with(&[&[], &[], &[], &fw, &[], &[], &headers]);
        plan.begin(&mut delayed).unwrap();
        assert_eq!(delayed.tx, fake.tx);
        let mut mismatch = Fake::with(&[&[], &headers, &fw, &[], &headers]);
        assert!(plan.begin(&mut mismatch).is_err());
        assert_eq!(mismatch.tx.len(), 1);
        headers[14] = 6;
        let mut fake = Fake::with(&[&[], &fw, &[], &headers]);
        assert!(plan.begin(&mut fake).is_err());
        assert_eq!(fake.tx.len(), 2);
    }
}
