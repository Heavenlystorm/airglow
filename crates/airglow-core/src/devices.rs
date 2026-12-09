//! USB HID packet builders, device discovery, and active output writer for NZXT HUE 2 and ASUS Aura USB.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::config::{ColorOrder, MIN_FAN_DUTY, ZoneConfig};
use crate::engine::ZoneFrame;

pub const NZXT_VID: u16 = 0x1E71;
pub const NZXT_CONTROL_HUB_PID: u16 = 0x2022;
pub const ASUS_VID: u16 = 0x0B05;
pub const ASUS_AURA_19AF_PID: u16 = 0x19AF;

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);

/// NZXT HUE 2 / Control Hub expect each LED as green, red, blue on the wire. A zone's
/// `color_order` is a correction on top of that (RGB = LEDs behave normally), so the hub
/// swap lives here and a stock zone comes out right without anyone touching its order.
const NZXT_WIRE_ORDER: ColorOrder = ColorOrder::Grb;

#[inline]
fn eq_usize_ascii(s: &str, mut n: usize) -> bool {
    let mut buf = [0u8; 20];
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    s.as_bytes() == &buf[pos..]
}

/// Index of the zone that drives hardware channel `ch` (0-based) of a controller family.
/// Zones are matched by id (`nzxt-hub/ch3`, `asus-aura/argb2`) so a reordered, disabled or
/// extended zone list can no longer shift colours onto the wrong header. Configs with no
/// id for the family at all (hand-built rigs) keep the old positional mapping.
#[cfg(test)]
fn zone_for_channel(zone_ids: &[String], prefix: &str, ch: usize) -> Option<usize> {
    let mut any_family = false;
    let want = ch + 1;
    for (idx, id) in zone_ids.iter().enumerate() {
        if let Some(rest) = id.strip_prefix(prefix) {
            any_family = true;
            if eq_usize_ascii(rest, want) {
                return Some(idx);
            }
        }
    }
    if any_family {
        None
    } else {
        (ch < zone_ids.len() || zone_ids.is_empty()).then_some(ch)
    }
}

/// Resolves up to 8 hardware channels to zone indices in a single zero-allocation pass.
fn resolve_family_channels(zone_ids: &[String], prefix: &str, count: usize) -> [Option<usize>; 8] {
    let mut map = [None; 8];
    let limit = count.min(8);
    let mut any_family = false;
    for (zi, id) in zone_ids.iter().enumerate() {
        if let Some(rest) = id.strip_prefix(prefix) {
            any_family = true;
            if let Ok(ch1) = rest.parse::<usize>()
                && ch1 >= 1
                && ch1 <= limit
                && eq_usize_ascii(rest, ch1)
                && map[ch1 - 1].is_none()
            {
                map[ch1 - 1] = Some(zi);
            }
        }
    }
    if !any_family {
        for (ch, slot) in map.iter_mut().take(limit).enumerate() {
            if ch < zone_ids.len() || zone_ids.is_empty() {
                *slot = Some(ch);
            }
        }
    }
    map
}

/// Composes `NZXT_WIRE_ORDER.reorder(order.reorder(rgb))` into a single `ColorOrder`.
#[inline]
const fn compose_nzxt_order(order: ColorOrder) -> ColorOrder {
    match NZXT_WIRE_ORDER {
        ColorOrder::Grb => match order {
            ColorOrder::Rgb => ColorOrder::Grb,
            ColorOrder::Rbg => ColorOrder::Brg,
            ColorOrder::Bgr => ColorOrder::Gbr,
            ColorOrder::Brg => ColorOrder::Rbg,
            ColorOrder::Gbr => ColorOrder::Bgr,
            ColorOrder::Grb => ColorOrder::Rgb,
        },
        _ => order,
    }
}

