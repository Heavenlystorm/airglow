//! USB HID packet builders, device discovery, and active output writer for NZXT HUE 2 and ASUS Aura USB.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::config::{ColorOrder, MIN_FAN_DUTY, ZoneConfig};
use crate::engine::ZoneFrame;

pub const NZXT_VID: u16 = 0x1E71;
pub const NZXT_CONTROL_HUB_PID: u16 = 0x2022;
pub const ASUS_VID: u16 = 0x0B05;
pub const ASUS_AURA_19AF_PID: u16 = 0x19AF;
pub const ASUS_AURA_USAGE_PAGE: u16 = 0xFF72;
pub const ASUS_AURA_USAGE: u16 = 0x00A1;
pub const NZXT_MAX_LEDS: usize = 40;
pub const ASUS_AURA_MAX_LEDS: usize = 255;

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

/// True when a zone ID carries an explicit hardware-family namespace (`nzxt-hub/`, `asus-aura/`,
/// or `openrgb:`). Legacy hand-authored or sample zone IDs (e.g. `front-intake`, `strip-1`) do not.
#[inline]
pub(crate) fn is_hardware_namespaced_zone_id(id: &str) -> bool {
    id.starts_with("nzxt-hub/")
        || id.starts_with("asus-aura/")
        || id.starts_with("openrgb:")
}

/// Index of the zone that drives hardware channel `ch` (0-based) of a controller family.
/// Zones are matched by id (`nzxt-hub/ch3`, `asus-aura/argb2`) so a reordered, disabled or
/// extended zone list can no longer shift colours onto the wrong header. Configs with no
/// id for the family at all (hand-built rigs) keep the old positional mapping ONLY onto legacy
/// un-namespaced zone IDs (never hijacking another hardware family or dismissed controller).
#[cfg(test)]
fn zone_for_channel(zone_ids: &[String], prefix: &str, ch: usize) -> Option<usize> {
    if ch >= 8 {
        return None;
    }
    resolve_family_channels_with_dismissed(zone_ids, &[], prefix, 8)[ch]
}

/// Resolves up to 8 hardware channels to zone indices in a single zero-allocation pass.
/// Positional fallback when `!any_family` is strictly limited to legacy un-namespaced zone IDs
/// and skipped whenever the user explicitly dismissed any zone belonging to `prefix`.
fn resolve_family_channels_with_dismissed(
    zone_ids: &[String],
    dismissed_ids: &[String],
    prefix: &str,
    count: usize,
) -> [Option<usize>; 8] {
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
    let family_dismissed = dismissed_ids.iter().any(|d| d.starts_with(prefix));
    if !any_family && !family_dismissed {
        for (ch, slot) in map.iter_mut().take(limit).enumerate() {
            if let Some(id) = zone_ids.get(ch)
                && !is_hardware_namespaced_zone_id(id)
            {
                *slot = Some(ch);
            }
        }
    }
    map
}

