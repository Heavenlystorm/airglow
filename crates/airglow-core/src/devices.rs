//! USB HID packet builders, device discovery, and active output writer for NZXT HUE 2 and ASUS Aura USB.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use crate::catalog;
use crate::config::{ColorOrder, MIN_FAN_DUTY, ZoneConfig};
use crate::engine::ZoneFrame;

mod aura;

pub const NZXT_VID: u16 = 0x1E71;
pub const NZXT_CONTROL_HUB_PID: u16 = 0x2022;
pub const ASUS_VID: u16 = 0x0B05;
pub const ASUS_AURA_19AF_PID: u16 = 0x19AF;
pub const ASUS_AURA_USAGE_PAGE: u16 = 0xFF72;
pub const ASUS_AURA_USAGE: u16 = 0x00A1;
pub const NZXT_MAX_LEDS: usize = 40;
pub const ASUS_AURA_MAX_LEDS: usize = 255;

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
// NZXT telemetry and the reader both run once per second. Allow scheduling
// jitter, but never let three missed reports stand in for live feedback.
const FAN_RPM_MAX_AGE: Duration = Duration::from_secs(3);
const FAN_TELEMETRY_RETRY_INTERVAL: Duration = Duration::from_secs(10);
// A Control Hub detection took ~9 s in the captured launch. Do not keep
// waiting forever if a driver drops the completion packet.
const CONTROL_HUB_DETECTION_TIMEOUT: Duration = Duration::from_secs(15);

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
    id.starts_with("openrgb:")
        || id.starts_with("nzxt-hub/")
        || id.starts_with("asus-aura/")
        || native_instance_zone(id, "nzxt-", "ch")
        || native_instance_zone(id, "asus-", "argb")
        || is_aura_onboard_zone(id)
}

/// Fixed motherboard layouts remain fixed while the controller is offline.
pub fn is_aura_onboard_zone(id: &str) -> bool {
    id.ends_with("/mainboard") && native_instance_zone(id, "asus-", "mainboard")
}

fn native_instance_zone(id: &str, family: &str, channel: &str) -> bool {
    let Some((device, suffix)) = id.strip_prefix(family).and_then(|s| s.split_once('/')) else {
        return false;
    };
    let pid = device.split('-').next().unwrap_or_default();
    pid.len() == 4 && pid.bytes().all(|b| b.is_ascii_hexdigit()) && suffix.starts_with(channel)
}