/// Packs reordered RGB triples into `dst` (must have length >= `colors.len() * 3`)
/// with the `ColorOrder` branch hoisted outside the LED loop.
#[inline]
fn pack_reordered_rgb(colors: &[[u8; 3]], order: ColorOrder, dst: &mut [u8]) {
    match order {
        ColorOrder::Rgb => {
            for (chunk, &[r, g, b]) in dst.as_chunks_mut::<3>().0.iter_mut().zip(colors.iter()) {
                chunk[0] = r;
                chunk[1] = g;
                chunk[2] = b;
            }
        }
        ColorOrder::Rbg => {
            for (chunk, &[r, g, b]) in dst.as_chunks_mut::<3>().0.iter_mut().zip(colors.iter()) {
                chunk[0] = r;
                chunk[1] = b;
                chunk[2] = g;
            }
        }
        ColorOrder::Bgr => {
            for (chunk, &[r, g, b]) in dst.as_chunks_mut::<3>().0.iter_mut().zip(colors.iter()) {
                chunk[0] = b;
                chunk[1] = g;
                chunk[2] = r;
            }
        }
        ColorOrder::Brg => {
            for (chunk, &[r, g, b]) in dst.as_chunks_mut::<3>().0.iter_mut().zip(colors.iter()) {
                chunk[0] = b;
                chunk[1] = r;
                chunk[2] = g;
            }
        }
        ColorOrder::Gbr => {
            for (chunk, &[r, g, b]) in dst.as_chunks_mut::<3>().0.iter_mut().zip(colors.iter()) {
                chunk[0] = g;
                chunk[1] = b;
                chunk[2] = r;
            }
        }
        ColorOrder::Grb => {
            for (chunk, &[r, g, b]) in dst.as_chunks_mut::<3>().0.iter_mut().zip(colors.iter()) {
                chunk[0] = g;
                chunk[1] = r;
                chunk[2] = b;
            }
        }
    }
}

/// Streams 64-byte HID packets for NZXT HUE 2 direct mode via stack arrays (zero heap allocs).
fn for_each_nzxt_stream_packet(
    colors: &[[u8; 3]],
    channel: u8,
    order: ColorOrder,
    mut emit: impl FnMut(&[u8; 64]) -> bool,
) {
    let total = colors.len().min(40);
    let wire_order = compose_nzxt_order(order);
    let mask = 1u8 << channel;
    let mut n = 0u8;
    let mut idx = 0usize;
    while idx < total {
        let count = (total - idx).min(20);
        let mut pkt = [0u8; 64];
        pkt[0] = 0x22;
        pkt[1] = 0x10 | n;
        pkt[2] = mask;
        pkt[3] = 0x00;
        pack_reordered_rgb(&colors[idx..idx + count], wire_order, &mut pkt[4..4 + count * 3]);
        if !emit(&pkt) {
            return;
        }
        idx += count;
        n += 1;
    }
    let mut commit = [0u8; 64];
    commit[..16].copy_from_slice(&[
        0x22, 0xA0, mask, 0x00, 0x01, 0x00, 0x00, 0x28, 0x00, 0x00, 0x80, 0x00, 0x32, 0x00, 0x00,
        0x01,
    ]);
    let _ = emit(&commit);
}

/// Build 64-byte HID packets for NZXT HUE 2 direct streaming (20 LEDs/packet, commit packet).
pub fn nzxt_stream_packets(colors: &[[u8; 3]], channel: u8, order: ColorOrder) -> Vec<[u8; 64]> {
    let mut packets = Vec::with_capacity(3);
    for_each_nzxt_stream_packet(colors, channel, order, |pkt| {
        packets.push(*pkt);
        true
    });
    packets
}

pub fn nzxt_fan_packet(duties: &[(u8, u8)], ports: u8) -> [u8; 64] {
    let mut pkt = [0u8; 64];
    pkt[0] = 0x62;
    pkt[1] = 0x01;
    for &(port, duty) in duties {
        if port < ports {
            pkt[2] |= 1 << port;
            pkt[3 + port as usize] = duty.clamp(MIN_FAN_DUTY, 100);
        }
    }
    pkt
}

pub fn nzxt_parse_fans_into(report: &[u8], ports: usize, out: &mut [(u16, u8); 8]) -> usize {
    let limit = ports.min(8);
    let mut count = 0usize;
    for i in 0..limit {
        let rpm_idx = 24 + i * 2;
        let duty_idx = 40 + i;
        if rpm_idx + 1 < report.len() && duty_idx < report.len() {
            let rpm = u16::from_le_bytes([report[rpm_idx], report[rpm_idx + 1]]);
            out[count] = (rpm, report[duty_idx]);
            count += 1;
        }
    }
    count
}

pub fn nzxt_parse_fans(report: &[u8], ports: usize) -> Vec<(u16, u8)> {
    let mut out = Vec::with_capacity(ports.min(8));
    for i in 0..ports {
        let rpm_idx = 24 + i * 2;
        let duty_idx = 40 + i;
        if rpm_idx + 1 < report.len() && duty_idx < report.len() {
            let rpm = u16::from_le_bytes([report[rpm_idx], report[rpm_idx + 1]]);
            out.push((rpm, report[duty_idx]));
        }
    }
    out
}