#[cfg(test)]
fn resolve_family_channels(zone_ids: &[String], prefix: &str, count: usize) -> [Option<usize>; 8] {
    resolve_family_channels_with_dismissed(zone_ids, &[], prefix, count)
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
    if channel >= 8 {
        return;
    }
    let total = colors.len().min(NZXT_MAX_LEDS);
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

pub fn nzxt_fan_packet_with_floor(duties: &[(u8, u8)], ports: u8, min_duty: u8) -> [u8; 64] {
    let floor = min_duty.min(MIN_FAN_DUTY);
    let ports = ports.min(8);
    let mut pkt = [0u8; 64];
    pkt[0] = 0x62;
    pkt[1] = 0x01;
    for &(port, duty) in duties {
        if port < ports {
            pkt[2] |= 1 << port;
            pkt[3 + port as usize] = duty.clamp(floor, 100);
        }
    }
    pkt
}

pub fn nzxt_fan_packet(duties: &[(u8, u8)], ports: u8) -> [u8; 64] {
    nzxt_fan_packet_with_floor(duties, ports, MIN_FAN_DUTY)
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
    let limit = ports.min(8);
    let mut out = Vec::with_capacity(limit);
    for i in 0..limit {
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
/// Caps LEDs at `ASUS_AURA_MAX_LEDS` (255) so the 8-bit `sent` offset byte never wraps around.
fn for_each_aura_direct_packet(
    channel: u8,
    colors: &[[u8; 3]],
    order: ColorOrder,
    mut emit: impl FnMut(&[u8; 65]) -> bool,
) {
    let total = colors.len().min(ASUS_AURA_MAX_LEDS);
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
    let clamped = colors.len().min(ASUS_AURA_MAX_LEDS);
    let mut packets = Vec::with_capacity(clamped.div_ceil(20));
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
    /// Controller capabilities, independent of whether we could open it.
    pub rgb_channels: u8,
    pub fan_ports: u8,
    pub online: bool,
    pub note: String,
}

/// Rich controller topology reported by `HidOutputManager` for hardware zone synthesis and
/// OpenRGB HID deduplication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidControllerSpec {
    pub id: String,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub rgb_channels: u8,
    pub fan_ports: u8,
    pub online: bool,
    pub is_nzxt: bool,
    pub is_asus_aura: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Nzxt { channels: u8, fan_ports: u8 },
    AsusAura,
}

impl Family {
    fn rgb_channels(self) -> u8 {
        match self {
            Self::Nzxt { channels, .. } => channels,
            Self::AsusAura => 3,
        }
    }
}

fn is_asus_aura_pid(pid: u16) -> bool {
    matches!(
        pid,
        0x19AF | 0x18F3 | 0x1939 | 0x1AA6 | 0x1BED | 0x1872 | 0x18A3 | 0x18A5 | 0x1867 | 0x1876
    )
}

/// Returns `true` when a USB HID interface matches an ASUS Aura motherboard controller.
/// Matches by vendor-defined HID `usage_page == 0xFF72` (preferring `usage == 0x00A1`) rather
/// than hardcoding `interface_number == 2`, so single-interface boards (`interface_number == -1`
/// on Windows hidapi) and `MI_00`/`MI_01` boards are detected reliably.
fn is_asus_aura_hid(
    vid: u16,
    pid: u16,
    usage_page: u16,
    usage: u16,
    interface_number: i32,
) -> bool {
    if vid != ASUS_VID || !is_asus_aura_pid(pid) {
        return false;
    }
    if usage_page == ASUS_AURA_USAGE_PAGE {
        return usage == ASUS_AURA_USAGE || usage == 0x0001 || usage == 0;
    }
    // Fallback only when the OS/hidapi did not populate usage_page (0).
    usage_page == 0 && (interface_number == 2 || interface_number == -1)
}

/// Strips trailing Windows HID collection suffixes (`&col01`, `&col02`) so multiple top-level
/// collections on the same USB interface group together cleanly during deduplication.
fn physical_hid_key(path: &str) -> &str {
    let bytes = path.as_bytes();
    for i in 0..bytes.len().saturating_sub(4) {
        if bytes[i] == b'&'
            && bytes[i + 1].eq_ignore_ascii_case(&b'c')
            && bytes[i + 2].eq_ignore_ascii_case(&b'o')
            && bytes[i + 3].eq_ignore_ascii_case(&b'l')
        {
            return &path[..i];
        }
    }
    path
}

fn fnv1a_16(s: &str) -> u16 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in s.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    ((h >> 16) ^ (h & 0xFFFF)) as u16
}

fn clean_serial_suffix(serial: Option<&str>) -> Option<String> {
    let raw = serial?.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    let keep = cleaned.len().min(8);
    Some(cleaned[cleaned.len() - keep..].to_string())
}

/// Assigns stable unique controller IDs across discovered HID entries. A lone controller keeps
/// its classic `base_id` (`nzxt-2022`, `asus-19af`); duplicate identical controllers receive a
/// deterministic serial or path-hash suffix so `HashMap` lookups never drop one.
fn assign_unique_controller_ids(items: &[(String, Option<String>, String)]) -> Vec<String> {
    let mut base_counts: HashMap<&str, usize> = HashMap::new();
    for (base_id, _, _) in items {
        *base_counts.entry(base_id.as_str()).or_insert(0) += 1;
    }
    let mut used: HashMap<String, usize> = HashMap::new();
    items
        .iter()
        .map(|(base_id, serial, path)| {
            let candidate = if base_counts.get(base_id.as_str()).copied().unwrap_or(0) <= 1 {
                base_id.clone()
            } else if let Some(ser) = clean_serial_suffix(serial.as_deref()) {
                format!("{base_id}-{ser}")
            } else {
                format!("{base_id}-{:04x}", fnv1a_16(path))
            };
            let entry = used.entry(candidate.clone()).or_insert(0);
            *entry += 1;
            if *entry == 1 {
                candidate
            } else {
                format!("{candidate}-{:04x}", fnv1a_16(path))
            }
        })
        .collect()
}

fn controller_online_note(family: Family) -> String {
    match family {
        Family::Nzxt {
            channels: 0,
            fan_ports,
        } if fan_ports > 0 => {
            "Fan control only (RGB protocol unsupported on this hub revision)".to_string()
        }
        _ => "Active direct USB stream".to_string(),
    }
}

#[inline]
fn channel_frame_unchanged(
    prev: &[[u8; 3]],
    prev_order: Option<ColorOrder>,
    prev_ts: Option<Instant>,
    next: &[[u8; 3]],
    next_order: ColorOrder,
    now: Instant,
) -> bool {
    prev_order == Some(next_order)
        && prev_ts.is_some_and(|ts| now.duration_since(ts) < KEEPALIVE_INTERVAL)
        && prev == next
}

type LastSentChannel = (Vec<[u8; 3]>, Option<ColorOrder>, Option<Instant>);

struct OpenHidController {
    id: String,
    path: String,
    vid: u16,
    pid: u16,
    name: String,
    family: Family,
    dev: hidapi::HidDevice,
    last_sent: Vec<LastSentChannel>,
    max_leds_written: Vec<usize>,
    active_leds_written: Vec<usize>,
    last_fan_rpms: [(u16, u8); 8],
    last_fan_rpm_len: u8,
    ever_spun_mask: u8,
    consecutive_write_failures: u8,
    consecutive_fan_write_failures: u8,
    consecutive_read_failures: u8,
    last_error: Option<String>,
}

/// Prepares the RGB slice to transmit for one hardware channel, zero-padding/blacking out
/// trailing LEDs once whenever the mapped LED count shrinks below `prev_active` or unmaps (`None`).
/// Returns `Some((wire_colors, next_active_leds))` when a write is required, or `None` when the
/// channel is already dark and unmapped.
#[inline]
fn prepare_channel_colors_with_tail_clear<'a>(
    colors: Option<&'a [[u8; 3]]>,
    prev_active: usize,
    max_cap: usize,
    pad_buf: &'a mut [[u8; 3]],
) -> Option<(&'a [[u8; 3]], usize)> {
    let cur_len = colors.map_or(0, |c| c.len().min(max_cap));
    if cur_len == 0 {
        if prev_active == 0 {
            return None;
        }
        let clear_len = prev_active.min(max_cap);
        pad_buf[..clear_len].fill([0, 0, 0]);
        return Some((&pad_buf[..clear_len], 0));
    }
    let slice = &colors?[..cur_len];
    if cur_len < prev_active {
        let send_len = prev_active.min(max_cap);
        pad_buf[..cur_len].copy_from_slice(slice);
        pad_buf[cur_len..send_len].fill([0, 0, 0]);
        Some((&pad_buf[..send_len], cur_len))
    } else {
        Some((slice, cur_len))
    }
}