/// One prefix per enumerated HID device, shared by discovery and the RGB writer.
/// Existing instance bindings win, even when a sibling is unplugged. A pre-existing
/// family-wide configuration belongs to only one remaining controller.
pub fn native_zone_prefixes(
    specs: &[HidControllerSpec],
    existing: &[String],
    dismissed: &[String],
) -> Vec<Option<String>> {
    let mut prefixes = vec![None; specs.len()];
    let bound = |prefix: &str| existing.iter().chain(dismissed).any(|s| s.starts_with(prefix));
    for (nzxt, legacy, channel) in [
        (true, "nzxt-hub/ch", "ch"),
        (false, "asus-aura/argb", "argb"),
    ] {
        let mut members: Vec<_> = specs
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.rgb_channels > 0 && if nzxt { s.is_nzxt } else { s.is_asus_aura }
            })
            .collect();
        members.sort_by_key(|(_, s)| s.id.as_str());
        let family = if nzxt { "nzxt-" } else { "asus-" };
        let has_instance = existing.iter().chain(dismissed)
            .any(|id| native_instance_zone(id, family, channel));
        let mut legacy_available = (members.len() == 1 && !has_instance) || bound(legacy);
        for (index, spec) in members {
            if let Some(alias) = &spec.path_alias {
                let qualified = format!("{}-", spec.id);
                if existing.iter().chain(dismissed).any(|id| {
                    id.strip_prefix(&qualified)
                        .and_then(|tail| tail.split_once('/'))
                        .is_some_and(|(path_hash, suffix)| {
                            path_hash.len() == 8
                                && path_hash.bytes().all(|b| b.is_ascii_hexdigit())
                                && suffix.starts_with(channel)
                        })
                }) {
                    // This serial was previously ambiguous. Only this exact
                    // controller's saved path may supply a channel. A new
                    // port gets an independent prefix, never a sibling's
                    // saved mapping or an ambiguous family-wide fallback.
                    if spec.online {
                        prefixes[index] = Some(format!("{alias}/{channel}"));
                    }
                    continue;
                }
            }
            let instance = format!("{}/{channel}", spec.id);
            let prefix = if legacy_available && !bound(&instance) {
                legacy_available = false;
                legacy.to_string()
            } else {
                instance
            };
            if spec.online {
                prefixes[index] = Some(prefix);
            }
        }
    }
    prefixes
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
            // A merged or imported rig can contain the same id in both lists.
            // Keep the family reserved, but never send a dismissed frame.
            any_family = true;
            if dismissed_ids.contains(id) {
                continue;
            }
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
    if !any_family && !family_dismissed && matches!(prefix, "nzxt-hub/ch" | "asus-aura/argb") {
        for (ch, slot) in map.iter_mut().take(limit).enumerate() {
            if let Some(id) = zone_ids.get(ch)
                && !is_hardware_namespaced_zone_id(id)
                && !dismissed_ids.contains(id)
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
    /// Path-qualified ID for a serial that currently appears only once.
    /// Contains hashes only. It stays out of DiscoveredDevice and exports.
    pub(crate) path_alias: Option<String>,
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub rgb_channels: u8,
    pub fan_ports: u8,
    pub online: bool,
    pub is_nzxt: bool,
    pub is_asus_aura: bool,
    /// Only known after a successful configuration request on an active handle.
    pub(crate) aura_onboard_leds: u8,
}

pub(crate) struct NativeOutput {
    pub id: String,
    pub label: String,
    pub initial_leds: usize,
    pub limit: usize,
    pub fixed: bool,
}

impl HidControllerSpec {
    /// A new output has no legacy positional binding. Always use the same
    /// physical identity even if a second board with the same serial appears.
    fn onboard_zone(&self) -> Option<(String, usize)> {
        (self.online && self.is_asus_aura && self.aura_onboard_leds > 0).then(|| {
            let id = self.path_alias.as_ref().unwrap_or(&self.id);
            (format!("{id}/mainboard"), usize::from(self.aura_onboard_leds))
        })
    }

    /// Setup and automatic layout discovery must agree about identity,
    /// channel names, initial estimates and the one fixed-length output.
    pub(crate) fn lighting_outputs<'a>(
        &'a self,
        prefix: &'a str,
    ) -> impl Iterator<Item = NativeOutput> + 'a {
        let count = self.rgb_channels.min(if self.is_asus_aura { aura::HEADERS } else { 8 });
        let numbered = (1..=count).map(move |ch| {
            let (label, initial_leds, limit) = if self.is_nzxt {
                let leds = [36, 24, 16].get(usize::from(ch - 1)).copied().unwrap_or(20);
                (format!("Channel {ch}"), leds, NZXT_MAX_LEDS)
            } else {
                (format!("ARGB {ch}"), 24, ASUS_AURA_MAX_LEDS)
            };
            NativeOutput { id: format!("{prefix}{ch}"), label, initial_leds, limit, fixed: false }
        });
        numbered.chain(self.onboard_zone().map(|(id, leds)| NativeOutput {
            id,
            label: "Onboard LEDs".into(),
            initial_leds: leds,
            limit: leds,
            fixed: true,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    Nzxt { channels: u8, fan_ports: u8 },
    AsusAura,
}

impl Family {
    fn fan_ports(self) -> u8 {
        match self {
            Self::Nzxt { fan_ports, .. } => fan_ports,
            Self::AsusAura => 0,
        }
    }

    fn rgb_channels(self) -> u8 {
        match self {
            Self::Nzxt { channels, .. } => channels,
            Self::AsusAura => aura::HEADERS,
        }
    }
}

/// Static catalog for the Linux installer. Reading it never enumerates the host.
pub fn native_usb_products() -> impl Iterator<Item = (u16, u16)> {
    catalog::native_profiles().iter().map(|p| (p.vid, p.pid))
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
    if vid != ASUS_VID || catalog::native(vid, pid).is_none() {
        return false;
    }
    if usage_page == ASUS_AURA_USAGE_PAGE {
        return usage == ASUS_AURA_USAGE || usage == 0x0001 || usage == 0;
    }
    // Fallback only when the OS/hidapi did not populate usage_page (0).
    usage_page == 0 && (interface_number == 2 || interface_number == -1)
}

/// Drop only the Windows collection number. The instance after the second '#'
/// distinguishes two identical controllers plugged into different ports.
pub(crate) fn physical_hid_key(path: &str) -> String {
    if path.starts_with('/') {
        return path.to_owned();
    }
    let mut key = path.to_ascii_lowercase();
    if let Some(pos) = key.find("&col")
        && let Some(number) = key.get(pos + 4..pos + 6)
        && number.bytes().all(|b| b.is_ascii_hexdigit())
        && (pos + 6 == key.len() || key.as_bytes()[pos + 6] == b'#')
    {
        key.replace_range(pos..pos + 6, "");
    }
    key
}

/// A hidraw number can be recycled on resume. Resolve the non-privileged
/// sysfs link to the USB interface for saved identities, while retaining the
/// actual hidraw path for opening and comparing live handles.
pub(crate) fn stable_hid_path(path: &str) -> String {
    #[cfg(all(target_os = "linux", not(test)))]
    if let Some(number) = path.strip_prefix("/dev/hidraw")
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && let Ok(node) = std::fs::canonicalize(format!("/sys/class/hidraw/hidraw{number}/device"))
        && let Some(hid) = node.file_name().and_then(|s| s.to_str())
        && hid.starts_with("0003:")
        && let Some(interface) = node.parent().and_then(|p| p.to_str())
    {
        return interface.to_string();
    }
    physical_hid_key(path)
}

fn hid_identity_hash(s: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in s.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn normalized_hid_serial(serial: Option<&str>) -> Option<String> {
    let raw = serial?.trim();
    if raw.is_empty() {
        return None;
    }
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if crate::openrgb::is_placeholder_serial(&cleaned) {
        return None;
    }
    Some(cleaned)
}

fn path_qualified_id(base_id: &str, path: &str) -> String {
    format!("{base_id}-{:08x}", hid_identity_hash(path))
}

fn lone_serial_alias(
    id: &str,
    (base, serial, path): &(String, Option<String>, String),
) -> Option<String> {
    (serial.is_some() && id == base).then(|| path_qualified_id(base, path))
}

/// Resolve the rare case of identical serials or hash collisions. Never assign
/// the unsuffixed ID to whichever duplicate the OS happened to enumerate first.
fn assign_unique_controller_ids(items: &[(String, Option<String>, String)]) -> Vec<String> {
    let mut base_counts: HashMap<&str, usize> = HashMap::new();
    for (base_id, _, _) in items {
        *base_counts.entry(base_id.as_str()).or_insert(0) += 1;
    }
    let mut used = std::collections::HashSet::new();
    items
        .iter()
        .map(|(base_id, _, path)| {
            let candidate = if base_counts.get(base_id.as_str()).copied().unwrap_or(0) <= 1 {
                base_id.clone()
            } else {
                path_qualified_id(base_id, path)
            };
            let mut id = candidate.clone();
            let mut suffix = 2;
            while !used.insert(id.clone()) {
                id = format!("{candidate}-{suffix}");
                suffix += 1;
            }
            id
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

#[derive(Default)]
struct NzxtFanFeedback {
    ports: [(u16, u8); 8],
    count: usize,
    ever_spun_mask: u8,
    received_at: Option<Instant>,
}

impl NzxtFanFeedback {
    fn observe(&mut self, report: &[u8], ports: u8, now: Instant) {
        let count = usize::from(ports);
        if !(1..=self.ports.len()).contains(&count)
            || report.len() < 45.max(40 + count)
            || !report.starts_with(&[0x67, 0x02])
        {
            return;
        }
        self.count = nzxt_parse_fans_into(report, count, &mut self.ports);
        for (port, &(rpm, _)) in self.ports[..self.count].iter().enumerate() {
            if rpm > 0 {
                self.ever_spun_mask |= 1u8 << port;
            }
        }
        // A genuinely steady fan still sends new reports at the same RPM.
        self.received_at = Some(now);
    }

    fn invalidate(&mut self) {
        // Preserve port history so a real zero after wake still reports a stall.
        self.received_at = None;
    }

    fn expired(&self, now: Instant) -> bool {
        self.received_at.is_some_and(|at| now.saturating_duration_since(at) >= FAN_RPM_MAX_AGE)
    }

    fn readings(&self, now: Instant) -> impl Iterator<Item = (u8, u16)> + '_ {
        let fresh = self.received_at.is_some_and(|at| {
            now.saturating_duration_since(at) < FAN_RPM_MAX_AGE
        });
        self.ports[..if fresh { self.count } else { 0 }]
            .iter()
            .enumerate()
            .filter_map(move |(port, &(rpm, _))| {
                (self.ever_spun_mask & (1u8 << port) != 0).then_some((port as u8, rpm))
            })
    }
}

// The tests use the same controller and output paths with scripted reports.
enum ReportDevice {
    Hid(hidapi::HidDevice),
    #[cfg(test)]
    Fake(tests::FakeDevice),
}

impl ReportDevice {
    fn write(&self, packet: &[u8]) -> Result<usize, String> {
        match self {
            Self::Hid(dev) => dev.write(packet).map_err(|e| e.to_string()),
            #[cfg(test)]
            Self::Fake(dev) => dev.write(packet),
        }
    }

    fn write_complete(&self, packet: &[u8]) -> Result<(), String> {
        verify_report(self.write(packet)?, packet.len())
    }

    fn read_now(&self, buf: &mut [u8]) -> Result<usize, String> {
        self.read_timeout(buf, 0)
    }

    fn read_timeout(&self, buf: &mut [u8], timeout_ms: i32) -> Result<usize, String> {
        match self {
            Self::Hid(dev) => dev.read_timeout(buf, timeout_ms).map_err(|e| e.to_string()),
            #[cfg(test)]
            Self::Fake(dev) => dev.read_now(buf),
        }
    }
}

struct OpenHidController {
    id: String,
    path: String,
    // Independent of the public ID, which can gain/lose a suffix when
    // another device with the same serial is plugged in or removed.
    physical_id: String,
    channel_routes: [Option<usize>; 8],
    vid: u16,
    pid: u16,
    name: String,
    family: Family,
    dev: ReportDevice,
    aura_onboard_leds: Option<u8>,
    aura_onboard_failures: u8,
    last_sent: Vec<LastSentChannel>,
    max_leds_written: Vec<usize>,
    active_leds_written: Vec<usize>,
    fan_feedback: NzxtFanFeedback,
    fan_startup: FanStartup,
    consecutive_write_failures: u8,
    consecutive_read_failures: u8,
    rgb_error: Option<String>,
    retry_telemetry: bool,
    telemetry_retry_at: Option<Instant>,
    fan: FanOutput,
}

#[derive(Default)]
struct FanOutput {
    acknowledged: Option<u8>,
    refresh: bool,
    consecutive_failures: u8,
    error: Option<String>,
    failed_duty: Option<u8>,
}

// A busy USB handle is not an unplug. Carry the startup phase and safety
// history across handles, never an old RPM sample or a write error.
struct HubHistory {
    acknowledged: Option<u8>,
    ever_spun_mask: u8,
    fan_startup: FanStartup,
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

/// The first reporting hub keeps "Fan 1", subsequent hubs use "Fan 1 #2", etc.
fn deduped_fan_port_label(port_idx: usize, occurrence: usize) -> String {
    if occurrence == 0 {
        format!("Fan {}", port_idx + 1)
    } else {
        format!("Fan {} #{}", port_idx + 1, occurrence + 1)
    }
}

fn fan_readings(controllers: &[OpenHidController]) -> impl Iterator<Item = (u8, u16)> + '_ {
    let now = Instant::now();
    controllers
        .iter()
        .filter(|c| c.family.fan_ports() > 0)
        .flat_map(move |ctrl| ctrl.fan_feedback.readings(now))
}

/// Grow only when a new port is seen. Preserve zero RPM readings and avoid a
/// fixed global limit on the combined number of fans across multiple hubs.
fn update_fan_readings(
    readings: impl IntoIterator<Item = (u8, u16)>,
    labels: &mut [Vec<String>; 8],
    out: &mut Vec<(String, u16)>,
) -> bool {
    let mut seen = [0usize; 8];
    let mut count = 0;
    let mut changed = false;
    for (port, rpm) in readings {
        let port = usize::from(port);
        let Some(names) = labels.get_mut(port) else {
            continue;
        };
        let occurrence = seen[port];
        seen[port] += 1;
        if names.len() == occurrence {
            names.push(deduped_fan_port_label(port, occurrence));
        }
        let name = &names[occurrence];
        if let Some((old_name, old_rpm)) = out.get_mut(count) {
            if old_name != name {
                old_name.clone_from(name);
                changed = true;
            }
            changed |= *old_rpm != rpm;
            *old_rpm = rpm;
        } else {
            out.push((name.clone(), rpm));
            changed = true;
        }
        count += 1;
    }
    changed |= count != out.len();
    out.truncate(count);
    changed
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

fn write_hub_duty(
    ports: u8,
    duty: u8,
    floor: u8,
    write: impl FnOnce(&[u8; 64]) -> Result<usize, String>,
) -> Result<(), String> {
    let mut duties = [(0u8, 0u8); 8];
    let count = usize::from(ports).min(duties.len());
    for (p, slot) in duties[..count].iter_mut().enumerate() {
        *slot = (p as u8, duty);
    }
    let pkt = nzxt_fan_packet_with_floor(&duties[..count], ports, floor);
    verify_report(write(&pkt)?, pkt.len())
}

fn verify_report(sent: usize, expected: usize) -> Result<(), String> {
    // Windows HIDAPI can pad to the hub's output report size and return
    // that larger count. Retrying a complete write can reinitialize the fans.
    if sent < expected {
        return Err(format!("Incomplete HID report ({sent} of {expected} bytes)"));
    }
    Ok(())
}

/// Keep the same set of open handles throughout handover. Routine output
/// quarantines a handle after two errors, but that cannot count as success
/// or suppress its final attempt. Wait once between rounds across all hubs.
fn handover_hubs<T>(
    mut pending: Vec<T>,
    delay: Duration,
    mut write: impl FnMut(&mut T) -> bool,
) -> bool {
    for attempt in 0..3 {
        if attempt != 0 && !delay.is_zero() {
            std::thread::sleep(delay);
        }
        pending.retain_mut(|hub| !write(hub));
        if pending.is_empty() {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanMode {
    Probe,
    Startup,
    Normal,
    Resume,
}

#[derive(Default, Clone, Copy)]
enum FanStartup {
    #[default]
    Done,
    CheckOnOpen,
    Checking(Instant),
    Detect,
    Detecting(Instant),
}

// Only the five-port Control Hub has been verified with this layout. A
// spinning fan alone does not mean the firmware has identified its type.
fn configured_control_hub_ports(report: &[u8]) -> Option<u8> {
    if report.len() < 45 || !report.starts_with(&[0x67, 0x02]) {
        return None;
    }
    let mut configured = 0;
    for (i, &mode) in report[16..21].iter().enumerate() {
        if report[40 + i] > 100 {
            return None;
        }
        match mode {
            1 | 2 => configured |= 1 << i, // DC or PWM, including a stopped fan.
            0 if report[24 + i * 2..26 + i * 2] == [0, 0] => (),
            _ => return None,
        }
    }
    (configured != 0).then_some(configured)
}

impl OpenHidController {
    fn detect_onboard(&mut self, spec: &mut HidControllerSpec, mode: ScanMode, single_board: bool) {
        if mode == ScanMode::Probe
            || self.family != Family::AsusAura
            || !aura::motherboard_pid(self.pid)
        {
            return;
        }
        if self.aura_onboard_leds.is_none() || mode == ScanMode::Resume {
            let next = aura::query(&self.dev, single_board);
            if next != self.aura_onboard_leds {
                self.last_sent[aura::BOARD_SLOT] = (Vec::new(), None, None);
                self.active_leds_written[aura::BOARD_SLOT] = 0;
                self.aura_onboard_leds = next;
            }
        }
        spec.aura_onboard_leds = self.aura_onboard_leds.unwrap_or(0);
        spec.rgb_channels = aura::HEADERS + u8::from(spec.aura_onboard_leds > 0);
    }

    fn after_open(&mut self, mut mode: ScanMode, history: Option<HubHistory>) {
        let mut attached = true;
        if let Some(hub) = history {
            self.fan.acknowledged = hub.acknowledged;
            self.fan_feedback.ever_spun_mask = hub.ever_spun_mask;
            match hub.fan_startup {
                FanStartup::CheckOnOpen | FanStartup::Checking(_) => mode = ScanMode::Startup,
                FanStartup::Detect => (),
                phase => {
                    self.fan_startup = phase;
                    attached = false;
                }
            }
        }
        self.retry_telemetry = !attached;
        self.after_scan(mode, attached);
    }

    fn detect_fans(&mut self) {
        self.fan_startup = if self.pid == NZXT_CONTROL_HUB_PID {
            FanStartup::Detecting(Instant::now() + CONTROL_HUB_DETECTION_TIMEOUT)
        } else {
            FanStartup::Done
        };
        self.fan_feedback.invalidate();
        self.fan.refresh = true;
        let mut detect = [0u8; 64];
        detect[..2].copy_from_slice(&[0x60, 0x03]);
        let _ = self.dev.write_complete(&detect);
    }

    fn receive_fan_report(&mut self, report: &[u8], ports: u8, now: Instant) {
        if report.starts_with(&[0x61, 0x03]) {
            // Detection can reset PWM even if our target has not changed.
            self.fan.refresh = true;
            self.fan_feedback.invalidate();
            if matches!(self.fan_startup, FanStartup::Detecting(_)) {
                self.fan_startup = FanStartup::Done;
            }
            return;
        }
        if !report.starts_with(&[0x67, 0x02]) || report.len() < 45 {
            return;
        }
        if self.pid == NZXT_CONTROL_HUB_PID {
            // Calibration RPM cannot establish the safety of an Auto-Tune step.
            if matches!(self.fan_startup, FanStartup::Detecting(_) | FanStartup::Detect) {
                return;
            }
            let Some(mask) = configured_control_hub_ports(report) else {
                self.fan_feedback.invalidate();
                return;
            };
            // Include even a configured fan stalled on its first report.
            self.fan_feedback.ever_spun_mask |= mask;
        }
        self.fan_feedback.observe(report, ports, now);
    }

    fn poll_fans(&mut self, ports: u8) {
        let mut buf = [0u8; 64];
        // Bound each pass even if the driver ignored nonblocking mode.
        // Allow for a burst of LED replies during initial discovery.
        let limit = if matches!(self.fan_startup, FanStartup::Checking(_)) { 32 } else { 8 };
        for _ in 0..limit {
            match self.dev.read_now(&mut buf) {
                Ok(n) => {
                    self.consecutive_read_failures = 0;
                    if n == 0 { break; }
                    self.receive_fan_report(&buf[..n], ports, Instant::now());
                }
                Err(_) => {
                    self.consecutive_read_failures = self.consecutive_read_failures.saturating_add(1);
                    if self.consecutive_read_failures >= 2 {
                        self.fan_feedback.invalidate();
                    }
                    break;
                }
            }
        }
        let now = Instant::now();
        match self.fan_startup {
            // Let the last full speed report in the batch decide, even at the deadline.
            FanStartup::Checking(_) if self.fan_feedback.received_at.is_some() => {
                self.fan_startup = FanStartup::Done;
            }
            FanStartup::Checking(until) if now >= until => {
                self.fan_startup = FanStartup::Detect;
                self.fan.refresh = true;
            }
            FanStartup::Detecting(until) if now >= until => {
                // No completion. Recover telemetry and duty once without
                // sending another detection command to a running hub.
                self.fan_startup = FanStartup::Done;
                self.fan.refresh = true;
                self.retry_telemetry = true;
            }
            _ => {}
        }
    }

    fn subscribe_fans(&mut self, retry_at: Option<Instant>) {
        self.telemetry_retry_at = retry_at;
        let mut packet = [0u8; 64];
        packet[..8].copy_from_slice(&[0x60, 0x02, 0x01, 0xE8, 3, 0x01, 0xE8, 3]);
        self.retry_telemetry = self.dev.write_complete(&packet).is_err();
    }

    fn has_error(&self) -> bool {
        self.rgb_error.is_some() || self.fan.error.is_some()
            || self.aura_onboard_failures >= 2
            || self.consecutive_read_failures >= 2 || self.retry_telemetry
            || self.fan_feedback.expired(Instant::now())
    }

    fn after_scan(&mut self, mode: ScanMode, newly_attached: bool) {
        if mode == ScanMode::Probe {
            return;
        }
        let initialize = newly_attached || mode == ScanMode::Resume;
        self.fan.refresh = true;
        self.rgb_error = None;
        self.consecutive_write_failures = 0;
        self.aura_onboard_failures = 0;
        if initialize {
            self.fan_feedback.invalidate();
            for slot in &mut self.last_sent {
                slot.1 = None;
                slot.2 = None;
            }
        }
        if self.family.fan_ports() > 0 {
            // Detection can run the fans at full speed for several seconds.
            // Subscribe first on process launch. Never block a safety write
            // waiting for an RPM report, or repeat detection on a retry.
            if initialize && mode == ScanMode::Startup && self.pid == NZXT_CONTROL_HUB_PID {
                self.fan_startup = FanStartup::Checking(Instant::now() + FAN_RPM_MAX_AGE);
            } else if initialize {
                self.detect_fans();
            }
            let now = Instant::now();
            let silent = self.fan_feedback.expired(now);
            self.retry_telemetry |= self.consecutive_read_failures >= 2;
            if initialize || ((self.retry_telemetry || silent)
                && self.telemetry_retry_at.is_none_or(|at| now >= at))
            {
                // A silent stream can produce only successful empty reads.
                // Retry once per outage. A complete new report rearms recovery.
                if silent {
                    self.fan_feedback.invalidate();
                }
                self.subscribe_fans((!initialize).then_some(now + FAN_TELEMETRY_RETRY_INTERVAL));
            }
        } else if initialize && self.family == Family::AsusAura {
            self.rgb_error = init_aura(&self.dev).err();
        }
        self.consecutive_read_failures = 0;
    }

    fn needs_reopen(&self) -> bool {
        // A broken LED channel or RPM reader must not interrupt a working
        // fan writer or trigger another round of fan detection.
        self.fan.error.is_some() || (self.family.fan_ports() == 0 && self.rgb_error.is_some())
    }

    fn apply_fan_duty(&mut self, duty: u8, floor: u8) -> bool {
        let ports = self.family.fan_ports();
        if ports == 0 || (!self.fan.refresh && self.fan.acknowledged == Some(duty)) {
            return true;
        }
        // After two failed transfers wait for discovery, with one exception
        // for an emergency increase. Shutdown uses send_fan_duty directly.
        if self.fan.error.is_some() && (duty != 100 || self.fan.failed_duty == Some(100)) {
            return false;
        }
        // Suspend and shutdown bypass routine writes, so a pending check
        // cannot start detection during handover.
        if matches!(self.fan_startup, FanStartup::Detect) {
            self.detect_fans();
            self.subscribe_fans(None);
        }
        self.send_fan_duty(ports, duty, floor)
    }

    fn send_fan_duty(&mut self, ports: u8, duty: u8, floor: u8) -> bool {
        let result = write_hub_duty(ports, duty, floor, |pkt| self.dev.write(pkt));
        let sent = record_fan_write_outcome(
            result.err(),
            &mut self.fan.consecutive_failures,
            &mut self.fan.error,
        );
        self.fan.refresh = !sent;
        self.fan.failed_duty = (!sent).then_some(duty);
        if sent {
            self.fan.acknowledged = Some(duty);
            self.fan.error = None;
        } else if self.fan.error.is_some() {
            // Auto-tune cannot attribute RPM to an unconfirmed output.
            self.fan_feedback.invalidate();
        }
        sent
    }
}

// Both C backends in hidapi 2.6.7 mutate a process-global error buffer
// during discovery and open. The crate's context lock only covers new().
// Serialize *all* discovery and open paths, including standalone probes.
// Normal handle I/O, initialization and fan feedback never take this lock.
static HID_DISCOVERY: std::sync::Mutex<()> = std::sync::Mutex::new(());
type DiscoveryGuard = std::sync::MutexGuard<'static, ()>;

pub(crate) fn try_hid_discovery() -> Option<DiscoveryGuard> {
    match HID_DISCOVERY.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(err)) => Some(err.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    }
}

pub struct HidOutputManager {
    api: Option<hidapi::HidApi>,
    controllers: Vec<OpenHidController>,
    unavailable_hubs: BTreeMap<String, HubHistory>,
    last_specs: Vec<HidControllerSpec>,
    last_zone_ids: Vec<String>,
    last_dismissed_ids: Vec<String>,
    fan_labels: [Vec<String>; 8],
    last_scan_had_offline: bool,
    ever_found_controller: bool,
}

impl HidOutputManager {
    pub fn new() -> Self {
        Self {
            api: None,
            controllers: Vec::new(),
            unavailable_hubs: BTreeMap::new(),
            last_specs: Vec::new(),
            last_zone_ids: Vec::new(),
            last_dismissed_ids: Vec::new(),
            fan_labels: Default::default(),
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
            if c.family.rgb_channels() > 0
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

    /// Reuse this scan's OS metadata. No extra open or report on discovery.
    pub(crate) fn usb_candidates(&self) -> Vec<crate::lighting_usb::Target> {
        crate::lighting_usb::discover(self.api.as_ref())
    }

    /// Exact paths for local OpenRGB HID locations that omit USB IDs, most
    /// commonly "HID: /dev/hidrawN". No extra device handles or probes.
    pub fn active_rgb_paths(&self) -> Vec<(String, u16, u16)> {
        self.controllers
            .iter()
            .filter(|c| c.family.rgb_channels() > 0)
            .map(|c| (physical_hid_key(&c.path), c.vid, c.pid))
            .collect()
    }

    /// Re-sends hardware initialization / Direct-mode enable packets to every surviving open HID
    /// controller and invalidates cached frames/duties. Call after Windows sleep/resume so ASUS
    /// Aura boards and NZXT hubs never remain stuck in hardware rainbow or firmware fan curves.
    pub fn reinit_all_direct_mode(&mut self) {
        for ctrl in &mut self.controllers {
            ctrl.after_scan(ScanMode::Resume, false);
        }
    }

    /// Returns port-indexed RPMs `(port_index_0based, rpm)` for all active or previously-spinning
    /// NZXT hub fan ports, preserving `0 RPM` readings so fan Auto-Tune can detect hub stalls.
    pub fn fan_port_rpms(&self) -> Vec<(u8, u16)> {
        fan_readings(&self.controllers).collect()
    }

    /// Include previously opened hubs that are still present but inaccessible.
    /// They cannot provide RPM feedback for another sweep.
    pub(crate) fn fan_feedback_topology(&self) -> Vec<(String, u8)> {
        let now = Instant::now();
        self.controllers.iter()
            .filter(|ctrl| ctrl.family.fan_ports() > 0)
            .map(|ctrl| {
                let mask = ctrl.fan_feedback.readings(now)
                    .fold(0u8, |mask, (port, _)| mask | (1 << port));
                (ctrl.physical_id.clone(), mask)
            })
            .chain(self.unavailable_hubs.keys().map(|id| (id.clone(), 0)))
            .collect()
    }

    /// True when at least one active HID controller has controllable/readable fan ports.
    pub fn has_fan_ports(&self) -> bool {
        self.controllers.iter().any(|c| c.family.fan_ports() > 0)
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
            && !self.has_error()
    }

    /// True when periodic rescans should run at the fast retry cadence (10s) rather than
    /// the steady cadence (60s): a discovered device was busy/inaccessible, an open controller
    /// hit a persistent I/O error, or previously detected controllers dropped to 0.
    /// Returns `false` on rigs that have never had supported USB HID controllers so
    /// OpenRGB-only or telemetry-only setups do not re-enumerate USB HID every 10s forever.
    pub fn needs_fast_rescan(&self) -> bool {
        self.last_scan_had_offline
            || self.has_error()
            || (self.ever_found_controller && self.controllers.is_empty())
    }

    /// True when any currently open HID controller encountered an I/O write error.
    pub fn has_error(&self) -> bool {
        self.controllers.iter().any(OpenHidController::has_error)
    }

    pub fn rescan(&mut self) -> Vec<DiscoveredDevice> {
        let mode = if self.ever_found_controller { ScanMode::Normal } else { ScanMode::Startup };
        self.enumerate_controllers(mode)
    }

    /// Reinitialize both surviving and newly opened devices once per wake.
    pub fn rescan_after_resume(&mut self) -> Vec<DiscoveredDevice> {
        self.enumerate_controllers(ScanMode::Resume)
    }

    fn defer_busy_hub(
        unavailable: &mut BTreeMap<String, HubHistory>,
        id: String,
        pid: u16,
        mode: ScanMode,
        history: Option<HubHistory>,
    ) {
        if let Some(hub) = history {
            unavailable.insert(id, hub);
        } else if mode == ScanMode::Startup && pid == NZXT_CONTROL_HUB_PID {
            unavailable.insert(id, HubHistory {
                acknowledged: None,
                ever_spun_mask: 0,
                fan_startup: FanStartup::CheckOnOpen,
            });
        }
    }

    // Called only after a successful OS enumeration. Only a failed open of
    // a still-visible hub can carry its entry forward into the next scan.
    fn begin_hub_scan(&mut self, mode: ScanMode) -> BTreeMap<String, HubHistory> {
        let mut previous = std::mem::take(&mut self.unavailable_hubs);
        for ctrl in &self.controllers {
            if ctrl.family.fan_ports() > 0 {
                previous.insert(ctrl.physical_id.clone(), HubHistory {
                    acknowledged: ctrl.fan.acknowledged,
                    ever_spun_mask: ctrl.fan_feedback.ever_spun_mask,
                    fan_startup: ctrl.fan_startup,
                });
            }
        }
        if mode == ScanMode::Resume {
            for entry in previous.values_mut() {
                entry.fan_startup = FanStartup::Detect;
            }
        }
        previous
    }

    /// The cooling worker must never wait on a peripheral's OS discovery.
    pub(crate) fn try_rescan(&mut self, resume: bool) -> Option<Vec<DiscoveredDevice>> {
        let guard = try_hid_discovery()?;
        let mode = if resume { ScanMode::Resume }
            else if self.ever_found_controller { ScanMode::Normal }
            else { ScanMode::Startup };
        Some(self.enumerate_guarded(mode, guard))
    }

    fn enumerate_controllers(&mut self, mode: ScanMode) -> Vec<DiscoveredDevice> {
        let guard = HID_DISCOVERY.lock().unwrap_or_else(|e| e.into_inner());
        self.enumerate_guarded(mode, guard)
    }

    fn enumerate_guarded(&mut self, mode: ScanMode, guard: DiscoveryGuard) -> Vec<DiscoveredDevice> {
        // Resend the fan duty after every rescan (about once a minute), as 2.8.0 did. A hub can
        // fall back to its own curve after sleep/resume or a firmware reset while its handle
        // stays valid, and a single 64-byte write per scan is cheap.
        for controller in &mut self.controllers {
            controller.fan.refresh = true;
        }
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
        let mut prior_hubs = self.begin_hub_scan(mode);
        let Some(api) = self.api.as_ref() else {
            self.last_scan_had_offline = true;
            return Vec::new();
        };

        // Key surviving open controllers by unique OS HID path (never by PID-only id) so two
        // identical NZXT hubs or multi-collection interfaces never overwrite each other.
        let mut existing: HashMap<String, OpenHidController> = self
            .controllers
            .drain(..)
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
        let mut physical_slots: HashMap<(u16, u16, String), usize> = HashMap::new();

        for info in api.device_list() {
            let vid = info.vendor_id();
            let pid = info.product_id();
            let Some(product) = catalog::native(vid, pid) else {
                continue;
            };
            let (base_id, family, priority) = if vid == NZXT_VID {
                (
                    format!("nzxt-{pid:04x}"),
                    Family::Nzxt {
                        channels: product.rgb,
                        fan_ports: product.pwm,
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
                (format!("asus-{pid:04x}"), Family::AsusAura, prio)
            } else {
                continue;
            };

            let path = info.path().to_string_lossy().into_owned();
            let serial = info.serial_number().map(str::to_string);
            let label = info
                .product_string()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(product.model)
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

            let phys_key = (vid, pid, physical_hid_key(&cand.path));
            if let Some(&slot) = physical_slots.get(&phys_key) {
                if cand.priority > candidates[slot].priority
                    || (cand.priority == candidates[slot].priority && cand.path < candidates[slot].path)
                {
                    candidates[slot] = cand;
                }
                continue;
            }
            physical_slots.insert(phys_key, candidates.len());
            candidates.push(cand);
        }

        candidates.sort_by(|a, b| a.path.cmp(&b.path));
        let id_inputs: Vec<(String, Option<String>, String)> = candidates
            .iter()
            .map(|c| {
                // Include identity even for a lone device. A saved explicit binding
                // must still match when its siblings disappear on the next boot.
                let path = stable_hid_path(&c.path);
                let serial = normalized_hid_serial(c.serial.as_deref());
                let key = hid_identity_hash(serial.as_deref().unwrap_or(&path));
                (format!("{}-{key:08x}", c.base_id), serial, path)
            })
            .collect();
        let assigned_ids = assign_unique_controller_ids(&id_inputs);

        let mut discovered = Vec::new();
        let mut specs = Vec::new();
        let mut any_offline = false;
        // Defer hardware initialization until every global open has finished.
        // None is a surviving handle, Some(history) denotes a freshly opened one.
        let mut initialization = Vec::with_capacity(candidates.len());

        for ((cand, id), identity) in candidates.into_iter().zip(assigned_ids).zip(&id_inputs) {
            // Keep the old path-qualified prefix available after an unplug
            // or a cold boot with just one of two same-serial hubs present.
            let path_alias = lone_serial_alias(&id, identity);
            let (rgb_channels, fan_ports, is_nzxt, is_asus_aura) = match cand.family {
                Family::Nzxt {
                    channels,
                    fan_ports,
                } => (channels, fan_ports, true, false),
                Family::AsusAura => (aura::HEADERS, 0, false, true),
            };

            let physical_id = path_qualified_id(&identity.0, &identity.2);
            let mut previous = existing.remove(&cand.path).filter(|ctrl| {
                ctrl.vid == cand.vid && ctrl.pid == cand.pid
                    && ctrl.family == cand.family && ctrl.physical_id == physical_id
            });
            if let Some(mut ctrl) = previous.take_if(|ctrl| !ctrl.needs_reopen()) {
                ctrl.id = id;
                initialization.push(None);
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
                    path_alias,
                    name: ctrl.name.clone(),
                    vid: ctrl.vid,
                    pid: ctrl.pid,
                    rgb_channels,
                    fan_ports,
                    online: true,
                    is_nzxt,
                    is_asus_aura,
                    aura_onboard_leds: 0,
                });
                self.controllers.push(ctrl);
                continue;
            }

            let channel_slots = usize::from(rgb_channels) + usize::from(is_asus_aura);
            let default_clear_leds = if is_asus_aura { 120 } else { NZXT_MAX_LEDS };

            // A new handle for a continuously attached hub keeps its last
            // acknowledgement. A replacement has no prior duty or identity.
            drop(previous);
            let history = prior_hubs.remove(&physical_id);
            match cand.info.open_device(api) {
                Ok(dev) => {
                    let _ = dev.set_blocking_mode(false);
                    let dev = ReportDevice::Hid(dev);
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
                        path_alias,
                        name: cand.label.clone(),
                        vid: cand.vid,
                        pid: cand.pid,
                        rgb_channels,
                        fan_ports,
                        online: true,
                        is_nzxt,
                        is_asus_aura,
                        aura_onboard_leds: 0,
                    });
                    let ctrl = OpenHidController {
                        id,
                        path: cand.path,
                        physical_id,
                        channel_routes: [None; 8],
                        vid: cand.vid,
                        pid: cand.pid,
                        name: cand.label,
                        family: cand.family,
                        dev,
                        aura_onboard_leds: None,
                        aura_onboard_failures: 0,
                        last_sent: vec![(Vec::new(), None, None); channel_slots],
                        max_leds_written: vec![default_clear_leds; channel_slots],
                        active_leds_written: vec![0; channel_slots],
                        fan_feedback: NzxtFanFeedback::default(),
                        fan_startup: FanStartup::Done,
                        consecutive_write_failures: 0,
                        consecutive_read_failures: 0,
                        rgb_error: None,
                        retry_telemetry: false,
                        telemetry_retry_at: None,
                        fan: FanOutput::default(),
                    };
                    initialization.push(Some(history));
                    self.controllers.push(ctrl);
                }
                Err(e) => {
                    any_offline = true;
                    Self::defer_busy_hub(&mut self.unavailable_hubs, physical_id, cand.pid, mode, history);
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
                        path_alias,
                        name: cand.label,
                        vid: cand.vid,
                        pid: cand.pid,
                        rgb_channels,
                        fan_ports,
                        online: false,
                        is_nzxt,
                        is_asus_aura,
                        aura_onboard_leds: 0,
                    });
                }
            }
        }

        drop(guard);
        debug_assert_eq!(self.controllers.len(), initialization.len());
        let single_board = specs.iter()
            .filter(|s| s.is_asus_aura && aura::motherboard_pid(s.pid))
            .count() == 1;
        // Offline candidates have inventory entries but no open handle.
        let online = specs.iter_mut().zip(&mut discovered).filter(|(s, _)| s.online);
        for ((controller, action), (spec, device)) in
            self.controllers.iter_mut().zip(initialization).zip(online)
        {
            debug_assert_eq!(controller.id, spec.id);
            controller.detect_onboard(spec, mode, single_board);
            device.rgb_channels = spec.rgb_channels;
            match action {
                None => controller.after_scan(mode, false),
                Some(history) => controller.after_open(mode, history),
            }
        }
        if !self.controllers.is_empty() || any_offline {
            self.ever_found_controller = true;
        }
        self.last_scan_had_offline = any_offline;
        self.last_specs = specs;
        self.last_zone_ids.clear();
        self.last_dismissed_ids.clear();
        for controller in &mut self.controllers {
            controller.channel_routes.fill(None);
        }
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
        // Rebuild on discovery or edits only. Matching an entire family every
        // frame would mirror the same channels to every hub with that PID.
        if self.last_zone_ids != zone_ids || self.last_dismissed_ids != dismissed_ids {
            let prefixes = native_zone_prefixes(&self.last_specs, zone_ids, dismissed_ids);
            for ctrl in &mut self.controllers {
                ctrl.channel_routes.fill(None);
                let Some(i) = self.last_specs.iter().position(|s| s.id == ctrl.id) else { continue };
                let Some(prefix) = prefixes[i].as_deref() else { continue };
                ctrl.channel_routes = resolve_family_channels_with_dismissed(
                    zone_ids, dismissed_ids, prefix, ctrl.family.rgb_channels() as usize,
                );
                if let Some((id, _)) = self.last_specs[i].onboard_zone()
                    && !dismissed_ids.contains(&id)
                {
                    ctrl.channel_routes[aura::BOARD_SLOT] = zone_ids.iter().position(|z| z == &id);
                }
            }
            zone_ids.clone_into(&mut self.last_zone_ids);
            dismissed_ids.clone_into(&mut self.last_dismissed_ids);
        }
        let mut nzxt_pad = [[0u8; 3]; NZXT_MAX_LEDS];
        let mut aura_pad = [[0u8; 3]; ASUS_AURA_MAX_LEDS];

        for ctrl in &mut self.controllers {
            if ctrl.rgb_error.is_some() {
                continue;
            }
            let mut attempted = 0usize;
            let mut failed = 0usize;
            let mut last_err: Option<String> = None;

            match ctrl.family {
                Family::Nzxt { channels, .. } => {
                    let map = ctrl.channel_routes;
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
                            if let Err(e) = ctrl.dev.write_complete(pkt) {
                                write_err = Some(e);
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
                    for (idx, direct, limit) in aura::outputs(ctrl.aura_onboard_leds.unwrap_or(0)) {
                        let onboard = idx == aura::BOARD_SLOT;
                        if onboard && ctrl.aura_onboard_failures >= 2 {
                            continue;
                        }
                        let prev_active = ctrl.active_leds_written.get(idx).copied().unwrap_or(0);
                        let mapped_zi = ctrl.channel_routes[idx];
                        let raw_colors = mapped_zi.and_then(&get_colors);
                        let order = mapped_zi.map(&get_order).unwrap_or(ColorOrder::Rgb);
                        let Some((wire_colors, next_active)) =
                            prepare_channel_colors_with_tail_clear(
                                raw_colors,
                                prev_active,
                                limit,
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
                        let mut write_err: Option<String> = None;
                        for_each_aura_direct_packet(direct, wire_colors, order, |pkt| {
                            if let Err(e) = ctrl.dev.write_complete(pkt) {
                                write_err = Some(e);
                                false
                            } else {
                                true
                            }
                        });
                        // Static headers often skip a frame. Keep an optional
                        // board failure out of their disconnect counter.
                        if onboard {
                            if write_err.is_some() {
                                ctrl.aura_onboard_failures += 1;
                                continue;
                            }
                            ctrl.aura_onboard_failures = 0;
                        } else {
                            attempted += 1;
                            if let Some(err) = write_err {
                                failed += 1;
                                last_err = Some(err);
                                continue;
                            }
                        }
                        if let Some(act_w) = ctrl.active_leds_written.get_mut(idx) {
                            *act_w = next_active;
                        }
                        if let Some(max_w) = ctrl.max_leds_written.get_mut(idx) {
                            *max_w = (*max_w).max(wire_colors.len().min(limit));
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
                &mut ctrl.rgb_error,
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

    /// A lower acknowledgement from a healthy sibling must not lower the
    /// handover floor for any hub still holding its previous duty.
    pub fn last_fan_duty(&self) -> Option<u8> {
        self.controllers.iter().filter_map(|c| c.fan.acknowledged)
            .chain(self.unavailable_hubs.values().filter_map(|h| h.acknowledged))
            .max()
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
        let mut complete = true;
        for ctrl in &mut self.controllers {
            // Always service every hub, even after a previous one failed.
            complete &= ctrl.apply_fan_duty(duty, floor);
        }
        complete
    }

    /// Suspend and exit require a fresh, complete output report on every open
    /// fan hub, including any still held after an RGB, RPM or duty write error.
    pub(crate) fn handover_fans(&mut self, duty: u8, delay: Duration) -> bool {
        let hubs: Vec<_> = self
            .controllers
            .iter_mut()
            .filter_map(|ctrl| match ctrl.family {
                Family::Nzxt { fan_ports, .. } if fan_ports > 0 => Some((ctrl, fan_ports)),
                _ => None,
            })
            .collect();
        if hubs.is_empty() {
            return self.unavailable_hubs.is_empty();
        }
        let duty = duty.clamp(MIN_FAN_DUTY, 100);
        handover_hubs(hubs, delay, |(ctrl, ports)| {
            // A detection already in flight can overwrite the final duty.
            // Keep the normal bounded attempts and never delay the first write.
            if matches!(ctrl.fan_startup, FanStartup::Detecting(_)) {
                ctrl.poll_fans(*ports);
            }
            ctrl.send_fan_duty(*ports, duty, MIN_FAN_DUTY)
                && !matches!(ctrl.fan_startup, FanStartup::Detecting(_))
        }) && self.unavailable_hubs.is_empty()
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
        for ctrl in &mut self.controllers {
            if let Family::Nzxt { fan_ports, .. } = ctrl.family
                && fan_ports > 0
                && ctrl.fan.error.is_none()
            {
                ctrl.poll_fans(fan_ports);
            }
        }
        update_fan_readings(fan_readings(&self.controllers), &mut self.fan_labels, out)
    }

    pub fn poll_fan_rpms(&mut self) -> Vec<(String, u16)> {
        let mut out = Vec::new();
        let _ = self.poll_fan_rpms_into(&mut out);
        out
    }

    /// Black out only outputs assigned to us or still carrying our prior frame.
    /// Opening a hub for fan control does not claim unused lighting headers.
    pub fn blackout(&mut self) {
        let dark_nzxt = [[0u8; 3]; NZXT_MAX_LEDS];
        let dark_aura = [[0u8; 3]; ASUS_AURA_MAX_LEDS];
        for ctrl in &mut self.controllers {
            let needs_clear = |ch: u8| {
                let index = usize::from(ch);
                ctrl.channel_routes[index].is_some()
                    || ctrl.active_leds_written.get(index).is_some_and(|&len| len > 0)
            };
            match ctrl.family {
                Family::Nzxt { channels, .. } => {
                    for ch in 0..channels.min(8) {
                        if !needs_clear(ch) {
                            continue;
                        }
                        for_each_nzxt_stream_packet(&dark_nzxt, ch, ColorOrder::Grb, |pkt| {
                            ctrl.dev.write_complete(pkt).is_ok()
                        });
                    }
                }
                Family::AsusAura => {
                    for (idx, direct, limit) in aura::outputs(ctrl.aura_onboard_leds.unwrap_or(0)) {
                        if !needs_clear(idx as u8) {
                            continue;
                        }
                        let clear_len = if idx == aura::BOARD_SLOT {
                            limit
                        } else {
                            ctrl.max_leds_written[idx].clamp(40, limit)
                        };
                        for_each_aura_direct_packet(
                            direct,
                            &dark_aura[..clear_len],
                            ColorOrder::Rgb,
                            |pkt| {
                                ctrl.dev.write_complete(pkt).is_ok()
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

#[test]
fn installer_product_catalog_matches_discovery_without_duplicate_or_wildcard_ids() {
    let pairs: std::collections::BTreeSet<_> = native_usb_products().collect();
    assert_eq!(pairs.len(), native_usb_products().count());
    assert_eq!(pairs.len(), 23);
    for (vid, pid) in pairs {
        assert_ne!(pid, 0);
        match vid {
            ASUS_VID => assert!(is_asus_aura_hid(vid, pid, ASUS_AURA_USAGE_PAGE, ASUS_AURA_USAGE, 2)),
            NZXT_VID => assert_eq!(catalog::native(vid, pid).unwrap().family, "nzxt"),
            _ => panic!("missing direct driver"),
        }
    }
}

fn init_aura(dev: &ReportDevice) -> Result<(), String> {
    let mut packet = [0u8; 65];
    packet[..5].copy_from_slice(&[0xEC, 0x52, 0x53, 0x00, 0x01]);
    dev.write_complete(&packet)?;
    for ch in 0..=4u8 {
        packet[..6].copy_from_slice(&[0xEC, 0x35, ch, 0x00, 0x00, 0xFF]);
        dev.write_complete(&packet)?;
    }
    Ok(())
}

/// Check HID availability without sending initialization, lighting, or fan reports.
pub fn scan_hid_devices() -> Vec<DiscoveredDevice> {
    let mut mgr = HidOutputManager::new();
    mgr.enumerate_controllers(ScanMode::Probe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    #[test]
    fn busy_hid_discovery_defers_the_scan_without_waiting_on_the_cooling_thread() {
        let _busy = HID_DISCOVERY.lock().unwrap_or_else(|e| e.into_inner());
        let mut manager=HidOutputManager::new();
        assert!(manager.try_rescan(false).is_none());
        assert!(manager.try_rescan(true).is_none());
    }

    #[derive(Default)]
    pub(super) struct FakeDevice {
        packets: RefCell<Vec<Vec<u8>>>,
        results: RefCell<VecDeque<Result<usize, String>>>,
        reports: RefCell<VecDeque<Vec<u8>>>,
        fail_reads: Cell<bool>,
    }

    impl FakeDevice {
        pub(super) fn write(&self, packet: &[u8]) -> Result<usize, String> {
            self.packets.borrow_mut().push(packet.to_vec());
            self.results.borrow_mut().pop_front().unwrap_or(Ok(packet.len()))
        }

        pub(super) fn read_now(&self, buf: &mut [u8]) -> Result<usize, String> {
            if self.fail_reads.get() { return Err("read failed".into()); }
            let Some(report) = self.reports.borrow_mut().pop_front() else { return Ok(0) };
            let n = buf.len().min(report.len());
            buf[..n].copy_from_slice(&report[..n]);
            Ok(n)
        }

        fn count(&self, prefix: &[u8]) -> usize {
            self.packets.borrow().iter().filter(|p| p.starts_with(prefix)).count()
        }
    }

    fn fake(mgr: &HidOutputManager, index: usize) -> &FakeDevice {
        let ReportDevice::Fake(io) = &mgr.controllers[index].dev else { panic!("real device") };
        io
    }

    fn fake_hubs(count: usize) -> HidOutputManager {
        let mut mgr = HidOutputManager::new();
        for index in 0..count {
            let id = format!("nzxt-2022-{index:08x}");
            mgr.last_specs.push(HidControllerSpec {
                id: id.clone(), path_alias: None, name: "Hub".into(),
                vid: NZXT_VID, pid: NZXT_CONTROL_HUB_PID, rgb_channels: 5, fan_ports: 5,
                online: true, is_nzxt: true, is_asus_aura: false,
                aura_onboard_leds: 0,
            });
            mgr.controllers.push(OpenHidController {
                id, path: format!("usb-{index}"), channel_routes: [None; 8],
                physical_id: format!("identity-{index}"),
                vid: NZXT_VID, pid: NZXT_CONTROL_HUB_PID, name: "Hub".into(),
                family: Family::Nzxt { channels: 5, fan_ports: 5 },
                dev: ReportDevice::Fake(FakeDevice::default()),
                aura_onboard_leds: None,
                aura_onboard_failures: 0,
                last_sent: vec![(Vec::new(), None, None); 5],
                max_leds_written: vec![NZXT_MAX_LEDS; 5], active_leds_written: vec![0; 5],
                fan_feedback: NzxtFanFeedback::default(),
                fan_startup: FanStartup::Done,
                consecutive_write_failures: 0, consecutive_read_failures: 0,
                rgb_error: None, retry_telemetry: false, telemetry_retry_at: None,
                fan: FanOutput::default(),
            });
        }
        mgr
    }

    mod aura_onboard;

    // Control Hub 1e71:2022. Two PWM fans, two vacant ports and one DC fan.
    fn running_control_hub_report() -> Vec<u8> {
        let mut report = vec![0; 64];
        report[..2].copy_from_slice(&[0x67, 2]);
        report[16..21].copy_from_slice(&[2, 2, 0, 0, 1]);
        report[24..34].copy_from_slice(&[0xe1, 2, 0xe5, 2, 0, 0, 0, 0, 0x22, 4]);
        report[40..45].copy_from_slice(&[33; 5]);
        report
    }

    #[test]
    fn startup_reuses_a_configured_control_hub_without_spinning_up_the_fans() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].after_scan(ScanMode::Startup, true);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0, "detection drives the hub to full speed");
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2, 1, 0xe8, 3, 1, 0xe8, 3]), 1);
        assert!(mgr.write_fan_duty(33));
        fake(&mgr, 0).reports.borrow_mut().push_back(running_control_hub_report());
        mgr.poll_fan_rpms();
        assert_eq!(mgr.fan_port_rpms(), [(0, 737), (1, 741), (4, 1058)]);
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert!(mgr.write_fan_duty(33));
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 33, 33, 33, 33, 33]), 2);
    }

    #[test]
    fn startup_preserves_detection_on_other_hubs_and_never_delays_emergency_output() {
        let mut mgr = fake_hubs(2);
        mgr.controllers[1].pid = 0x2006;
        mgr.controllers[1].family = Family::Nzxt { channels: 2, fan_ports: 3 };
        for ctrl in &mut mgr.controllers {
            ctrl.after_scan(ScanMode::Startup, true);
        }
        assert!(mgr.write_fan_duty(100));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 100]), 1);
        assert_eq!(fake(&mgr, 1).count(&[0x62, 1, 7, 100]), 1);
        assert_eq!(fake(&mgr, 1).count(&[0x60, 3]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
        mgr.controllers[0].after_scan(ScanMode::Resume, false);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
    }

    #[test]
    fn startup_detects_only_the_unconfigured_hub_once_and_reasserts_unchanged_duty() {
        let mut unknown = running_control_hub_report();
        unknown[16..21].fill(0xff); // RPM can be valid before modes are known.
        let mut mismatched = running_control_hub_report();
        mismatched[17] = 0;
        let mut malformed = running_control_hub_report();
        malformed[44] = 255;
        let mut empty = vec![0; 64];
        empty[0..2].copy_from_slice(&[0x67, 2]);
        let mut voltage = running_control_hub_report();
        voltage[1] = 4;
        for sample in [None, Some(unknown), Some(empty), Some(mismatched), Some(malformed),
            Some(voltage), Some(running_control_hub_report()[..44].to_vec())]
        {
            let mut mgr = fake_hubs(2);
            for ctrl in &mut mgr.controllers {
                ctrl.after_scan(ScanMode::Startup, true);
                ctrl.fan_startup = FanStartup::Checking(Instant::now());
            }
            assert!(mgr.write_fan_duty(35));
            fake(&mgr, 0).reports.borrow_mut().extend(sample);
            fake(&mgr, 1).reports.borrow_mut().push_back(running_control_hub_report());
            mgr.poll_fan_rpms();
            // A read must never trigger detection after a suspend or shutdown.
            assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
            assert_eq!(mgr.fan_feedback_topology()[0].1, 0);
            assert_eq!(mgr.fan_feedback_topology()[1].1, 0b10011);
            for _ in 0..5 {
                assert!(mgr.write_fan_duty(35));
                mgr.poll_fan_rpms();
            }
            assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
            assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 2);
            assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 35]), 2);
            assert_eq!(fake(&mgr, 1).count(&[0x60, 3]), 0);
            assert_eq!(fake(&mgr, 1).count(&[0x62, 1, 31, 35]), 1);

            // The firmware can reset PWM on completion several seconds later.
            fake(&mgr, 0).reports.borrow_mut().push_back(vec![0x61, 3]);
            mgr.poll_fan_rpms();
            assert!(mgr.write_fan_duty(35));
            assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 35]), 3);
            assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        }
    }

    #[test]
    fn startup_never_treats_calibration_speed_or_unverified_ports_as_tuning_feedback() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].after_scan(ScanMode::Startup, true);
        let mut unknown = running_control_hub_report();
        unknown[16..21].fill(0xff);
        fake(&mgr, 0).reports.borrow_mut().extend([running_control_hub_report(), unknown]);
        mgr.poll_fan_rpms();
        assert!(mgr.fan_port_rpms().is_empty());
        mgr.controllers[0].fan_startup = FanStartup::Checking(Instant::now());
        mgr.poll_fan_rpms();
        assert!(mgr.write_fan_duty(39));
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        fake(&mgr, 0).reports.borrow_mut().push_back(running_control_hub_report());
        mgr.poll_fan_rpms();
        assert_eq!(mgr.fan_feedback_topology()[0].1, 0);
        fake(&mgr, 0).reports.borrow_mut().push_back(vec![0x61, 3]);
        mgr.poll_fan_rpms();
        assert!(mgr.fan_port_rpms().is_empty());
        assert!(mgr.write_fan_duty(39));
        let mut stalled = running_control_hub_report();
        stalled[24..26].fill(0);
        fake(&mgr, 0).reports.borrow_mut().push_back(stalled);
        mgr.poll_fan_rpms();
        assert_eq!(mgr.fan_port_rpms(), [(0, 0), (1, 741), (4, 1058)]);
        assert_eq!(mgr.fan_feedback_topology()[0].1, 0b10011);
    }

    #[test]
    fn in_flight_control_hub_detection_cannot_confirm_a_premature_handover() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].after_scan(ScanMode::Normal, true);
        assert!(mgr.write_fan_duty(34));
        // A late firmware fan configuration can still reset the command.
        // Attempt a safe output even while confirmation is unavailable.
        assert!(!mgr.handover_fans(83, Duration::ZERO));
        assert!(fake(&mgr, 0).count(&[0x62, 1, 31, 83]) >= 1);
        fake(&mgr, 0).reports.borrow_mut().push_back(vec![0x61, 3]);
        assert!(mgr.handover_fans(85, Duration::ZERO));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 85]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
    }

    #[test]
    fn startup_busy_first_open_still_checks_status_and_never_restarts_a_running_detection() {
        let mut mgr = fake_hubs(1);
        let mut ctrl = mgr.controllers.pop().unwrap();
        let id = ctrl.physical_id.clone();
        HidOutputManager::defer_busy_hub(&mut mgr.unavailable_hubs, id.clone(), ctrl.pid, ScanMode::Startup, None);
        let mut previous = mgr.begin_hub_scan(ScanMode::Normal);
        HidOutputManager::defer_busy_hub(&mut mgr.unavailable_hubs, id.clone(), ctrl.pid, ScanMode::Normal, previous.remove(&id));
        ctrl.after_open(ScanMode::Normal, mgr.begin_hub_scan(ScanMode::Normal).remove(&id));
        mgr.controllers.push(ctrl);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 1);
        mgr.controllers[0].fan_startup = FanStartup::Checking(Instant::now());
        mgr.poll_fan_rpms();
        assert!(mgr.write_fan_duty(34));
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        let mut state = mgr.begin_hub_scan(ScanMode::Normal);
        let mut replacement = fake_hubs(1);
        replacement.controllers[0].after_open(ScanMode::Normal, state.remove(&id));
        assert_eq!(fake(&replacement, 0).count(&[0x60, 3]), 0);
        assert!(!replacement.handover_fans(66, Duration::ZERO));
        // A real unplug loses both the pending check and the in-flight detection.
        mgr.controllers.clear();
        assert!(mgr.begin_hub_scan(ScanMode::Normal).is_empty());
    }

    #[test]
    fn startup_missing_completion_restores_telemetry_without_restarting_detection() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].after_scan(ScanMode::Normal, true);
        mgr.controllers[0].fan_startup = FanStartup::Detecting(Instant::now());
        mgr.poll_fan_rpms();
        assert!(mgr.needs_fast_rescan());
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 2);
        fake(&mgr, 0).reports.borrow_mut().push_back(running_control_hub_report());
        mgr.poll_fan_rpms();
        assert_eq!(mgr.fan_port_rpms(), [(0, 737), (1, 741), (4, 1058)]);
    }

    #[test]
    fn startup_status_check_survives_an_early_rescan_but_yields_to_handover() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].after_scan(ScanMode::Startup, true);
        assert!(mgr.write_fan_duty(32));
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        mgr.poll_fan_rpms();
        assert!(mgr.write_fan_duty(32));
        let id = mgr.controllers[0].physical_id.clone();
        assert!(matches!(mgr.begin_hub_scan(ScanMode::Normal)[&id].fan_startup, FanStartup::Checking(_)));
        mgr.controllers[0].fan_startup = FanStartup::Checking(Instant::now());
        mgr.poll_fan_rpms();
        assert!(mgr.handover_fans(83, Duration::ZERO));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 83]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
    }

    #[test]
    fn hub_detection_runs_once_per_attachment_or_wake_not_on_rgb_or_rpm_retry() {
        let mut mgr = fake_hubs(2);
        mgr.controllers[0].after_scan(ScanMode::Probe, true);
        assert!(fake(&mgr, 0).packets.borrow().is_empty());
        mgr.controllers[0].after_scan(ScanMode::Normal, true);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 1);
        let ctrl = &mut mgr.controllers[0];
        ctrl.rgb_error = Some("lights".into());
        ctrl.consecutive_read_failures = 2;
        assert!(!ctrl.needs_reopen());
        fake(&mgr, 0).results.borrow_mut().extend([Ok(63), Ok(512)]);
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert!(mgr.needs_fast_rescan());
        mgr.controllers[0].telemetry_retry_at = Some(Instant::now());
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert!(!mgr.needs_fast_rescan());
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 3);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        // A surviving hub and a new one are both enumerated at wake.
        mgr.controllers[0].after_scan(ScanMode::Resume, false);
        mgr.controllers[1].after_scan(ScanMode::Resume, true);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 2);
        assert_eq!(fake(&mgr, 1).count(&[0x60, 3]), 1);
    }

    #[test]
    fn silent_rpm_stream_resubscribes_once_without_detection_or_disturbing_its_sibling() {
        let mut mgr = fake_hubs(2);
        let mut report = [0; 64];
        report[..2].copy_from_slice(&[0x67, 2]);
        report[24..26].copy_from_slice(&900u16.to_le_bytes());
        let stale = Instant::now() - FAN_RPM_MAX_AGE;
        mgr.controllers[0].fan_feedback.observe(&report, 5, stale);
        mgr.controllers[1].fan_feedback.observe(&report, 5, Instant::now());

        // read_timeout(.., 0) returns Ok(0) for a silent stream, not an I/O error.
        assert_eq!(mgr.poll_fan_rpms(), [("Fan 1".into(), 900)]);
        assert_eq!(mgr.fan_feedback_topology()[0].1, 0);
        assert!(mgr.needs_fast_rescan());
        assert!(!mgr.controllers[0].needs_reopen());
        for _ in 0..12 {
            for ctrl in &mut mgr.controllers {
                ctrl.after_scan(ScanMode::Normal, false);
            }
        }
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
        assert_eq!(fake(&mgr, 1).count(&[0x60]), 0);
        assert!(!mgr.needs_fast_rescan());
        assert_eq!(mgr.fan_feedback_topology()[0].1, 0);
        report[24..26].fill(0);
        mgr.controllers[0].fan_feedback.observe(&report, 5, Instant::now());
        assert_eq!(mgr.fan_port_rpms(), [(0, 0), (0, 900)]);
        assert!(mgr.write_fan_duty(100));

        // A subsequent outage is eligible after the cooldown. Subscribe
        // without repeating device detection, even on a previously stopped fan.
        mgr.controllers[0].fan_feedback.observe(&report, 5, stale);
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 1);
        mgr.controllers[0].telemetry_retry_at = Some(Instant::now());
        mgr.controllers[0].after_scan(ScanMode::Normal, false);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 2);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
    }

    #[test]
    fn failed_telemetry_subscription_cannot_storm_during_manual_rescans() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].retry_telemetry = true;
        fake(&mgr, 0).results.borrow_mut().extend([Ok(0), Ok(512)]);
        for _ in 0..12 {
            mgr.controllers[0].after_scan(ScanMode::Normal, false);
        }
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 0);
        assert!(mgr.needs_fast_rescan());
    }

    #[test]
    fn emergency_retry_is_bounded_and_a_new_handle_for_the_same_hub_reasserts_duty() {
        let mut mgr = fake_hubs(1);
        assert!(mgr.write_fan_duty(31));
        fake(&mgr, 0).results.borrow_mut().extend([Ok(0), Ok(63), Ok(0)]);
        assert!(!mgr.write_fan_duty(45));
        assert!(!mgr.write_fan_duty(45));
        assert!(mgr.controllers[0].needs_reopen());
        for _ in 0..10 {
            assert!(!mgr.write_fan_duty(100));
        }
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 100]), 1);
        let mut replacement = fake_hubs(1);
        let ctrl = &mut replacement.controllers[0];
        ctrl.fan.acknowledged = mgr.last_fan_duty();
        ctrl.retry_telemetry = true;
        ctrl.after_scan(ScanMode::Normal, false);
        assert_eq!(fake(&replacement, 0).count(&[0x60, 3]), 0);
        assert_eq!(fake(&replacement, 0).count(&[0x60, 2]), 1);
        assert!(replacement.write_fan_duty(31));
        assert_eq!(fake(&replacement, 0).count(&[0x62, 1, 31, 31]), 1);
    }

    #[test]
    fn native_blackout_skips_unmapped_headers_and_finishes_a_previous_frame() {
        for aura in [false, true] {
            let mut mgr = fake_hubs(1);
            let prefix = if aura {
                mgr.controllers[0].family = Family::AsusAura;
                mgr.last_specs[0].is_nzxt = false;
                mgr.last_specs[0].is_asus_aura = true;
                mgr.last_specs[0].rgb_channels = 3;
                "asus-aura/argb"
            } else {
                "nzxt-hub/ch"
            };
            let ids = [format!("{prefix}1"), format!("{prefix}2")];
            let colors = [[11, 12, 13]; 19];
            mgr.write_zone_slices(|_| Some(&colors), |_| ColorOrder::Rgb, &ids, &ids[..1]);
            assert_eq!(mgr.controllers[0].active_leds_written[..2], [0, 19]);
            fake(&mgr, 0).packets.borrow_mut().clear();
            mgr.blackout();
            {
                let packets = fake(&mgr, 0).packets.borrow();
                assert!(!packets.is_empty());
                for packet in packets.iter() {
                    if aura {
                        assert_eq!(packet[2] & 0x7f, 1, "Only ASUS header 2");
                        assert!(packet[5..].iter().all(|&b| b == 0));
                    } else {
                        assert_eq!(packet[2], 2, "Only NZXT channel 2");
                        if packet[1] != 0xa0 {
                            assert!(packet[4..].iter().all(|&b| b == 0));
                        }
                    }
                }
            }
            assert!(mgr.controllers[0].active_leds_written.iter().all(|n| *n == 0));
            fake(&mgr, 0).packets.borrow_mut().clear();
            mgr.write_zone_slices(|_| Some(&colors), |_| ColorOrder::Rgb, &ids, &ids);
            mgr.blackout();
            assert!(fake(&mgr, 0).packets.borrow().is_empty());

            // A rescan can invalidate routes while the previously sent pixels remain lit.
            mgr.controllers[0].active_leds_written[1] = colors.len();
            mgr.blackout();
            assert!(!fake(&mgr, 0).packets.borrow().is_empty());
        }
    }

    #[test]
    fn aura_short_writes_stop_before_applying_an_incomplete_channel() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].family = Family::AsusAura;
        mgr.last_specs[0].is_nzxt = false;
        mgr.last_specs[0].is_asus_aura = true;
        mgr.last_specs[0].rgb_channels = 3;
        let zones = ["asus-aura/argb1".into()];
        let colors = [vec![[1, 2, 3]; 21]];
        fake(&mgr, 0).results.borrow_mut().extend([Ok(64), Ok(65), Ok(65)]);
        mgr.write_zone_colors(&colors, &[], &zones);
        assert_eq!(fake(&mgr, 0).count(&[0xec, 0x40, 0x80]), 0);
        mgr.write_zone_colors(&colors, &[], &zones);
        assert_eq!(fake(&mgr, 0).count(&[0xec, 0x40, 0x80]), 1);
        assert_eq!(mgr.controllers[0].active_leds_written[0], 21);
    }

    #[test]
    fn fan_topology_tracks_hub_loss_stalls_and_control_recovery_without_relabeling() {
        let mut mgr = fake_hubs(2);
        let mut report = [0; 64];
        report[..2].copy_from_slice(&[0x67, 2]);
        report[24..26].copy_from_slice(&900u16.to_le_bytes());
        mgr.controllers[0].fan_feedback.observe(&report, 5, Instant::now());
        report[32..34].copy_from_slice(&925u16.to_le_bytes());
        mgr.controllers[1].fan_feedback.observe(&report, 5, Instant::now());
        let both = vec![("identity-0".into(), 1), ("identity-1".into(), 17)];
        assert_eq!(mgr.fan_feedback_topology(), both);
        report[32..34].fill(0);
        mgr.controllers[1].fan_feedback.observe(&report, 5, Instant::now());
        assert_eq!(mgr.fan_feedback_topology(), both);
        assert_eq!(mgr.fan_port_rpms(), [(0, 900), (0, 900), (4, 0)]);
        let stale = Instant::now() - FAN_RPM_MAX_AGE;
        mgr.controllers[0].fan_feedback.observe(&report, 5, stale);
        assert_eq!(mgr.fan_feedback_topology(), [("identity-0".into(), 0), ("identity-1".into(), 17)]);
        mgr.controllers[0].fan_feedback.observe(&report, 5, Instant::now());
        assert_eq!(mgr.fan_feedback_topology(), both);
        fake(&mgr, 1).results.borrow_mut().extend([Ok(0), Ok(1)]);
        assert!(!mgr.write_fan_duty(31));
        assert!(!mgr.write_fan_duty(31));
        assert_eq!(mgr.fan_feedback_topology(), [("identity-0".into(), 1), ("identity-1".into(), 0)]);
        assert_eq!(mgr.fan_port_rpms(), [(0, 900)]);
        assert!(mgr.write_fan_duty(100));
        // A recovered writer needs a new sample. A true zero is still valid.
        assert_eq!(mgr.fan_feedback_topology()[1].1, 0);
        mgr.controllers[1].fan_feedback.observe(&report, 5, Instant::now());
        assert_eq!(mgr.fan_feedback_topology(), both);
        mgr.controllers.remove(0);
        assert_eq!(mgr.fan_feedback_topology(), [("identity-1".into(), 17)]);
    }

    #[test]
    fn failed_rgb_frame_never_suppresses_a_fan_emergency_or_releases_rgb_ownership() {
        let mut mgr = fake_hubs(1);
        assert!(mgr.write_fan_duty(31));
        fake(&mgr, 0).results.borrow_mut().extend([Err("LED".into()), Err("LED".into())]);
        let zones = ["nzxt-hub/ch1".into(), "nzxt-hub/ch2".into()];
        let colors = [vec![[1, 2, 3]], vec![[4, 5, 6]]];
        mgr.write_zone_colors(&colors, &[], &zones);
        assert!(mgr.needs_fast_rescan());
        assert!(mgr.write_fan_duty(100));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 100]), 1);
        assert_eq!(mgr.active_vid_pids(), [(NZXT_VID, NZXT_CONTROL_HUB_PID)]);
        assert!(mgr.has_fan_ports());
    }

    #[test]
    fn read_failure_withdraws_rpm_without_disabling_fan_output() {
        let mut mgr = fake_hubs(1);
        assert!(mgr.write_fan_duty(31));
        let mut report = [0; 64];
        report[..2].copy_from_slice(&[0x67, 2]);
        report[24..26].copy_from_slice(&900u16.to_le_bytes());
        mgr.controllers[0].fan_feedback.observe(&report, 5, Instant::now());
        fake(&mgr, 0).fail_reads.set(true);
        assert_eq!(mgr.poll_fan_rpms(), [("Fan 1".into(), 900)]);
        assert!(mgr.poll_fan_rpms().is_empty());
        assert!(mgr.needs_fast_rescan());
        assert!(mgr.write_fan_duty(100));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 100]), 1);
    }

    #[test]
    fn intermittent_hub_failure_preserves_its_ack_and_does_not_spam_healthy_siblings() {
        let mut mgr = fake_hubs(2);
        assert!(mgr.write_fan_duty(90));
        fake(&mgr, 0).results.borrow_mut().extend([Ok(63), Err("offline".into())]);
        assert!(!mgr.write_fan_duty(31));
        assert!(!mgr.write_fan_duty(31));
        for _ in 0..20 {
            assert!(!mgr.write_fan_duty(31), "a quarantined hub cannot acknowledge 31%");
        }
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 31]), 2);
        assert_eq!(fake(&mgr, 1).count(&[0x62, 1, 31, 31]), 1);
        assert_eq!(mgr.last_fan_duty(), Some(90));
        assert!(mgr.handover_fans(mgr.last_fan_duty().unwrap(), Duration::ZERO));
        for index in 0..2 {
            assert_eq!(fake(&mgr, index).count(&[0x62, 1, 31, 90]), 2);
        }
    }

    #[test]
    fn short_rgb_reports_are_never_committed_or_cached_and_padded_reports_are_valid() {
        let mut mgr = fake_hubs(1);
        let zone = ["nzxt-hub/ch1".into()];
        let colors = [vec![[1, 2, 3]]];
        fake(&mgr, 0).results.borrow_mut().extend([Ok(63), Ok(512), Ok(512)]);
        mgr.write_zone_colors(&colors, &[], &zone);
        assert_eq!(fake(&mgr, 0).count(&[0x22, 0xa0]), 0);
        assert_eq!(mgr.controllers[0].active_leds_written[0], 0);
        mgr.write_zone_colors(&colors, &[], &zone);
        mgr.write_zone_colors(&colors, &[], &zone);
        assert_eq!(fake(&mgr, 0).count(&[0x22, 0x10]), 2);
        assert_eq!(fake(&mgr, 0).count(&[0x22, 0xa0]), 1);
        assert_eq!(mgr.controllers[0].active_leds_written[0], 1);
    }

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
    fn duplicate_serial_channels_survive_unplug_cold_start_and_dismissal() {
        let hubs = |ports: &[&str]| {
            let identities: Vec<_> = ports
                .iter()
                .map(|&port| {
                    (
                        "nzxt-2022-aabbccdd".into(),
                        Some("same".into()),
                        port.into(),
                    )
                })
                .collect();
            assign_unique_controller_ids(&identities)
                .into_iter()
                .zip(&identities)
                .map(|(id, identity)| HidControllerSpec {
                    path_alias: lone_serial_alias(&id, identity),
                    id,
                    name: "Hub".into(),
                    vid: NZXT_VID,
                    pid: NZXT_CONTROL_HUB_PID,
                    rgb_channels: 5,
                    fan_ports: 5,
                    online: true,
                    is_nzxt: true,
                    is_asus_aura: false,
                    aura_onboard_leds: 0,
                })
                .collect::<Vec<_>>()
        };
        let pair = hubs(&["usb-a", "usb-b"]);
        let prefixes = native_zone_prefixes(&pair, &[], &[]);
        let prefix_a = prefixes[0].as_deref().unwrap();
        let prefix_b = prefixes[1].as_deref().unwrap();
        assert_ne!(prefix_a, prefix_b);
        assert!(!prefix_a.contains("usb-a"));
        let saved = [format!("{prefix_a}3"), format!("{prefix_b}1")];
        let remaining = hubs(&["usb-a"]);
        let prefix = native_zone_prefixes(&remaining, &saved, &[]);
        assert_eq!(prefix[0].as_deref(), Some(prefix_a));
        let routes = resolve_family_channels(&saved, prefix[0].as_deref().unwrap(), 5);
        assert_eq!(&routes[..3], &[None, None, Some(0)]);
        let dismissed = native_zone_prefixes(&remaining, &[], &saved);
        assert_eq!(dismissed, prefix);
        let reversed = native_zone_prefixes(&hubs(&["usb-b", "usb-a"]), &saved, &[]);
        assert_eq!(reversed, [prefixes[1].clone(), prefixes[0].clone()]);

        // A different physical path cannot inherit the prior channel, even
        // with another positional or family-wide mapping in the same profile.
        let stale = [saved[0].clone(), "nzxt-hub/ch1".into(), "front".into()];
        let moved = native_zone_prefixes(&hubs(&["usb-c"]), &stale, &[]);
        let moved_prefix = moved[0].as_deref().unwrap();
        assert_ne!(moved_prefix, prefix_a);
        assert_eq!(resolve_family_channels(&stale, moved_prefix, 5), [None; 8]);

        // Unique serials with no saved collision keep their normal identity.
        let unique = [format!("{}/ch2", remaining[0].id)];
        let normal = native_zone_prefixes(&remaining, &unique, &[]);
        assert_eq!(normal[0].as_deref(), Some("nzxt-2022-aabbccdd/ch"));
        let mut offline = remaining;
        offline[0].online = false;
        assert_eq!(native_zone_prefixes(&offline, &saved, &[]), [None]);
    }

    #[test]
    fn windows_collection_dedup_keeps_the_device_instance_and_linux_paths_are_exact() {
        let a = r"\\?\hid#vid_0b05&pid_19af&mi_02&col01#7&device_a";
        let b = r"\\?\HID#VID_0B05&PID_19AF&MI_02&COL02#7&device_a";
        let other = r"\\?\hid#vid_0b05&pid_19af&mi_02&col01#7&device_b";
        assert_eq!(physical_hid_key(a), physical_hid_key(b));
        assert_ne!(physical_hid_key(a), physical_hid_key(other));
        assert_eq!(physical_hid_key("/dev/hidraw7"), "/dev/hidraw7");
        assert_eq!(physical_hid_key("collection&color"), "collection&color");
        assert!(normalized_hid_serial(Some("000000")).is_none());
        assert!(normalized_hid_serial(Some("N/A")).is_none());
    }

    #[test]
    fn native_channels_follow_bound_instances_across_reorder_removal_and_dismissal() {
        let hub = |id: &str| HidControllerSpec {
            id: id.into(),
            path_alias: None,
            name: "Hub".into(),
            vid: NZXT_VID,
            pid: NZXT_CONTROL_HUB_PID,
            rgb_channels: 5,
            fan_ports: 5,
            online: true,
            is_nzxt: true,
            is_asus_aura: false,
            aura_onboard_leds: 0,
        };
        let first = hub("nzxt-2022-aaa");
        let second = hub("nzxt-2022-bbb");
        let mut offline = hub("nzxt-2022-offline");
        offline.online = false;
        let mut fan_only = hub("nzxt-2011-fans");
        fan_only.rgb_channels = 0;
        let specs = [second.clone(), first.clone(), offline, fan_only];
        let fresh = native_zone_prefixes(&specs, &[], &[]);
        assert_eq!(fresh[0].as_deref(), Some("nzxt-2022-bbb/ch"));
        assert_eq!(fresh[1].as_deref(), Some("nzxt-2022-aaa/ch"));
        assert!(fresh[2].is_none() && fresh[3].is_none());
        let ids = vec!["nzxt-2022-bbb/ch2".to_string(), "nzxt-2022-aaa/ch1".to_string()];
        let reversed = [first.clone(), second.clone()];
        let routes = native_zone_prefixes(&reversed, &ids, &[]);
        assert_eq!(routes[0], fresh[1]);
        assert_eq!(routes[1], fresh[0]);
        let map_a = resolve_family_channels(&ids, routes[0].as_deref().unwrap(), 5);
        let map_b = resolve_family_channels(&ids, routes[1].as_deref().unwrap(), 5);
        assert_eq!(&map_a[..2], &[Some(1), None]);
        assert_eq!(&map_b[..2], &[None, Some(0)]);
        assert!(is_hardware_namespaced_zone_id(&ids[0]));
        assert!(is_hardware_namespaced_zone_id("asus-19af-abc/argb1"));
        assert!(!is_hardware_namespaced_zone_id("nzxt-custom/ch1"));
        let one = native_zone_prefixes(std::slice::from_ref(&second), &ids, &[]);
        assert_eq!(one[0], fresh[0]);
        let dismissed = native_zone_prefixes(std::slice::from_ref(&first), &[], &ids);
        assert_eq!(dismissed[0], fresh[1]);
        let still_legacy = native_zone_prefixes(&specs, &["nzxt-hub/ch1".into()], &[]);
        assert_eq!(still_legacy[1].as_deref(), Some("nzxt-hub/ch"));
        assert_eq!(still_legacy[0], fresh[0]);
        let remapped = native_zone_prefixes(&specs, &[ids[1].clone(), "nzxt-hub/ch1".into()], &[]);
        assert_eq!(remapped[0].as_deref(), Some("nzxt-hub/ch"));
        assert_eq!(remapped[1], fresh[1]);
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
            let profile = catalog::native(NZXT_VID, pid).expect("fan-only nzxt pid");
            assert_eq!(profile.rgb, 0, "fan-only NZXT 0x{pid:04x} must have 0 native RGB channels");
            assert_eq!(profile.pwm, 3);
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
    fn padded_nzxt_fan_writes_keep_the_hub_online() {
        // The five-port NZXT Control Hub (1e71:2022) advertises 512-byte
        // output reports. Windows HIDAPI counts the padding in a successful write.
        let mut failures = 0;
        let mut error = None;
        for sent in [512, 512, 65, 64] {
            let result = write_hub_duty(5, 31, MIN_FAN_DUTY, |packet| {
                assert_eq!(&packet[..8], &[0x62, 1, 0x1f, 31, 31, 31, 31, 31]);
                Ok(sent)
            });
            let accepted = record_fan_write_outcome(result.err(), &mut failures, &mut error);
            assert!(accepted, "rejected a complete {sent}-byte fan report");
        }
        assert_eq!(failures, 0);
        assert!(error.is_none());
    }

    #[test]
    fn fan_handover_retries_quarantined_hubs_and_requires_every_complete_report() {
        // The first hub accepts its report immediately. The second sees a
        // transport error and then a short write, triggering normal quarantine.
        // The handover still owes that same handle a third attempt.
        for recover in [true, false] {
            let mut attempts = [0; 2];
            let mut consecutive = [0; 2];
            let mut errors = [None, None];
            let ok = handover_hubs(vec![0usize, 1], Duration::ZERO, |&mut index| {
                attempts[index] += 1;
                let result = write_hub_duty(3, 75, MIN_FAN_DUTY, |packet| {
                    assert_eq!(&packet[..6], &[0x62, 1, 0b111, 75, 75, 75]);
                    match (index, attempts[index]) {
                        (0, 1) => Ok(512), // Padded Windows HID report.
                        (1, 1) => Err("USB busy".to_owned()),
                        (1, 2) => Ok(packet.len() - 1),
                        (1, 3) => {
                            assert!(errors[index].is_some());
                            if recover {
                                Ok(packet.len())
                            } else {
                                Err("Disconnected".to_owned())
                            }
                        }
                        _ => panic!("a successful hub was retried or the limit was exceeded"),
                    }
                });
                record_fan_write_outcome(
                    result.err(),
                    &mut consecutive[index],
                    &mut errors[index],
                )
            });
            assert_eq!(ok, recover);
            assert_eq!(attempts, [1, 3]);
            assert_eq!(consecutive, [0, if recover { 0 } else { 3 }]);
        }
    }

    #[test]
    fn a_busy_but_enumerated_hub_cannot_report_successful_handover() {
        let mut mgr = fake_hubs(2);
        assert!(mgr.write_fan_duty(82));
        // The OS still enumerates the original hub but cannot reopen it.
        // The second hub must receive its handover even if the first is busy.
        let mut history = mgr.begin_hub_scan(ScanMode::Normal);
        let id = mgr.controllers.remove(0).physical_id;
        mgr.unavailable_hubs.insert(id.clone(), history.remove(&id).unwrap());
        mgr.last_specs[0].online = false;
        mgr.last_scan_had_offline = true;
        assert!(!mgr.handover_fans(90, Duration::ZERO));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 90]), 1);
        let history = mgr.begin_hub_scan(ScanMode::Normal);
        mgr.controllers.clear();
        mgr.unavailable_hubs = history;
        mgr.last_specs[1].online = false;
        assert!(!mgr.handover_fans(90, Duration::ZERO));
    }

    #[test]
    fn denied_reopens_subscribe_without_repeating_detection_until_detach_or_wake() {
        let mut mgr = fake_hubs(1);
        mgr.controllers[0].after_scan(ScanMode::Normal, true);
        assert!(mgr.write_fan_duty(94));
        mgr.controllers[0].fan_feedback.ever_spun_mask = 0b110;
        let id = mgr.controllers[0].physical_id.clone();
        let active = mgr.begin_hub_scan(ScanMode::Normal);
        let mut ctrl = mgr.controllers.pop().unwrap();
        mgr.unavailable_hubs = active;
        for _ in 0..10 {
            assert_eq!(mgr.fan_feedback_topology(), [(id.clone(), 0)]);
            assert_eq!(mgr.last_fan_duty(), Some(94));
            let busy = mgr.begin_hub_scan(ScanMode::Normal);
            assert!(matches!(busy[&id].fan_startup, FanStartup::Detecting(_)));
            mgr.unavailable_hubs = busy;
        }
        let mut ready = mgr.begin_hub_scan(ScanMode::Normal);
        assert_eq!(ready[&id].ever_spun_mask, 0b110);
        ctrl.after_open(ScanMode::Normal, ready.remove(&id));
        mgr.controllers.push(ctrl);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 3]), 1);
        assert_eq!(fake(&mgr, 0).count(&[0x60, 2]), 2);
        // A busy handle at wake delays detection until the first successful open.
        let pending = mgr.begin_hub_scan(ScanMode::Resume);
        mgr.controllers.clear();
        mgr.unavailable_hubs = pending;
        assert!(matches!(mgr.begin_hub_scan(ScanMode::Normal)[&id].fan_startup, FanStartup::Detect));
        // Absent from enumeration means a real detach. Forget the old identity.
        assert!(mgr.begin_hub_scan(ScanMode::Normal).is_empty());
        assert_eq!(mgr.last_fan_duty(), None);
        assert!(mgr.handover_fans(90, Duration::ZERO));
    }

    #[test]
    fn fan_handover_does_not_treat_a_failed_last_hub_as_absent() {
        let mut attempts = 0;
        assert!(!handover_hubs(vec![()], Duration::ZERO, |_| {
            attempts += 1;
            false
        }));
        assert_eq!(attempts, 3);
    }

    #[test]
    fn last_fan_duty_survives_retry_cache_clear() {
        let mut mgr = fake_hubs(1);
        assert_eq!(mgr.last_fan_duty(), None);
        assert!(mgr.write_fan_duty(45));
        mgr.controllers[0].fan.refresh = true;
        assert_eq!(mgr.last_fan_duty(), Some(45));
        assert!(mgr.write_fan_duty(45));
        assert_eq!(fake(&mgr, 0).count(&[0x62, 1, 31, 45]), 2);
    }

    #[test]
    fn dismissed_native_output_never_receives_its_saved_or_fallback_frame() {
        for prefix in ["nzxt-hub/ch", "asus-aura/argb", "nzxt-hub:serial/ch"] {
            let removed = format!("{prefix}1");
            let second = format!("{prefix}2");
            let dismissed = [removed.clone(), "old-strip".to_string()];
            let ids = [second, removed.clone(), "old-strip".into()];
            let resolved = resolve_family_channels_with_dismissed(&ids, &dismissed, prefix, 3);
            assert_eq!(resolved[..3], [None, Some(0), None], "{prefix}");
            let only_removed = ["old-strip".to_string(), removed];
            assert_eq!(
                resolve_family_channels_with_dismissed(&only_removed, &dismissed, prefix, 3),
                [None; 8]
            );
        }
        let legacy = ["old-strip".to_string(), "existing".to_string()];
        let map = resolve_family_channels_with_dismissed(&legacy, &legacy[..1], "nzxt-hub/ch", 2);
        assert_eq!(map[..2], [None, Some(1)]);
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

    #[test]
    fn nzxt_feedback_expires_without_a_complete_matching_report() {
        let mut hub = NzxtFanFeedback::default();
        let start = Instant::now();
        let deadline = start + FAN_RPM_MAX_AGE;
        let just_before = deadline - Duration::from_millis(1);
        assert!(hub.readings(start).next().is_none());
        let mut packet = [0u8; 64];
        packet[..2].copy_from_slice(&[0x67, 0x02]);
        packet[32..34].copy_from_slice(&1720u16.to_le_bytes());
        hub.observe(&packet, 5, start);
        assert_eq!(hub.readings(start).collect::<Vec<_>>(), [(4, 1720)]);
        // A short transfer, the wrong report type and an empty read must
        // neither overwrite the last good sample nor extend its lifetime.
        hub.observe(&packet[..44], 5, just_before);
        packet[1] = 0x01;
        hub.observe(&packet, 5, just_before);
        hub.observe(&[], 5, just_before);
        assert_eq!(hub.readings(just_before).next(), Some((4, 1720)));
        assert!(hub.readings(deadline).next().is_none());
        packet[1] = 0x02;
        packet[32..34].fill(0);
        hub.observe(&packet, 5, deadline);
        assert_eq!(hub.readings(deadline).collect::<Vec<_>>(), [(4, 0)]);
        hub.invalidate();
        assert!(hub.readings(deadline).next().is_none());
        hub.observe(&packet, 5, deadline);
        assert_eq!(hub.readings(deadline).collect::<Vec<_>>(), [(4, 0)]);
    }

    #[test]
    fn nzxt_feedback_refreshes_steady_rpm_per_hub_and_withdraws_stale_labels() {
        let start = Instant::now();
        let mut stopped_reporting = NzxtFanFeedback::default();
        let mut steady = NzxtFanFeedback::default();
        let mut packet = [0u8; 64];
        packet[..2].copy_from_slice(&[0x67, 0x02]);
        packet[24..26].copy_from_slice(&1234u16.to_le_bytes());
        stopped_reporting.observe(&packet, 3, start);
        packet[24..26].copy_from_slice(&1500u16.to_le_bytes());
        steady.observe(&packet, 3, start);
        let mut labels = Default::default();
        let mut out = Vec::new();
        let readings = |now, steady: &NzxtFanFeedback| {
            stopped_reporting.readings(now).chain(steady.readings(now)).collect::<Vec<_>>()
        };
        assert!(update_fan_readings(readings(start, &steady), &mut labels, &mut out));
        assert_eq!(out, [("Fan 1".into(), 1234), ("Fan 1 #2".into(), 1500)]);
        let next_report = start + Duration::from_secs(2);
        steady.observe(&packet, 3, next_report);
        let now = start + FAN_RPM_MAX_AGE;
        assert!(update_fan_readings(readings(now, &steady), &mut labels, &mut out));
        assert_eq!(out, [("Fan 1".into(), 1500)]);
        let now = next_report + FAN_RPM_MAX_AGE;
        assert!(update_fan_readings(readings(now, &steady), &mut labels, &mut out));
        assert!(out.is_empty());
        assert!(!update_fan_readings(readings(now, &steady), &mut labels, &mut out));
    }

    #[test]
    fn fan_readings_cover_multiple_hubs_and_reuse_unchanged_labels() {
        let mut labels = Default::default();
        let mut out = Vec::new();
        let mut readings: Vec<(u8, u16)> = (0..6)
            .flat_map(|hub| (0..5).map(move |port| (port, 1000 + hub)))
            .collect();
        assert!(update_fan_readings(readings.clone(), &mut labels, &mut out));
        assert_eq!(out.len(), 30);
        assert_eq!(out[0], ("Fan 1".into(), 1000));
        assert_eq!(out[29], ("Fan 5 #6".into(), 1005));
        let label = out[29].0.as_ptr();
        assert!(!update_fan_readings(readings.clone(), &mut labels, &mut out));
        readings[29].1 = 0;
        assert!(update_fan_readings(readings.clone(), &mut labels, &mut out));
        assert_eq!(out[29].1, 0);
        assert_eq!(label, out[29].0.as_ptr());
        readings.truncate(5);
        assert!(update_fan_readings(readings, &mut labels, &mut out));
        assert_eq!(out.len(), 5);
    }
}