/// Streams 65-byte HID packets for ASUS Aura USB direct mode via stack arrays (zero heap allocs).
fn for_each_aura_direct_packet(
    channel: u8,
    colors: &[[u8; 3]],
    order: ColorOrder,
    mut emit: impl FnMut(&[u8; 65]) -> bool,
) {
    let total = colors.len();
    let mut sent = 0usize;
    while sent < total {
        let count = (total - sent).min(20);
        let apply_flag = if sent + count == total { 0x80 } else { 0x00 };
        let mut pkt = [0u8; 65];
        pkt[0] = 0xEC; // HID report ID
        pkt[1] = 0x40;
        pkt[2] = apply_flag | channel;
        pkt[3] = sent as u8;
        pkt[4] = count as u8;
        pack_reordered_rgb(&colors[sent..sent + count], order, &mut pkt[5..5 + count * 3]);
        if !emit(&pkt) {
            return;
        }
        sent += count;
    }
}

pub fn aura_direct_packets(channel: u8, colors: &[[u8; 3]], order: ColorOrder) -> Vec<[u8; 65]> {
    let mut packets = Vec::with_capacity(colors.len().div_ceil(20));
    for_each_aura_direct_packet(channel, colors, order, |pkt| {
        packets.push(*pkt);
        true
    });
    packets
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub online: bool,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Nzxt { channels: u8, fan_ports: u8 },
    AsusAura,
}

struct OpenHidController {
    id: String,
    name: String,
    family: Family,
    dev: hidapi::HidDevice,
    last_sent: Vec<(Vec<[u8; 3]>, Option<Instant>)>,
    last_fan_rpms: [(u16, u8); 8],
    last_fan_rpm_len: u8,
    consecutive_write_failures: u8,
    last_error: Option<String>,
}

/// Evaluates one frame's per-channel HID write outcome for a controller.
/// Partial channel failures keep the controller active so healthy channels are never left stale;
/// a controller is only marked errored (for rescan recovery) when every attempted channel fails
/// across multiple channels in one frame (disconnect) or on 2 consecutive frames (single-channel).
fn record_controller_write_outcome(
    attempted: usize,
    failed: usize,
    last_err: Option<String>,
    consecutive_failures: &mut u8,
    ctrl_error: &mut Option<String>,
) {
    if attempted == 0 {
        return;
    }
    if failed < attempted {
        *consecutive_failures = 0;
        return;
    }
    *consecutive_failures = consecutive_failures.saturating_add(1);
    if failed >= 2 || *consecutive_failures >= 2 {
        *ctrl_error = last_err.or_else(|| Some("HID write failed".to_string()));
    }
}

pub struct HidOutputManager {
    api: Option<hidapi::HidApi>,
    controllers: Vec<OpenHidController>,
    last_duty: Option<u8>,
    last_scan_had_offline: bool,
    ever_found_controller: bool,
}

impl HidOutputManager {
    pub fn new() -> Self {
        Self {
            api: None,
            controllers: Vec::new(),
            last_duty: None,
            last_scan_had_offline: false,
            ever_found_controller: false,
        }
    }

    /// True when at least one active HID controller has controllable/readable fan ports.
    pub fn has_fan_ports(&self) -> bool {
        self.controllers.iter().any(|c| {
            c.last_error.is_none()
                && matches!(c.family, Family::Nzxt { fan_ports, .. } if fan_ports > 0)
        })
    }

    /// True when at least one active HID controller is open.
    pub fn has_controllers(&self) -> bool {
        !self.controllers.is_empty()
    }

    /// True when at least one HID controller is active and every discovered controller is
    /// online with no write errors.
    pub fn is_healthy(&self) -> bool {
        !self.controllers.is_empty()
            && !self.last_scan_had_offline
            && self.controllers.iter().all(|c| c.last_error.is_none())
    }

    /// True when periodic rescans should run at the fast retry cadence (10s) rather than
    /// the steady cadence (60s): a discovered device was busy/inaccessible, an open controller
    /// hit a persistent I/O error, or previously detected controllers dropped to 0.
    /// Returns `false` on rigs that have never had supported USB HID controllers so
    /// OpenRGB-only or telemetry-only setups do not re-enumerate USB HID every 10s forever.
    pub fn needs_fast_rescan(&self) -> bool {
        self.last_scan_had_offline
            || self.controllers.iter().any(|c| c.last_error.is_some())
            || (self.ever_found_controller && self.controllers.is_empty())
    }