/// Returns a unique human-readable label for 0-based `port_idx` across multiple hubs.
/// The first hub reporting `port_idx` keeps `"Fan 1"`..`"Fan 8"`; subsequent hubs receive
/// `"Fan 1 #2"`, `"Fan 1 #3"`, etc. so multi-hub tachometers never collide.
#[inline]
fn deduped_fan_port_label(port_idx: usize, occurrence: u8) -> &'static str {
    const OCC_0: [&str; 8] = [
        "Fan 1", "Fan 2", "Fan 3", "Fan 4", "Fan 5", "Fan 6", "Fan 7", "Fan 8",
    ];
    const OCC_1: [&str; 8] = [
        "Fan 1 #2", "Fan 2 #2", "Fan 3 #2", "Fan 4 #2", "Fan 5 #2", "Fan 6 #2", "Fan 7 #2",
        "Fan 8 #2",
    ];
    const OCC_2: [&str; 8] = [
        "Fan 1 #3", "Fan 2 #3", "Fan 3 #3", "Fan 4 #3", "Fan 5 #3", "Fan 6 #3", "Fan 7 #3",
        "Fan 8 #3",
    ];
    const OCC_3: [&str; 8] = [
        "Fan 1 #4", "Fan 2 #4", "Fan 3 #4", "Fan 4 #4", "Fan 5 #4", "Fan 6 #4", "Fan 7 #4",
        "Fan 8 #4",
    ];
    let p = port_idx.min(7);
    match occurrence {
        0 => OCC_0[p],
        1 => OCC_1[p],
        2 => OCC_2[p],
        _ => OCC_3[p],
    }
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

/// Requires at least 2 consecutive fan-duty HID write errors before disabling the controller
/// handle, matching RGB slice writes and RPM polling tolerance for transient USB hiccups.
fn record_fan_write_outcome(
    err: Option<String>,
    consecutive_failures: &mut u8,
    ctrl_error: &mut Option<String>,
) -> bool {
    if let Some(msg) = err {
        *consecutive_failures = consecutive_failures.saturating_add(1);
        if *consecutive_failures >= 2 {
            *ctrl_error = Some(msg);
        }
        false
    } else {
        *consecutive_failures = 0;
        true
    }
}

pub struct HidOutputManager {
    api: Option<hidapi::HidApi>,
    controllers: Vec<OpenHidController>,
    last_specs: Vec<HidControllerSpec>,
    last_duty: Option<u8>,
    last_ack_duty: Option<u8>,
    last_scan_had_offline: bool,
    ever_found_controller: bool,
}

impl HidOutputManager {
    pub fn new() -> Self {
        Self {
            api: None,
            controllers: Vec::new(),
            last_specs: Vec::new(),
            last_duty: None,
            last_ack_duty: None,
            last_scan_had_offline: false,
            ever_found_controller: false,
        }
    }

    /// USB `(vid, pid)` pairs for every currently discovered native HID controller that actively
    /// drives RGB channels (`rgb_channels > 0`). Fan-only hubs (`0x2011`/`0x2019`/`0x201F`) are
    /// excluded so OpenRGB can still drive their LEDs without being blocked by HID deduplication.
    pub fn active_vid_pids(&self) -> Vec<(u16, u16)> {
        let mut out = Vec::with_capacity(self.controllers.len());
        for c in &self.controllers {
            if c.last_error.is_none()
                && c.family.rgb_channels() > 0
                && !out.contains(&(c.vid, c.pid))
            {
                out.push((c.vid, c.pid));
            }
        }
        out
    }

    /// Detailed topology of all HID controllers seen in the latest `rescan()`.
    pub fn controller_specs(&self) -> &[HidControllerSpec] {
        &self.last_specs
    }

    /// Re-sends hardware initialization / Direct-mode enable packets to every surviving open HID
    /// controller and invalidates cached frames/duties. Call after Windows sleep/resume so ASUS
    /// Aura boards and NZXT hubs never remain stuck in hardware rainbow or firmware fan curves.
    pub fn reinit_all_direct_mode(&mut self) {
        self.last_duty = None;
        for ctrl in &mut self.controllers {
            if ctrl.last_error.is_some() {
                continue;
            }
            init_controller(&ctrl.dev, ctrl.family);
            for slot in &mut ctrl.last_sent {
                slot.1 = None;
                slot.2 = None;
            }
        }
    }

    /// Returns port-indexed RPMs `(port_index_0based, rpm)` for all active or previously-spinning
    /// NZXT hub fan ports, preserving `0 RPM` readings so fan Auto-Tune can detect hub stalls.
    pub fn fan_port_rpms(&self) -> Vec<(u8, u16)> {
        let mut out = Vec::new();
        for ctrl in &self.controllers {
            if let Family::Nzxt { fan_ports, .. } = ctrl.family
                && fan_ports > 0
                && ctrl.last_error.is_none()
            {
                let count = (ctrl.last_fan_rpm_len as usize).min(ctrl.last_fan_rpms.len());
                for (i, &(rpm, _)) in ctrl.last_fan_rpms[..count].iter().enumerate() {
                    if rpm > 0 || (ctrl.ever_spun_mask & (1u8 << i)) != 0 {
                        out.push((i as u8, rpm));
                    }
                }
            }
        }
        out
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

        // Key surviving open controllers by unique OS HID path (never by PID-only id) so two
        // identical NZXT hubs or multi-collection interfaces never overwrite each other.
        let mut existing: HashMap<String, OpenHidController> = self
            .controllers
            .drain(..)
            .filter(|c| c.last_error.is_none())
            .map(|c| (c.path.clone(), c))
            .collect();

        struct Candidate<'a> {
            info: &'a hidapi::DeviceInfo,
            path: String,
            vid: u16,
            pid: u16,
            base_id: String,
            serial: Option<String>,
            label: String,
            family: Family,
            priority: u8,
        }

        let mut candidates: Vec<Candidate<'_>> = Vec::new();
        let mut asus_phys_slot: HashMap<(u16, u16, String), usize> = HashMap::new();

