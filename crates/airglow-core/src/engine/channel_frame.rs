//! Build the temporary light check outside all engine locks. Keep one scratch
//! buffer for the six-second run, released as soon as the normal scene resumes.
use crate::{
    engine::ZoneFrame,
    lighting_setup::{Binding, CHECK_DURATION, LightCheck},
    openrgb::{OpenRgbControllerMeta, OpenRgbZoneRoutes},
};
use std::{sync::Arc, time::Instant};

/// Use the actual zone lengths for the same route plan as the last frame.
/// An invented strip length can turn a full controller write into individual
/// packets which some controllers never commit. Unrouted inputs stay empty.
pub(super) fn blackout(
    sdk: &[OpenRgbControllerMeta],
    routes: &OpenRgbZoneRoutes,
    zone_ids: &[String],
) -> Vec<ZoneFrame> {
    let mut sizes = vec![0; zone_ids.len()];
    for (slot, zones) in &routes.route_zones {
        let Some(m) = sdk.get(*slot) else { continue };
        for &(number, index) in zones {
            let Some(length) = sizes.get_mut(index) else {
                continue;
            };
            let reported = if m.zones.is_empty() && number == 0 {
                Some(m.led_count)
            } else {
                m.zones
                    .get(number as usize)
                    .filter(|z| z.index == number as usize)
                    .map(|z| z.led_count)
            };
            if let Some(n) = reported.filter(|&n| n <= m.led_count && n <= u16::MAX as usize) {
                *length = n;
            }
        }
    }
    let empty_pos = Arc::new(Vec::new());
    let empty_rings = Arc::new(Vec::new());
    zone_ids
        .iter()
        .zip(sizes)
        .map(|(id, leds)| ZoneFrame {
            zone_id: id.clone(),
            zone_name: String::new(),
            enabled: true,
            layout: crate::geometry::ZoneLayout::Strip {
                leds,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.3,
                reverse: false,
            },
            canvas_pos: Arc::clone(&empty_pos),
            fan_rings: Arc::clone(&empty_rings),
            colors: vec![[0, 0, 0]; leds],
        })
        .collect()
}

pub(super) struct Request {
    pub check: Arc<LightCheck>,
    pub brightness: u8,
    pub scan: u64,
}

#[derive(Default)]
pub(super) struct Buffer {
    output: Vec<ZoneFrame>,
}