    /// True when any currently open HID controller encountered an I/O write error.
    pub fn has_error(&self) -> bool {
        self.controllers.iter().any(|c| c.last_error.is_some())
    }

    pub fn rescan(&mut self) -> Vec<DiscoveredDevice> {
        // Resend the fan duty after every rescan (about once a minute), as 2.8.0 did. A hub can
        // fall back to its own curve after sleep/resume or a firmware reset while its handle
        // stays valid, and a single 64-byte write per scan is cheap.
        self.last_duty = None;
        // Reuse persistent HidApi handle across rescans via refresh_devices() to avoid
        // repeatedly tearing down and re-initializing hidapi global state.
        let refreshed = match self.api.as_mut() {
            Some(api) => api.refresh_devices().is_ok(),
            None => false,
        };
        if !refreshed {
            match hidapi::HidApi::new() {
                Ok(api) => self.api = Some(api),
                Err(_) => {
                    self.api = None;
                    self.last_scan_had_offline = true;
                    return Vec::new();
                }
            }
        }
        let Some(api) = self.api.as_ref() else {
            self.last_scan_had_offline = true;
            return Vec::new();
        };

        let mut existing: HashMap<String, OpenHidController> = self
            .controllers
            .drain(..)
            .filter(|c| c.last_error.is_none())
            .map(|c| (c.id.clone(), c))
            .collect();

        let mut discovered = Vec::new();
        let mut any_offline = false;

        for info in api.device_list() {
            let vid = info.vendor_id();
            let pid = info.product_id();
            let (id, default_name, family) = if vid == NZXT_VID
                && let Some((ch, fans)) = nzxt_spec(pid)
            {
                (
                    format!("nzxt-{pid:04x}"),
                    "NZXT HUE 2 Controller",
                    Family::Nzxt {
                        channels: ch,
                        fan_ports: fans,
                    },
                )
            } else if vid == ASUS_VID
                && matches!(pid, 0x19AF | 0x18F3 | 0x1939 | 0x1AA6 | 0x1BED)
                && info.interface_number() == 2
            {
                (format!("asus-{pid:04x}"), "ASUS Aura USB", Family::AsusAura)
            } else {
                continue;
            };

            let label = info
                .product_string()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default_name)
                .to_string();

            if let Some(ctrl) = existing.remove(&id) {
                discovered.push(DiscoveredDevice {
                    id: ctrl.id.clone(),
                    name: ctrl.name.clone(),
                    kind: "USB HID".to_string(),
                    online: true,
                    note: "Active direct USB stream".to_string(),
                });
                self.controllers.push(ctrl);
                continue;
            }

            let channel_slots = match family {
                Family::Nzxt { channels, .. } => channels as usize,
                Family::AsusAura => 3,
            };

            match info.open_device(api) {
                Ok(dev) => {
                    let _ = dev.set_blocking_mode(false);
                    init_controller(&dev, family);
                    discovered.push(DiscoveredDevice {
                        id: id.clone(),
                        name: label.clone(),
                        kind: "USB HID".to_string(),
                        online: true,
                        note: "Active direct USB stream".to_string(),
                    });
                    self.controllers.push(OpenHidController {
                        id,
                        name: label,
                        family,
                        dev,
                        last_sent: vec![(Vec::new(), None); channel_slots],
                        last_fan_rpms: [(0, 0); 8],
                        last_fan_rpm_len: 0,
                        consecutive_write_failures: 0,
                        last_error: None,
                    });
                }
                Err(e) => {
                    any_offline = true;
                    discovered.push(DiscoveredDevice {
                        id,
                        name: label,
                        kind: "USB HID".to_string(),
                        online: false,
                        note: format!("Busy or inaccessible ({e})"),
                    });
                }
            }
        }