        for info in api.device_list() {
            let vid = info.vendor_id();
            let pid = info.product_id();
            let (base_id, default_name, family, priority) = if vid == NZXT_VID
                && let Some((ch, fans)) = nzxt_spec(pid)
            {
                (
                    format!("nzxt-{pid:04x}"),
                    "NZXT HUE 2 Controller",
                    Family::Nzxt {
                        channels: ch,
                        fan_ports: fans,
                    },
                    2u8,
                )
            } else if is_asus_aura_hid(
                vid,
                pid,
                info.usage_page(),
                info.usage(),
                info.interface_number(),
            ) {
                let prio = if info.usage_page() == ASUS_AURA_USAGE_PAGE
                    && info.usage() == ASUS_AURA_USAGE
                {
                    3u8
                } else if info.usage_page() == ASUS_AURA_USAGE_PAGE {
                    2u8
                } else {
                    1u8
                };
                (
                    format!("asus-{pid:04x}"),
                    "ASUS Aura USB",
                    Family::AsusAura,
                    prio,
                )
            } else {
                continue;
            };

            let path = info.path().to_string_lossy().into_owned();
            let serial = info.serial_number().map(str::to_string);
            let label = info
                .product_string()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(default_name)
                .to_string();

            let cand = Candidate {
                info,
                path,
                vid,
                pid,
                base_id,
                serial,
                label,
                family,
                priority,
            };

            if matches!(family, Family::AsusAura) {
                let phys_key = (
                    vid,
                    pid,
                    physical_hid_key(&cand.path).to_ascii_lowercase(),
                );
                if let Some(&slot) = asus_phys_slot.get(&phys_key) {
                    if cand.priority > candidates[slot].priority {
                        candidates[slot] = cand;
                    }
                    continue;
                }
                asus_phys_slot.insert(phys_key, candidates.len());
            }
            candidates.push(cand);
        }

        let id_inputs: Vec<(String, Option<String>, String)> = candidates
            .iter()
            .map(|c| (c.base_id.clone(), c.serial.clone(), c.path.clone()))
            .collect();
        let assigned_ids = assign_unique_controller_ids(&id_inputs);

        let mut discovered = Vec::new();
        let mut specs = Vec::new();
        let mut any_offline = false;

        for (cand, id) in candidates.into_iter().zip(assigned_ids) {
            let (rgb_channels, fan_ports, is_nzxt, is_asus_aura) = match cand.family {
                Family::Nzxt {
                    channels,
                    fan_ports,
                } => (channels, fan_ports, true, false),
                Family::AsusAura => (3, 0, false, true),
            };

            if let Some(mut ctrl) = existing.remove(&cand.path) {
                ctrl.id = id;
                let note = controller_online_note(ctrl.family);
                discovered.push(DiscoveredDevice {
                    id: ctrl.id.clone(),
                    name: ctrl.name.clone(),
                    kind: "USB HID".to_string(),
                    rgb_channels,
                    fan_ports,
                    online: true,
                    note,
                });
                specs.push(HidControllerSpec {
                    id: ctrl.id.clone(),
                    name: ctrl.name.clone(),
                    vid: ctrl.vid,
                    pid: ctrl.pid,
                    rgb_channels,
                    fan_ports,
                    online: true,
                    is_nzxt,
                    is_asus_aura,
                });
                self.controllers.push(ctrl);
                continue;
            }

            let channel_slots = rgb_channels as usize;
            let default_clear_leds = if is_asus_aura { 120 } else { NZXT_MAX_LEDS };

            match cand.info.open_device(api) {
                Ok(dev) => {
                    let _ = dev.set_blocking_mode(false);
                    init_controller(&dev, cand.family);
                    let note = controller_online_note(cand.family);
                    discovered.push(DiscoveredDevice {
                        id: id.clone(),
                        name: cand.label.clone(),
                        kind: "USB HID".to_string(),
                        rgb_channels,
                        fan_ports,
                        online: true,
                        note,
                    });
                    specs.push(HidControllerSpec {
                        id: id.clone(),
                        name: cand.label.clone(),
                        vid: cand.vid,
                        pid: cand.pid,
                        rgb_channels,
                        fan_ports,
                        online: true,
                        is_nzxt,
                        is_asus_aura,
                    });
                    self.controllers.push(OpenHidController {
                        id,
                        path: cand.path,
                        vid: cand.vid,
                        pid: cand.pid,
                        name: cand.label,
                        family: cand.family,
                        dev,
                        last_sent: vec![(Vec::new(), None, None); channel_slots],
                        max_leds_written: vec![default_clear_leds; channel_slots],
                        active_leds_written: vec![0; channel_slots],
                        last_fan_rpms: [(0, 0); 8],
                        last_fan_rpm_len: 0,
                        ever_spun_mask: 0,
                        consecutive_write_failures: 0,
                        consecutive_fan_write_failures: 0,
                        consecutive_read_failures: 0,
                        last_error: None,
                    });
                }
                Err(e) => {
                    any_offline = true;
                    discovered.push(DiscoveredDevice {
                        id: id.clone(),
                        name: cand.label.clone(),
                        kind: "USB HID".to_string(),
                        rgb_channels,
                        fan_ports,
                        online: false,
                        note: format!("Busy or inaccessible ({e})"),
                    });
                    specs.push(HidControllerSpec {
                        id,
                        name: cand.label,
                        vid: cand.vid,
                        pid: cand.pid,
                        rgb_channels,
                        fan_ports,
                        online: false,
                        is_nzxt,
                        is_asus_aura,
                    });
                }
            }
        }