impl Buffer {
    pub fn render<'a>(
        &'a mut self,
        original: &'a [ZoneFrame],
        request: Option<Request>,
        scan: u64,
        now: Instant,
        sdk: &[OpenRgbControllerMeta],
        routes: &OpenRgbZoneRoutes,
    ) -> (&'a [ZoneFrame], &'a [ZoneFrame]) {
        let Some(Request {
            check,
            brightness,
            scan: expected,
        }) = request
        else {
            if !self.output.is_empty() {
                self.output = Vec::new();
            }
            return (original, original);
        };
        // Any scan between rendering and delivery invalidates this frame.
        // The engine resolves the exact binding again on the next snapshot.
        let normal = (original, original);
        if scan != expected
            || brightness == 0
            || now.saturating_duration_since(check.start) >= CHECK_DURATION
        {
            return normal;
        }
        let mut matched = original
            .iter()
            .enumerate()
            .filter(|(_, f)| f.zone_id == check.layout_id);
        let Some((index, f)) = matched.next() else {
            return normal;
        };
        if !f.enabled || matched.next().is_some() {
            return normal;
        }
        let native = match &check.target.binding {
            Binding::Preview => return normal,
            Binding::Native { .. } => true,
            Binding::OpenRgb {
                controller,
                zone,
                session,
            } => {
                let Some(slot) = sdk.iter().position(|m| {
                    m.index == *controller
                        && m.link.session_id == *session
                        && !m.link.native_owned
                        && !m.link.ambiguous
                        && m.zones
                            .get(*zone)
                            .is_some_and(|z| z.led_count == check.positions && !z.effects_only())
                        && m.zone_id(*zone) == check.target.id
                }) else {
                    return normal;
                };
                if sdk[slot].requires_full_frame()
                    && !sdk[slot].has_full_route(
                        routes
                            .route_zones
                            .iter()
                            .filter(|(index, _)| *index == slot)
                            .flat_map(|(_, pairs)| pairs.iter().map(|&(n, _)| n as usize)),
                    )
                {
                    return normal;
                }
                let mut routed = routes.route_zones.iter().flat_map(|(slot, bindings)| {
                    bindings
                        .iter()
                        .filter(move |(_, i)| *i == index)
                        .map(move |(z, _)| (*slot, *z as usize))
                });
                if routed.next() != Some((slot, *zone)) || routed.next().is_some() {
                    return normal;
                }
                false
            }
        };
        if self.output.len() != original.len()
            || self
                .output
                .iter()
                .zip(original)
                .any(|(out, source)| out.zone_id != source.zone_id)
        {
            self.output = original.to_vec();
        }
        // Only colors are consumed by the hardware writers. Never mutate the
        // engine's frame pool, UI geometry, transition buffers or saved scene.
        for (i, (out, source)) in self.output.iter_mut().zip(original).enumerate() {
            out.enabled = source.enabled;
            if i == index {
                check.paint(now, &mut out.colors);
                for component in out.colors.iter_mut().flatten() {
                    *component =
                        (u16::from(*component) * u16::from(brightness.min(100)) / 100) as u8;
                }
            } else {
                out.colors.clone_from(&source.colors);
            }
        }
        if native {
            (&self.output, original)
        } else {
            (original, &self.output)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{geometry::ZoneLayout, lighting_setup::Target, openrgb::parse_controller_data};

    fn frame(id: &str) -> ZoneFrame {
        ZoneFrame {
            zone_id: id.to_owned(),
            zone_name: String::new(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 12,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                reverse: false,
                length: 0.4,
            },
            canvas_pos: Arc::default(),
            fan_rings: Arc::default(),
            colors: vec![[1, 2, 3]; 12],
        }
    }

    fn request(id: &str, binding: Binding, start: Instant) -> Option<Request> {
        Some(Request {
            check: Arc::new(LightCheck {
                layout_id: id.into(),
                target: Target {
                    id: id.into(),
                    binding,
                },
                positions: 12,
                start,
            }),
            brightness: 50,
            scan: 3,
        })
    }

    #[test]
    fn native_preview_and_screen_are_separate_and_expired_frames_never_replay() {
        let start = Instant::now();
        let id = "nzxt-hub/ch1";
        let normal = [frame(id), frame("nzxt-hub/ch2")];
        let mut buf = Buffer::default();
        let native = || {
            request(
                id,
                Binding::Native {
                    device_id: "sample".into(),
                },
                start,
            )
        };
        let routes = OpenRgbZoneRoutes::default();
        let (hid, sdk) = buf.render(&normal, native(), 3, start, &[], &routes);
        assert_eq!(hid[0].colors[0], [0, 46, 0]);
        assert_eq!(hid[0].colors[11], [0, 11, 56]);
        assert_eq!(hid[1].colors, normal[1].colors);
        assert_eq!(sdk[0].colors, normal[0].colors);
        assert_eq!(normal[0].colors[0], [1, 2, 3]);
        for (requested, scan, t) in [
            (native(), 4, start),
            (native(), 3, start + CHECK_DURATION),
            (request(id, Binding::Preview, start), 3, start),
            (None, 3, start),
        ] {
            let (hid, sdk) = buf.render(&normal, requested, scan, t, &[], &routes);
            assert!(std::ptr::eq(hid, &normal[..]) && std::ptr::eq(sdk, &normal[..]));
        }
        assert!(buf.output.is_empty());
    }

    #[test]
    fn blackout_uses_physical_lengths_and_keeps_removed_outputs_absent() {
        let mut m = parse_controller_data(
            0,
            include_bytes!("../openrgb/fixtures/node-pro-v5-12.bin"),
            5,
        )
        .0;
        m.zones[0].led_count = 24;
        m.zones[1].start_led = 24;
        m.led_count = 36;
        let ids = vec![m.zone_id(1), "native".into(), m.zone_id(0)];
        let mut plan = OpenRgbZoneRoutes {
            route_zones: vec![(0, vec![(0, 2), (1, 0)])],
            ..Default::default()
        };
        let black = blackout(std::slice::from_ref(&m), &plan, &ids);
        assert_eq!(black[0].colors, vec![[0; 3]; 12]);
        assert!(black[1].colors.is_empty());
        assert_eq!(black[2].colors, vec![[0; 3]; 24]);
        plan.route_zones[0].1.remove(0);
        let black = blackout(&[m], &plan, &ids);
        assert!(black[2].colors.is_empty());
        assert_eq!(black[0].colors.len(), 12);
    }

    #[test]
    fn sdk_check_needs_exact_session_controller_and_unique_zone_route() {
        let start = Instant::now();
        let mut m = parse_controller_data(
            0,
            include_bytes!("../openrgb/fixtures/node-pro-v5-12.bin"),
            5,
        )
        .0;
        m.link.session_id = 12;
        let id = m.zone_id(1);
        let normal = [frame("nzxt-hub/ch1"), frame(&id)];
        let mut buf = Buffer::default();
        let mut routes = OpenRgbZoneRoutes {
            route_zones: vec![(0, vec![(1, 1)])],
            ..Default::default()
        };
        let sdk = |session| {
            request(
                &id,
                Binding::OpenRgb {
                    controller: 0,
                    zone: 1,
                    session,
                },
                start,
            )
        };
        let meta = std::slice::from_ref(&m);
        let (usb, led) = buf.render(&normal, sdk(12), 3, start, meta, &routes);
        assert_eq!(led[1].colors[0], [0, 46, 0]);
        assert_eq!(usb[1].colors, normal[1].colors);
        assert_eq!(led[0].colors, normal[0].colors);
        assert!(std::ptr::eq(
            buf.render(&normal, sdk(11), 3, start, meta, &routes).1,
            &normal[..]
        ));
        routes.route_zones.push((1, vec![(0, 1)]));
        assert!(std::ptr::eq(
            buf.render(&normal, sdk(12), 3, start, meta, &routes).1,
            &normal[..]
        ));
        routes.route_zones.clear();
        assert!(std::ptr::eq(
            buf.render(&normal, sdk(12), 3, start, meta, &routes).1,
            &normal[..]
        ));
    }
}