        if !self.controllers.is_empty() || any_offline {
            self.ever_found_controller = true;
        }
        self.last_scan_had_offline = any_offline;
        discovered
    }

    fn write_zone_slices<'a>(
        &mut self,
        get_colors: impl Fn(usize) -> Option<&'a [[u8; 3]]>,
        get_order: impl Fn(usize) -> ColorOrder,
        zone_ids: &[String],
    ) {
        if self.controllers.is_empty() {
            return;
        }
        let now = Instant::now();
        // One map per channel count: hubs in the same rig can expose 0 to 6 RGB channels.
        let mut nzxt_maps: [Option<[Option<usize>; 8]>; 9] = [None; 9];
        let mut aura_map: Option<[Option<usize>; 8]> = None;

        for ctrl in &mut self.controllers {
            if ctrl.last_error.is_some() {
                continue;
            }
            let mut attempted = 0usize;
            let mut failed = 0usize;
            let mut last_err: Option<String> = None;

            match ctrl.family {
                Family::Nzxt { channels, .. } => {
                    let count = (channels as usize).min(8);
                    let map = *nzxt_maps[count].get_or_insert_with(|| {
                        resolve_family_channels(zone_ids, "nzxt-hub/ch", count)
                    });
                    for ch in 0..channels.min(8) {
                        let ch_idx = ch as usize;
                        let Some(zi) = map[ch_idx] else {
                            continue;
                        };
                        let Some(colors) = get_colors(zi) else {
                            continue;
                        };
                        if colors.is_empty() {
                            continue;
                        }
                        let order = get_order(zi);
                        if let Some((prev, Some(ts))) = ctrl.last_sent.get(ch_idx)
                            && prev.as_slice() == colors
                            && now.duration_since(*ts) < KEEPALIVE_INTERVAL
                        {
                            continue;
                        }
                        attempted += 1;
                        let mut write_err: Option<String> = None;
                        for_each_nzxt_stream_packet(colors, ch, order, |pkt| {
                            if let Err(e) = ctrl.dev.write(pkt) {
                                write_err = Some(e.to_string());
                                false
                            } else {
                                true
                            }
                        });
                        if let Some(err) = write_err {
                            failed += 1;
                            last_err = Some(err);
                            continue;
                        }
                        if let Some((prev, ts)) = ctrl.last_sent.get_mut(ch_idx) {
                            prev.clear();
                            prev.extend_from_slice(colors);
                            *ts = Some(now);
                        }
                    }
                }
                Family::AsusAura => {
                    let map = *aura_map
                        .get_or_insert_with(|| resolve_family_channels(zone_ids, "asus-aura/argb", 3));
                    for (idx, mapped) in map.iter().enumerate().take(3) {
                        let Some(zi) = *mapped else {
                            continue;
                        };
                        let Some(colors) = get_colors(zi) else {
                            continue;
                        };
                        if colors.is_empty() {
                            continue;
                        }
                        let order = get_order(zi);
                        if let Some((prev, Some(ts))) = ctrl.last_sent.get(idx)
                            && prev.as_slice() == colors
                            && now.duration_since(*ts) < KEEPALIVE_INTERVAL
                        {
                            continue;
                        }
                        attempted += 1;
                        let mut write_err: Option<String> = None;
                        for_each_aura_direct_packet(idx as u8, colors, order, |pkt| {
                            if let Err(e) = ctrl.dev.write(pkt) {
                                write_err = Some(e.to_string());
                                false
                            } else {
                                true
                            }
                        });
                        if let Some(err) = write_err {
                            failed += 1;
                            last_err = Some(err);
                            continue;
                        }
                        if let Some((prev, ts)) = ctrl.last_sent.get_mut(idx) {
                            prev.clear();
                            prev.extend_from_slice(colors);
                            *ts = Some(now);
                        }
                    }
                }
            }

            record_controller_write_outcome(
                attempted,
                failed,
                last_err,
                &mut ctrl.consecutive_write_failures,
                &mut ctrl.last_error,
            );
        }
    }

    /// Zero-allocation 30 FPS direct HID color writer using per-controller channel slots
    /// and stack-allocated HID packets.
    pub fn write_zone_colors(
        &mut self,
        zone_colors: &[Vec<[u8; 3]>],
        zone_orders: &[ColorOrder],
        zone_ids: &[String],
    ) {
        self.write_zone_slices(
            |zi| zone_colors.get(zi).map(Vec::as_slice),
            |zi| zone_orders.get(zi).copied().unwrap_or(ColorOrder::Rgb),
            zone_ids,
        );
    }

    /// Zero-allocation direct HID color writer reading straight from `ZoneFrame` slices.
    pub fn write_zone_frames_with_meta(
        &mut self,
        frames: &[ZoneFrame],
        zone_orders: &[ColorOrder],
        zone_ids: &[String],
    ) {
        self.write_zone_slices(
            |zi| frames.get(zi).map(|f| f.colors.as_slice()),
            |zi| zone_orders.get(zi).copied().unwrap_or(ColorOrder::Rgb),
            zone_ids,
        );
    }

    pub fn write_zone_frames(&mut self, frames: &[ZoneFrame], zones: &[ZoneConfig]) {
        if self.controllers.is_empty() {
            return;
        }
        let zone_ids: Vec<String> = zones.iter().map(|z| z.id.clone()).collect();
        self.write_zone_slices(
            |zi| frames.get(zi).map(|f| f.colors.as_slice()),
            |zi| zones.get(zi).map(|z| z.color_order).unwrap_or(ColorOrder::Rgb),
            &zone_ids,
        );
    }

    /// Last fan duty every hub controller acknowledged, if any.
    pub fn last_fan_duty(&self) -> Option<u8> {
        self.last_duty
    }

    pub fn write_fan_duty(&mut self, duty: u8) {
        let duty = duty.clamp(MIN_FAN_DUTY, 100);
        if self.last_duty == Some(duty) {
            return;
        }
        let mut any_sent = false;
        let mut any_failed = false;
        for ctrl in &mut self.controllers {
            if ctrl.last_error.is_some() {
                continue;
            }
            if let Family::Nzxt { fan_ports, .. } = ctrl.family
                && fan_ports > 0
            {
                let mut duties = [(0u8, 0u8); 8];
                let count = (fan_ports as usize).min(duties.len());
                for (p, slot) in duties[..count].iter_mut().enumerate() {
                    *slot = (p as u8, duty);
                }
                let pkt = nzxt_fan_packet(&duties[..count], fan_ports);
                if let Err(e) = ctrl.dev.write(&pkt) {
                    ctrl.last_error = Some(e.to_string());
                    any_failed = true;
                } else {
                    any_sent = true;
                }
            }
        }
        // Only remember the duty once every controller has it, so a failed one is retried.
        if any_sent && !any_failed {
            self.last_duty = Some(duty);
        }
    }

    /// Reads pending NZXT fan RPM HID reports into `out` and returns `true` only if `out`
    /// changed relative to its previous contents (zero heap allocations when unchanged).
    pub fn poll_fan_rpms_into(&mut self, out: &mut Vec<(String, u16)>) -> bool {
        if !self.has_fan_ports() {
            if out.is_empty() {
                return false;
            }
            out.clear();
            return true;
        }
        const FAN_LABELS: [&str; 8] = [
            "Fan 1", "Fan 2", "Fan 3", "Fan 4", "Fan 5", "Fan 6", "Fan 7", "Fan 8",
        ];
        let mut buf = [0u8; 64];
        let mut next = [("", 0u16); 16];
        let mut next_len = 0usize;

        for ctrl in &mut self.controllers {
            if let Family::Nzxt { fan_ports, .. } = ctrl.family
                && fan_ports > 0
                && ctrl.last_error.is_none()
            {
                for _ in 0..8 {
                    match ctrl.dev.read(&mut buf) {
                        Ok(n) if n >= 45 && buf[0] == 0x67 && buf[1] == 0x02 => {
                            ctrl.last_fan_rpm_len =
                                nzxt_parse_fans_into(&buf[..n], fan_ports as usize, &mut ctrl.last_fan_rpms)
                                    as u8;
                        }
                        Ok(0) | Err(_) => break,
                        Ok(_) => {}
                    }
                }
                let count = (ctrl.last_fan_rpm_len as usize).min(ctrl.last_fan_rpms.len());
                for (i, &(rpm, _)) in ctrl.last_fan_rpms[..count].iter().enumerate() {
                    if rpm > 0 && next_len < next.len() {
                        next[next_len] = (FAN_LABELS[i], rpm);
                        next_len += 1;
                    }
                }
            }
        }

        let same = out.len() == next_len
            && out
                .iter()
                .zip(next[..next_len].iter())
                .all(|((cur_name, cur_rpm), &(label, rpm))| cur_name == label && *cur_rpm == rpm);
        if same {
            return false;
        }

        out.truncate(next_len);
        for (i, &(label, rpm)) in next[..next_len].iter().enumerate() {
            if let Some(slot) = out.get_mut(i) {
                if slot.0 != label {
                    slot.0.clear();
                    slot.0.push_str(label);
                }
                slot.1 = rpm;
            } else {
                out.push((label.to_string(), rpm));
            }
        }
        true
    }

    pub fn poll_fan_rpms(&mut self) -> Vec<(String, u16)> {
        let mut out = Vec::new();
        let _ = self.poll_fan_rpms_into(&mut out);
        out
    }

    pub fn blackout(&mut self) {
        let dark = [[0u8; 3]; 40];
        for ctrl in &mut self.controllers {
            if ctrl.last_error.is_some() {
                continue;
            }
            match ctrl.family {
                Family::Nzxt { channels, .. } => {
                    for ch in 0..channels {
                        for_each_nzxt_stream_packet(&dark, ch, ColorOrder::Grb, |pkt| {
                            let _ = ctrl.dev.write(pkt);
                            true
                        });
                    }
                }
                Family::AsusAura => {
                    for ch in 0..3 {
                        for_each_aura_direct_packet(ch, &dark, ColorOrder::Rgb, |pkt| {
                            let _ = ctrl.dev.write(pkt);
                            true
                        });
                    }
                }
            }
        }
    }
}