        if !self.controllers.is_empty() || any_offline {
            self.ever_found_controller = true;
        }
        if !self.has_fan_ports() {
            self.last_ack_duty = None;
        }
        self.last_scan_had_offline = any_offline;
        self.last_specs = specs;
        discovered
    }

    fn write_zone_slices<'a>(
        &mut self,
        get_colors: impl Fn(usize) -> Option<&'a [[u8; 3]]>,
        get_order: impl Fn(usize) -> ColorOrder,
        zone_ids: &[String],
        dismissed_ids: &[String],
    ) {
        if self.controllers.is_empty() {
            return;
        }
        let now = Instant::now();
        // One map per channel count: hubs in the same rig can expose 0 to 6 RGB channels.
        let mut nzxt_maps: [Option<[Option<usize>; 8]>; 9] = [None; 9];
        let mut aura_map: Option<[Option<usize>; 8]> = None;
        let mut nzxt_pad = [[0u8; 3]; NZXT_MAX_LEDS];
        let mut aura_pad = [[0u8; 3]; ASUS_AURA_MAX_LEDS];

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
                        resolve_family_channels_with_dismissed(
                            zone_ids,
                            dismissed_ids,
                            "nzxt-hub/ch",
                            count,
                        )
                    });
                    for ch in 0..channels.min(8) {
                        let ch_idx = ch as usize;
                        let prev_active =
                            ctrl.active_leds_written.get(ch_idx).copied().unwrap_or(0);
                        let mapped_zi = map[ch_idx];
                        let raw_colors = mapped_zi.and_then(&get_colors);
                        let order = mapped_zi.map(&get_order).unwrap_or(ColorOrder::Rgb);
                        let Some((wire_colors, next_active)) =
                            prepare_channel_colors_with_tail_clear(
                                raw_colors,
                                prev_active,
                                NZXT_MAX_LEDS,
                                &mut nzxt_pad,
                            )
                        else {
                            continue;
                        };
                        if next_active > 0
                            && next_active == prev_active
                            && let Some((prev, prev_order, prev_ts)) = ctrl.last_sent.get(ch_idx)
                            && channel_frame_unchanged(
                                prev.as_slice(),
                                *prev_order,
                                *prev_ts,
                                wire_colors,
                                order,
                                now,
                            )
                        {
                            continue;
                        }
                        attempted += 1;
                        let mut write_err: Option<String> = None;
                        for_each_nzxt_stream_packet(wire_colors, ch, order, |pkt| {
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
                        if let Some(act_w) = ctrl.active_leds_written.get_mut(ch_idx) {
                            *act_w = next_active;
                        }
                        if let Some(max_w) = ctrl.max_leds_written.get_mut(ch_idx) {
                            *max_w = (*max_w).max(wire_colors.len().min(NZXT_MAX_LEDS));
                        }
                        if let Some((prev, prev_order, ts)) = ctrl.last_sent.get_mut(ch_idx) {
                            prev.clear();
                            if next_active > 0 {
                                prev.extend_from_slice(&wire_colors[..next_active]);
                                *prev_order = Some(order);
                                *ts = Some(now);
                            } else {
                                *prev_order = None;
                                *ts = None;
                            }
                        }
                    }
                }
                Family::AsusAura => {
                    let map = *aura_map.get_or_insert_with(|| {
                        resolve_family_channels_with_dismissed(
                            zone_ids,
                            dismissed_ids,
                            "asus-aura/argb",
                            3,
                        )
                    });
                    for (idx, mapped) in map.iter().enumerate().take(3) {
                        let prev_active = ctrl.active_leds_written.get(idx).copied().unwrap_or(0);
                        let mapped_zi = *mapped;
                        let raw_colors = mapped_zi.and_then(&get_colors);
                        let order = mapped_zi.map(&get_order).unwrap_or(ColorOrder::Rgb);
                        let Some((wire_colors, next_active)) =
                            prepare_channel_colors_with_tail_clear(
                                raw_colors,
                                prev_active,
                                ASUS_AURA_MAX_LEDS,
                                &mut aura_pad,
                            )
                        else {
                            continue;
                        };
                        if next_active > 0
                            && next_active == prev_active
                            && let Some((prev, prev_order, prev_ts)) = ctrl.last_sent.get(idx)
                            && channel_frame_unchanged(
                                prev.as_slice(),
                                *prev_order,
                                *prev_ts,
                                wire_colors,
                                order,
                                now,
                            )
                        {
                            continue;
                        }
                        attempted += 1;
                        let mut write_err: Option<String> = None;
                        for_each_aura_direct_packet(idx as u8, wire_colors, order, |pkt| {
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
                        if let Some(act_w) = ctrl.active_leds_written.get_mut(idx) {
                            *act_w = next_active;
                        }
                        if let Some(max_w) = ctrl.max_leds_written.get_mut(idx) {
                            *max_w = (*max_w).max(wire_colors.len().min(ASUS_AURA_MAX_LEDS));
                        }
                        if let Some((prev, prev_order, ts)) = ctrl.last_sent.get_mut(idx) {
                            prev.clear();
                            if next_active > 0 {
                                prev.extend_from_slice(&wire_colors[..next_active]);
                                *prev_order = Some(order);
                                *ts = Some(now);
                            } else {
                                *prev_order = None;
                                *ts = None;
                            }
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
            &[],
        );
    }

    /// Zero-allocation direct HID color writer reading straight from `ZoneFrame` slices.
    pub fn write_zone_frames_with_meta(
        &mut self,
        frames: &[ZoneFrame],
        zone_orders: &[ColorOrder],
        zone_ids: &[String],
    ) {
        self.write_zone_frames_with_meta_and_dismissed(frames, zone_orders, zone_ids, &[]);
    }

    /// Like [`Self::write_zone_frames_with_meta`], additionally honoring `dismissed_ids` so
    /// dismissing all zones of a controller keeps that controller off instead of falling back.
    pub fn write_zone_frames_with_meta_and_dismissed(
        &mut self,
        frames: &[ZoneFrame],
        zone_orders: &[ColorOrder],
        zone_ids: &[String],
        dismissed_ids: &[String],
    ) {
        self.write_zone_slices(
            |zi| frames.get(zi).map(|f| f.colors.as_slice()),
            |zi| zone_orders.get(zi).copied().unwrap_or(ColorOrder::Rgb),
            zone_ids,
            dismissed_ids,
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
            &[],
        );
    }

    /// Last fan duty acknowledged by an active hub controller, preserved across transient
    /// write errors and periodic `last_duty` retry clears for shutdown/panic handover.
    pub fn last_fan_duty(&self) -> Option<u8> {
        self.last_duty.or(self.last_ack_duty)
    }

    /// Writes `duty` to every healthy NZXT fan hub controller using the default anti-stall floor.
    pub fn write_fan_duty(&mut self, duty: u8) -> bool {
        self.write_fan_duty_with_floor(duty, MIN_FAN_DUTY)
    }

    /// Writes `duty` to every healthy NZXT fan hub controller honoring a custom `min_duty`
    /// (`0..=MIN_FAN_DUTY`), returning `true` when no write failed (or no NZXT fan controller
    /// is present) and `false` if any controller errored so the caller retries without
    /// prematurely locking out the handle on a single transient failure.
    pub fn write_fan_duty_with_floor(&mut self, duty: u8, min_duty: u8) -> bool {
        let floor = min_duty.min(MIN_FAN_DUTY);
        let duty = duty.clamp(floor, 100);
        if self.last_duty == Some(duty) {
            return true;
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
                let pkt = nzxt_fan_packet_with_floor(&duties[..count], fan_ports, floor);
                let err_msg = ctrl.dev.write(&pkt).err().map(|e| e.to_string());
                if record_fan_write_outcome(
                    err_msg,
                    &mut ctrl.consecutive_fan_write_failures,
                    &mut ctrl.last_error,
                ) {
                    any_sent = true;
                } else {
                    any_failed = true;
                }
            }
        }
        if any_failed {
            self.last_duty = None;
            if any_sent {
                self.last_ack_duty = Some(self.last_ack_duty.map_or(duty, |p| p.max(duty)));
            }
            false
        } else {
            if any_sent {
                self.last_duty = Some(duty);
                self.last_ack_duty = Some(duty);
            }
            true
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
        let mut buf = [0u8; 64];
        let mut next = [("", 0u16); 16];
        let mut next_len = 0usize;
        let mut port_seen_counts = [0u8; 8];

        for ctrl in &mut self.controllers {
            if let Family::Nzxt { fan_ports, .. } = ctrl.family
                && fan_ports > 0
                && ctrl.last_error.is_none()
            {
                for _ in 0..8 {
                    match ctrl.dev.read(&mut buf) {
                        Ok(n) if n >= 45 && buf[0] == 0x67 && buf[1] == 0x02 => {
                            ctrl.consecutive_read_failures = 0;
                            let parsed = nzxt_parse_fans_into(
                                &buf[..n],
                                fan_ports as usize,
                                &mut ctrl.last_fan_rpms,
                            );
                            ctrl.last_fan_rpm_len = parsed as u8;
                            for (i, &(rpm, _)) in ctrl.last_fan_rpms[..parsed].iter().enumerate() {
                                if rpm > 0 && i < 8 {
                                    ctrl.ever_spun_mask |= 1u8 << i;
                                }
                            }
                        }
                        Ok(0) => {
                            ctrl.consecutive_read_failures = 0;
                            break;
                        }
                        Ok(_) => {
                            ctrl.consecutive_read_failures = 0;
                        }
                        Err(e) => {
                            ctrl.consecutive_read_failures =
                                ctrl.consecutive_read_failures.saturating_add(1);
                            if ctrl.consecutive_read_failures >= 2 {
                                ctrl.last_error = Some(format!("HID read failed: {e}"));
                                ctrl.last_fan_rpm_len = 0;
                            }
                            break;
                        }
                    }
                }
                if ctrl.last_error.is_some() {
                    continue;
                }
                let count = (ctrl.last_fan_rpm_len as usize).min(ctrl.last_fan_rpms.len());
                for (i, &(rpm, _)) in ctrl.last_fan_rpms[..count].iter().enumerate() {
                    let known_port = (ctrl.ever_spun_mask & (1u8 << i)) != 0;
                    if (rpm > 0 || known_port) && next_len < next.len() {
                        let occ = port_seen_counts[i];
                        port_seen_counts[i] = port_seen_counts[i].saturating_add(1);
                        next[next_len] = (deduped_fan_port_label(i, occ), rpm);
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
        let dark_nzxt = [[0u8; 3]; NZXT_MAX_LEDS];
        let dark_aura = [[0u8; 3]; ASUS_AURA_MAX_LEDS];
        for ctrl in &mut self.controllers {
            if ctrl.last_error.is_some() {
                continue;
            }
            match ctrl.family {
                Family::Nzxt { channels, .. } => {
                    for ch in 0..channels.min(8) {
                        for_each_nzxt_stream_packet(&dark_nzxt, ch, ColorOrder::Grb, |pkt| {
                            let _ = ctrl.dev.write(pkt);
                            true
                        });
                    }
                }
                Family::AsusAura => {
                    for ch in 0..3 {
                        let clear_len = ctrl
                            .max_leds_written
                            .get(ch as usize)
                            .copied()
                            .unwrap_or(120)
                            .clamp(40, ASUS_AURA_MAX_LEDS);
                        for_each_aura_direct_packet(
                            ch,
                            &dark_aura[..clear_len],
                            ColorOrder::Rgb,
                            |pkt| {
                                let _ = ctrl.dev.write(pkt);
                                true
                            },
                        );
                    }
                }
            }
            ctrl.active_leds_written.fill(0);
            for slot in &mut ctrl.last_sent {
                slot.0.clear();
                slot.1 = None;
                slot.2 = None;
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

        let zero_pkt =
            nzxt_fan_packet_with_floor(&[(0, 0), (1, 10), (2, 55), (3, 150)], 4, 0);
        assert_eq!(zero_pkt[3], 0);
        assert_eq!(zero_pkt[4], 10);
        assert_eq!(zero_pkt[5], 55);
        assert_eq!(zero_pkt[6], 100);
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

    #[test]
    fn asus_aura_hid_matches_usage_page_across_single_and_composite_interfaces() {
        // Composite MI_02 board (e.g. 0x19AF) with Aura usage page 0xFF72 / usage 0x00A1
        assert!(is_asus_aura_hid(ASUS_VID, 0x19AF, 0xFF72, 0x00A1, 2));
        // Single-interface board on Windows hidapi reports interface_number == -1
        assert!(is_asus_aura_hid(ASUS_VID, 0x18F3, 0xFF72, 0x00A1, -1));
        assert!(is_asus_aura_hid(ASUS_VID, 0x1939, 0xFF72, 0x00A1, 0));
        assert!(is_asus_aura_hid(ASUS_VID, 0x1AA6, 0xFF72, 0x00A1, 1));
        assert!(is_asus_aura_hid(ASUS_VID, 0x1BED, 0xFF72, 0x00A1, 2));
        // Non-Aura HID collections (keyboard/consumer/generic desktop) must be rejected
        assert!(!is_asus_aura_hid(ASUS_VID, 0x19AF, 0x0001, 0x0006, 0));
        assert!(!is_asus_aura_hid(ASUS_VID, 0x19AF, 0x000C, 0x0001, 2));
        // Wrong vendor or non-Aura PID rejected
        assert!(!is_asus_aura_hid(NZXT_VID, 0x19AF, 0xFF72, 0x00A1, 2));
        assert!(!is_asus_aura_hid(ASUS_VID, 0x9999, 0xFF72, 0x00A1, 2));
    }

    #[test]
    fn duplicate_hid_controllers_get_stable_unique_ids() {
        let single = vec![("nzxt-2022".to_string(), Some("ABC123".to_string()), "path1".to_string())];
        assert_eq!(assign_unique_controller_ids(&single), vec!["nzxt-2022"]);

        let dup_with_serial = vec![
            ("nzxt-2022".to_string(), Some("SER0001".to_string()), "path1".to_string()),
            ("nzxt-2022".to_string(), Some("SER0002".to_string()), "path2".to_string()),
        ];
        let ids = assign_unique_controller_ids(&dup_with_serial);
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert!(ids[0].starts_with("nzxt-2022-"));
        assert!(ids[1].starts_with("nzxt-2022-"));

        let dup_no_serial = vec![
            ("nzxt-2022".to_string(), None, r"\\?\hid#vid_1e71&pid_2022#a".to_string()),
            ("nzxt-2022".to_string(), None, r"\\?\hid#vid_1e71&pid_2022#b".to_string()),
        ];
        let ids2 = assign_unique_controller_ids(&dup_no_serial);
        assert_eq!(ids2.len(), 2);
        assert_ne!(ids2[0], ids2[1]);
    }

    #[test]
    fn color_order_change_invalidates_hid_cache_immediately() {
        let now = Instant::now();
        let frame = [[255u8, 0, 0]; 8];
        // Same colors & same order within keepalive -> skipped
        assert!(channel_frame_unchanged(
            &frame,
            Some(ColorOrder::Rgb),
            Some(now),
            &frame,
            ColorOrder::Rgb,
            now + Duration::from_millis(50),
        ));
        // Same colors & DIFFERENT order -> must flush immediately (not wait 5 s!)
        assert!(!channel_frame_unchanged(
            &frame,
            Some(ColorOrder::Rgb),
            Some(now),
            &frame,
            ColorOrder::Grb,
            now + Duration::from_millis(50),
        ));
    }

    #[test]
    fn aura_direct_packets_cap_at_255_leds_without_u8_wrap() {
        let huge = vec![[10u8, 20, 30]; 300];
        let pkts = aura_direct_packets(0, &huge, ColorOrder::Rgb);
        // 255 / 20 = 12 full chunks (240) + 1 tail chunk (15) = 13 packets
        assert_eq!(pkts.len(), 13);
        let mut prev_offset = 0u16;
        for (i, pkt) in pkts.iter().enumerate() {
            let offset = pkt[3] as u16;
            let count = pkt[4] as u16;
            assert_eq!(offset, prev_offset);
            assert!(offset + count <= 255);
            if i + 1 == pkts.len() {
                assert_eq!(pkt[2] & 0x80, 0x80);
                assert_eq!(offset + count, 255);
            } else {
                assert_eq!(pkt[2] & 0x80, 0x00);
            }
            prev_offset += count;
        }
    }

    #[test]
    fn nzxt_fan_only_hubs_report_clear_fan_only_note() {
        let fan_only = Family::Nzxt {
            channels: 0,
            fan_ports: 3,
        };
        let note = controller_online_note(fan_only);
        assert!(note.to_ascii_lowercase().contains("fan control only"));
        assert!(note.to_ascii_lowercase().contains("rgb"));
        assert_eq!(fan_only.rgb_channels(), 0);
        for pid in [0x2011u16, 0x2019, 0x201F] {
            let (ch, fans) = nzxt_spec(pid).expect("fan-only nzxt pid");
            assert_eq!(ch, 0, "fan-only NZXT 0x{pid:04x} must have 0 native RGB channels");
            assert_eq!(fans, 3);
        }
        assert_eq!(
            Family::Nzxt {
                channels: 5,
                fan_ports: 5,
            }
            .rgb_channels(),
            5
        );
        assert_eq!(Family::AsusAura.rgb_channels(), 3);
        assert_eq!(
            controller_online_note(Family::Nzxt {
                channels: 5,
                fan_ports: 5,
            }),
            "Active direct USB stream"
        );
    }

    #[test]
    fn fan_write_error_requires_two_consecutive_failures_before_disabling_controller() {
        let mut fails = 0u8;
        let mut err: Option<String> = None;

        // First transient write error must NOT mark the controller errored.
        assert!(!record_fan_write_outcome(
            Some("transient usb stall".to_string()),
            &mut fails,
            &mut err,
        ));
        assert_eq!(fails, 1);
        assert!(err.is_none());

        // Recovery clears the failure counter.
        assert!(record_fan_write_outcome(None, &mut fails, &mut err));
        assert_eq!(fails, 0);
        assert!(err.is_none());

        // Two consecutive failures mark the controller errored for rescan.
        assert!(!record_fan_write_outcome(
            Some("err1".to_string()),
            &mut fails,
            &mut err,
        ));
        assert!(err.is_none());
        assert!(!record_fan_write_outcome(
            Some("err2".to_string()),
            &mut fails,
            &mut err,
        ));
        assert_eq!(fails, 2);
        assert_eq!(err.as_deref(), Some("err2"));
    }

    #[test]
    fn last_fan_duty_survives_retry_cache_clear() {
        let mut mgr = HidOutputManager::new();
        assert_eq!(mgr.last_fan_duty(), None);
        mgr.last_duty = Some(45);
        mgr.last_ack_duty = Some(45);
        // Simulate transient write error or rescan clearing `last_duty`.
        mgr.last_duty = None;
        assert_eq!(mgr.last_fan_duty(), Some(45));
    }

    #[test]
    fn positional_fallback_never_hijacks_cross_family_or_dismissed_controllers() {
        // Only OpenRGB and ASUS zones exist -> NZXT must NOT hijack them positionally!
        let cross_family = vec![
            "openrgb:corsair-ram:i2c-0/z0".to_string(),
            "asus-aura/argb1".to_string(),
        ];
        assert_eq!(resolve_family_channels(&cross_family, "nzxt-hub/ch", 5), [None; 8]);
        assert_eq!(
            resolve_family_channels(&cross_family, "asus-aura/argb", 3)[0],
            Some(1)
        );

        // Empty zone list -> all channels unmapped (None), never Some(0..count).
        assert_eq!(resolve_family_channels(&[], "nzxt-hub/ch", 5), [None; 8]);

        // Legacy un-namespaced zones still map positionally unless that controller's zones were dismissed.
        let legacy = vec!["front-strip".to_string(), "top-strip".to_string()];
        assert_eq!(resolve_family_channels(&legacy, "asus-aura/argb", 3)[0], Some(0));
        assert_eq!(resolve_family_channels(&legacy, "asus-aura/argb", 3)[1], Some(1));
        let dismissed = vec!["asus-aura/argb1".to_string()];
        assert_eq!(
            resolve_family_channels_with_dismissed(&legacy, &dismissed, "asus-aura/argb", 3),
            [None; 8]
        );
    }

    #[test]
    fn tail_clear_pads_shrunk_zones_and_blacks_out_unmapped_channels_once() {
        let mut pad = [[0u8; 3]; NZXT_MAX_LEDS];
        let red20 = [[255u8, 0, 0]; 20];
        let blue8 = [[0u8, 0, 255]; 8];

        // 1) Initial 20 LEDs: sent directly, active_leds becomes 20.
        let (wire1, act1) =
            prepare_channel_colors_with_tail_clear(Some(&red20), 0, NZXT_MAX_LEDS, &mut pad)
                .unwrap();
        assert_eq!(wire1.len(), 20);
        assert_eq!(act1, 20);

        // 2) Shrunk to 8 LEDs: sends 8 blue + 12 black (= 20 LEDs) once, active_leds becomes 8.
        let (wire2, act2) =
            prepare_channel_colors_with_tail_clear(Some(&blue8), act1, NZXT_MAX_LEDS, &mut pad)
                .unwrap();
        assert_eq!(wire2.len(), 20);
        assert_eq!(act2, 8);
        assert!(wire2[..8].iter().all(|&c| c == [0, 0, 255]));
        assert!(wire2[8..20].iter().all(|&c| c == [0, 0, 0]));

        // 3) Next frame at 8 LEDs: no longer padded (wire length 8).
        let (wire3, act3) =
            prepare_channel_colors_with_tail_clear(Some(&blue8), act2, NZXT_MAX_LEDS, &mut pad)
                .unwrap();
        assert_eq!(wire3.len(), 8);
        assert_eq!(act3, 8);

        // 4) Unmapped / disabled (`None`): sends 8 black LEDs once, active_leds becomes 0.
        let (wire4, act4) =
            prepare_channel_colors_with_tail_clear(None, act3, NZXT_MAX_LEDS, &mut pad).unwrap();
        assert_eq!(wire4.len(), 8);
        assert_eq!(act4, 0);
        assert!(wire4.iter().all(|&c| c == [0, 0, 0]));

        // 5) Subsequent unmapped frame: returns None (zero USB traffic).
        assert!(prepare_channel_colors_with_tail_clear(None, act4, NZXT_MAX_LEDS, &mut pad).is_none());
    }

    #[test]
    fn nzxt_channel_and_port_bounds_guards_and_multi_hub_fan_label_dedup() {
        // Channel >= 8 must not panic with shift overflow (`1u8 << 8`) and emits 0 packets.
        assert!(nzxt_stream_packets(&[[255, 0, 0]; 4], 8, ColorOrder::Rgb).is_empty());
        assert!(nzxt_stream_packets(&[[255, 0, 0]; 4], 255, ColorOrder::Rgb).is_empty());

        // ports > 8 clamps cleanly to 8 without shift overflow or out-of-bounds write.
        let pkt = nzxt_fan_packet(&[(0, 50), (7, 80), (8, 90), (15, 100)], 12);
        assert_eq!(pkt[2], 0b1000_0001);
        assert_eq!(pkt[3], 50);
        assert_eq!(pkt[10], 80);
        assert_eq!(pkt[11], 0);

        // Multi-hub fan labels deduplicate cleanly while single-hub keeps "Fan 1".
        assert_eq!(deduped_fan_port_label(0, 0), "Fan 1");
        assert_eq!(deduped_fan_port_label(0, 1), "Fan 1 #2");
        assert_eq!(deduped_fan_port_label(0, 2), "Fan 1 #3");
        assert_eq!(deduped_fan_port_label(7, 1), "Fan 8 #2");
    }
}