impl Default for HidOutputManager {
    fn default() -> Self {
        Self::new()
    }
}

fn nzxt_spec(pid: u16) -> Option<(u8, u8)> {
    match pid {
        0x2022 => Some((5, 5)),
        0x2006 | 0x200D | 0x200F | 0x2009 | 0x200E | 0x2010 => Some((2, 3)),
        0x2001 => Some((4, 0)),
        0x2002 => Some((2, 0)),
        0x2020 => Some((6, 3)),
        0x2011 | 0x2019 | 0x201F => Some((0, 3)),
        _ => None,
    }
}

fn init_controller(dev: &hidapi::HidDevice, family: Family) {
    match family {
        Family::Nzxt { fan_ports, .. } => {
            if fan_ports > 0 {
                let mut pkt1 = [0u8; 64];
                pkt1[0] = 0x60;
                pkt1[1] = 0x03;
                let _ = dev.write(&pkt1);

                let mut pkt2 = [0u8; 64];
                pkt2[..8].copy_from_slice(&[0x60, 0x02, 0x01, 0xE8, 3, 0x01, 0xE8, 3]);
                let _ = dev.write(&pkt2);
            }
        }
        Family::AsusAura => {
            let mut pkt_init = [0u8; 65];
            pkt_init[..5].copy_from_slice(&[0xEC, 0x52, 0x53, 0x00, 0x01]);
            let _ = dev.write(&pkt_init);
            for ch in 0..=4u8 {
                let mut pkt_dir = [0u8; 65];
                pkt_dir[..6].copy_from_slice(&[0xEC, 0x35, ch, 0x00, 0x00, 0xFF]);
                let _ = dev.write(&pkt_dir);
            }
        }
    }
}

/// Scans USB HID for supported NZXT and ASUS controllers without failing if none are attached.
pub fn scan_hid_devices() -> Vec<DiscoveredDevice> {
    let mut mgr = HidOutputManager::new();
    mgr.rescan()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nzxt_packets_send_grb_on_the_wire_and_append_commit() {
        // A stock (RGB) zone goes out green-first, because that is what the hub expects.
        let pkts = nzxt_stream_packets(&[[255, 10, 20]], 2, ColorOrder::Rgb);
        assert_eq!(pkts.len(), 2);
        assert_eq!(pkts[0][0..4], [0x22, 0x10, 1 << 2, 0x00]);
        assert_eq!(pkts[0][4..7], [10, 255, 20]);
        assert_eq!(pkts[1][0..3], [0x22, 0xA0, 1 << 2]);
        // The zone order corrects on top of the hub's own order: GRB LEDs cancel the swap.
        let pkts = nzxt_stream_packets(&[[255, 10, 20]], 2, ColorOrder::Grb);
        assert_eq!(pkts[0][4..7], [255, 10, 20]);
    }

    #[test]
    fn channels_follow_zone_ids_not_list_position() {
        let ids: Vec<String> = ["asus-aura/argb1", "asus-aura/argb2", "nzxt-hub/ch2", "nzxt-hub/ch1"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(zone_for_channel(&ids, "nzxt-hub/ch", 0), Some(3));
        assert_eq!(zone_for_channel(&ids, "nzxt-hub/ch", 1), Some(2));
        assert_eq!(zone_for_channel(&ids, "nzxt-hub/ch", 2), None);
        assert_eq!(zone_for_channel(&ids, "asus-aura/argb", 1), Some(1));
        // Hand-built rigs without any hub ids keep positional mapping.
        let plain: Vec<String> = vec!["front-intake".into(), "psu-strip".into()];
        assert_eq!(zone_for_channel(&plain, "nzxt-hub/ch", 1), Some(1));
        assert_eq!(zone_for_channel(&plain, "nzxt-hub/ch", 2), None);
    }

    #[test]
    fn nzxt_fan_packet_sets_mask_and_duties() {
        let pkt = nzxt_fan_packet(&[(0, 45), (3, 80)], 5);
        assert_eq!(pkt[0..3], [0x62, 0x01, 0b01001]);
        assert_eq!(pkt[3], 45);
        assert_eq!(pkt[6], 80);
    }

    #[test]
    fn aura_direct_packets_chunk_twenty_leds_and_apply_last() {
        let colors = vec![[10, 20, 30]; 25];
        let pkts = aura_direct_packets(1, &colors, ColorOrder::Rgb);
        assert_eq!(pkts.len(), 2);
        assert_eq!(pkts[0][0..5], [0xEC, 0x40, 0x01, 0, 20]);
        assert_eq!(pkts[1][0..5], [0xEC, 0x40, 0x81, 20, 5]);
    }

    #[test]
    fn hid_manager_starts_unhealthy_until_devices_discovered_and_handles_empty_writes() {
        let mut mgr = HidOutputManager::new();
        assert!(!mgr.is_healthy());
        assert!(!mgr.has_error());
        assert!(!mgr.needs_fast_rescan());
        // Writing zone colors with no controllers is a zero-cost no-op
        mgr.write_zone_colors(&[vec![[224, 122, 71]; 8]], &[ColorOrder::Rgb], &["z".to_string()]);
        let mut rpms = Vec::new();
        assert!(!mgr.poll_fan_rpms_into(&mut rpms));
        assert!(rpms.is_empty());
    }

    #[test]
    fn nzxt_fan_packet_enforces_min_fan_duty_floor_and_upper_bound() {
        let pkt = nzxt_fan_packet(&[(0, 0), (1, 10), (2, 19), (3, 55), (4, 150)], 5);
        assert_eq!(pkt[2], 0b11111);
        assert_eq!(pkt[3], MIN_FAN_DUTY);
        assert_eq!(pkt[4], MIN_FAN_DUTY);
        assert_eq!(pkt[5], MIN_FAN_DUTY);
        assert_eq!(pkt[6], 55);
        assert_eq!(pkt[7], 100);
    }

    #[test]
    fn controller_write_outcome_tolerates_partial_and_transient_errors_before_marking_error() {
        let mut consecutive = 0u8;
        let mut err: Option<String> = None;

        // Partial channel error (1 of 4 failed): controller stays active and consecutive resets
        record_controller_write_outcome(4, 1, Some("ch0 glitch".into()), &mut consecutive, &mut err);
        assert!(err.is_none());
        assert_eq!(consecutive, 0);

        // Single-channel transient error: 1st failure retries on next frame instead of wedging
        record_controller_write_outcome(1, 1, Some("transient".into()), &mut consecutive, &mut err);
        assert!(err.is_none());
        assert_eq!(consecutive, 1);

        // Next frame succeeds: clears streak
        record_controller_write_outcome(1, 0, None, &mut consecutive, &mut err);
        assert!(err.is_none());
        assert_eq!(consecutive, 0);

        // Two consecutive single-channel failures mark controller for rescan
        record_controller_write_outcome(1, 1, Some("err 1".into()), &mut consecutive, &mut err);
        assert!(err.is_none());
        record_controller_write_outcome(1, 1, Some("err 2".into()), &mut consecutive, &mut err);
        assert_eq!(err.as_deref(), Some("err 2"));

        // Multi-channel total disconnect (all 3 channels fail in one frame) marks error immediately
        let mut c2 = 0u8;
        let mut e2: Option<String> = None;
        record_controller_write_outcome(3, 3, Some("unplugged".into()), &mut c2, &mut e2);
        assert_eq!(e2.as_deref(), Some("unplugged"));
    }

    #[test]
    fn needs_fast_rescan_only_triggers_on_offline_error_or_dropped_controllers() {
        let mut mgr = HidOutputManager::new();
        // Rig with no HID controllers ever detected should NOT pin rescans to 10s forever
        assert!(!mgr.needs_fast_rescan());

        // Offline/inaccessible HID device on scan -> fast retry
        mgr.last_scan_had_offline = true;
        assert!(mgr.needs_fast_rescan());

        // Previously detected controller later disappeared -> fast retry
        mgr.last_scan_had_offline = false;
        mgr.ever_found_controller = true;
        assert!(mgr.needs_fast_rescan());
    }
}
