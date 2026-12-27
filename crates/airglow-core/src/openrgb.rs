//! OpenRGB SDK TCP client (discovery, controller metadata parsing, and UpdateLEDs streaming).

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::ColorOrder;

mod full_frame;
mod network;
mod resize;
mod setup;
pub use network::{OpenRgbNetworkLighting, OpenRgbNetworkProvider};
pub use setup::{
    OpenRgbLink, OpenRgbModeStatus, OpenRgbResizeRequest, OpenRgbSegment, OpenRgbZoneSetup,
};

const ORGB_MAGIC: &[u8; 4] = b"ORGB";
const PKT_REQUEST_CONTROLLER_COUNT: u32 = 0;
const PKT_REQUEST_CONTROLLER_DATA: u32 = 1;
const PKT_REQUEST_PROTOCOL_VERSION: u32 = 40;
const PKT_SET_CLIENT_NAME: u32 = 50;
const PKT_DEVICE_LIST_UPDATED: u32 = 100;
const PKT_UPDATE_LEDS: u32 = 1050;
const PKT_UPDATE_ZONE_LEDS: u32 = 1051;
const PKT_SET_CUSTOM_MODE: u32 = 1100;
const PKT_UPDATE_MODE: u32 = 1101;
// Normal discovery and frames stay indexed, including on an SDK 6 server.
// Only an explicit managed setup transaction uses SDK 6 IDs and ACKs.
const SDK_VERSION: u32 = 5;
const MAX_CONTROLLERS: usize = 256;
const MAX_ENUMERATION_BYTES: usize = 32 * 1024 * 1024;
const MAX_ZONES_PER_CONTROLLER: usize = 4096;
const MAX_ZONE_LEDS: usize = u16::MAX as usize;
const ZONE_SIZE_EFFECTS_ONLY: u32 = 1;
const CONTROLLER_HIDDEN: u32 = 1 << 3;
const MAX_SKIPPED_ASYNC_PACKETS: usize = 16;
const LIVENESS_DEADLINE: Duration = Duration::from_millis(100);
const LIVENESS_PER_READ_MAX: Duration = Duration::from_millis(50);
const PACKET_READ_TIMEOUT: Duration = Duration::from_millis(300);
const PACKET_READ_DEADLINE: Duration = Duration::from_secs(1);
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);

fn remaining_timeout(deadline: Instant, per_read_cap: Duration) -> Option<Duration> {
    let rem = deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
        None
    } else {
        Some(rem.min(per_read_cap))
    }
}

struct ResetBoolGuard(Arc<AtomicBool>);

impl Drop for ResetBoolGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Largest per-channel step (out of 255) that counts as an invisible "creep" change.
const CREEP_MAX_STEP: u8 = 2;
/// LEDs whose brightest channel is below this always send: 1-step changes near black show.
const CREEP_DIM_PEAK: u8 = 24;
/// A controller whose LEDs only crept is updated at most this often. If an effect stops right
/// after a held-back frame, the LEDs stay at most `CREEP_MAX_STEP` off until the engine's
/// 5 s hardware keepalive pushes the final frame again.
const CREEP_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameChange {
    None,
    Creep,
    Visible,
}

/// Compares a frame with the one last sent to a controller. Slow effects (a speed-14
/// gradient moves about 0.1 step per LED per frame) differ by a single step on some LED
/// almost every tick; those frames are `Creep`, anything larger or on a dim LED is `Visible`.
fn classify_change(prev: &[[u8; 3]], next: &[[u8; 3]]) -> FrameChange {
    if prev.len() != next.len() {
        return FrameChange::Visible;
    }
    let mut crept = false;
    for (a, b) in prev.iter().zip(next) {
        if a == b {
            continue;
        }
        let step = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
        let peak = a.iter().chain(b).copied().max().unwrap_or(0);
        if step > CREEP_MAX_STEP || peak < CREEP_DIM_PEAK {
            return FrameChange::Visible;
        }
        crept = true;
    }
    if crept {
        FrameChange::Creep
    } else {
        FrameChange::None
    }
}

/// Whether a controller needs this frame: always on keepalive or first send, never when
/// unchanged, immediately for visible changes, and creep changes once `CREEP_INTERVAL` passed.
fn should_send(
    prev: Option<&[[u8; 3]]>,
    last_send_at: Option<Instant>,
    next: &[[u8; 3]],
    now: Instant,
    force: bool,
) -> bool {
    if force {
        return true;
    }
    let Some(prev) = prev else {
        return true;
    };
    match classify_change(prev, next) {
        FrameChange::None => false,
        FrameChange::Visible => true,
        FrameChange::Creep => {
            last_send_at.is_none_or(|at| now.duration_since(at) >= CREEP_INTERVAL)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRgbZoneType {
    Single,
    Linear,
    Matrix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbZoneInfo {
    pub index: usize,
    pub name: String,
    pub zone_type: OpenRgbZoneType,
    pub led_count: usize,
    pub leds_min: usize,
    pub leds_max: usize,
    pub start_led: usize,
    pub matrix_rows: usize,
    pub matrix_cols: usize,
    pub matrix_map: Vec<i32>,
    pub setup: OpenRgbZoneSetup,
}

/// Full controller metadata parsed from `PKT_REQUEST_CONTROLLER_DATA` for Direct-mode switching,
/// hardware zone synthesis, duplicate-device disambiguation, and HID deduplication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbControllerMeta {
    pub index: u32,
    pub device_type: i32,
    pub name: String,
    pub slug: String,
    pub vendor: String,
    pub description: String,
    pub version: String,
    pub serial: String,
    pub location: String,
    pub location_key: String,
    pub led_count: usize,
    pub zones: Vec<OpenRgbZoneInfo>,
    pub active_mode: i32,
    pub direct_mode_index: Option<i32>,
    pub has_direct_mode: bool,
    pub usb_vid_pid: Option<(u16, u16)>,
    /// True only when the connected socket identifies another machine.
    /// USB identifiers and device-node numbers belong to that machine.
    pub remote_sdk: bool,
    pub link: OpenRgbLink,
}

impl OpenRgbControllerMeta {
    /// Canonical zone ID for zone `zone_index` of this controller (`openrgb:<slug>:<loc>/z<N>`).
    pub fn zone_id(&self, zone_index: usize) -> String {
        format!("openrgb:{}:{}/z{}", self.slug, self.location_key, zone_index)
    }

    /// True when this OpenRGB controller represents a USB HID device already owned by Airglow's
    /// native HID driver (so Airglow never double-drives the same hardware over both HID and OpenRGB).
    pub fn matches_native_hid(&self, native_vid_pids: &[(u16, u16)]) -> bool {
        if self.remote_sdk || native_vid_pids.is_empty() {
            return false;
        }
        // When OpenRGB reports a concrete USB VID/PID, trust exact matching instead of falling
        // through to name heuristics (so e.g. an external ASUS Aura Terminal 0x1889 or fan-only
        // NZXT 0x2011 hub is never blocked when another native ASUS/NZXT HID device is open).
        if let Some(vp) = self.usb_vid_pid {
            return native_vid_pids.contains(&vp);
        }
        // On Linux the worker has already resolved every open native RGB
        // path to its exact VID/PID. A different hidraw node must not be
        // suppressed just because a fan-only hub has a similar product name.
        if hid_location(&self.location).is_some_and(|path| path.starts_with("/dev/hidraw")) {
            return false;
        }
        let lower_name = self.name.to_ascii_lowercase();
        let is_hid_loc = hid_location(&self.location).is_some();
        let has_asus_hid = native_vid_pids.iter().any(|&(v, _)| v == crate::devices::ASUS_VID);
        if has_asus_hid
            && is_hid_loc
            && lower_name.contains("aura")
            && (lower_name.contains("motherboard")
                || lower_name.contains("led controller")
                || lower_name.contains("addressable"))
        {
            return true;
        }
        let has_nzxt_hid = native_vid_pids.iter().any(|&(v, _)| v == crate::devices::NZXT_VID);
        has_nzxt_hid
            && lower_name.contains("nzxt")
            && (lower_name.contains("hue")
                || lower_name.contains("smart device")
                || lower_name.contains("control hub")
                || lower_name.contains("rgb & fan")
                || lower_name.contains("rgb and fan"))
    }
}

/// Precomputed routing plan from Airglow zone indices to connected OpenRGB controllers, plus a
/// `skip_fallback` mask marking OpenRGB controllers already driven directly via native USB HID.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRgbZoneRoutes {
    /// Slot numbers are only valid for the connection that supplied them.
    pub session_id: u64,
    pub has_openrgb_zones: bool,
    pub routes: Vec<(usize, Vec<usize>)>,
    pub route_zones: Vec<(usize, Vec<(u32, usize)>)>,
    pub skip_fallback: Vec<bool>,
}

/// Resolve the editor's saved IDs against a single ordered SDK inventory.
/// Each `route_zones` entry maps a controller slot to (zone number, saved ID
/// index) pairs. Legacy model-only IDs can move as a group when another
/// explicit binding is added, so compare assignments before changing a layout.
///
/// This pure preview has no writable session (generation zero). The hardware
/// worker builds its own plan against its current connection and native slots.
pub fn inventory_routes(
    meta: &[OpenRgbControllerMeta],
    native_vid_pids: &[(u16, u16)],
    zone_ids: &[String],
    dismissed_ids: &[String],
) -> OpenRgbZoneRoutes {
    OpenRgbClient::route_inventory(
        meta,
        meta.len(),
        |slot| meta[slot].link.native_owned,
        0,
        native_vid_pids,
        zone_ids,
        dismissed_ids,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbControllerInfo {
    pub index: u32,
    pub name: String,
    pub led_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbStatus {
    /// A scan or a newly launched service is still starting up.
    pub starting: bool,
    /// The SDK answered, including a valid response with zero controllers.
    /// Only the client itself owns and tracks a writable stream.
    pub connected: bool,
    pub controller_count: u32,
    pub message: String,
    pub controllers: Vec<OpenRgbControllerInfo>,
}

impl OpenRgbStatus {
    pub fn has_controllers(&self) -> bool {
        self.connected && self.controller_count > 0
    }
}

/// Lower-case, hyphen-separated form of a controller name, as used inside zone ids.
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub fn encode_packet_into(device_idx: u32, pkt_type: u32, payload: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(16 + payload.len());
    out.extend_from_slice(ORGB_MAGIC);
    out.extend_from_slice(&device_idx.to_le_bytes());
    out.extend_from_slice(&pkt_type.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}

pub fn encode_packet(device_idx: u32, pkt_type: u32, payload: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(16 + payload.len());
    encode_packet_into(device_idx, pkt_type, payload, &mut buf);
    buf
}

#[inline]
fn append_reordered_orgb_colors(colors: &[[u8; 3]], order: ColorOrder, out: &mut Vec<u8>) {
    let n = colors.len();
    if n == 0 {
        return;
    }
    let byte_len = n * 4;
    out.reserve(byte_len);
    let old_len = out.len();
    // SAFETY: `out.reserve(byte_len)` guarantees at least `byte_len` writable bytes starting at
    // `out.as_mut_ptr().add(old_len)`; we initialize every single byte before calling `set_len`.
    unsafe {
        let mut dst = out.as_mut_ptr().add(old_len);
        match order {
            ColorOrder::Rgb => {
                for &[r, g, b] in colors {
                    let word = u32::from_le_bytes([r, g, b, 0]);
                    std::ptr::write_unaligned(dst as *mut u32, word);
                    dst = dst.add(4);
                }
            }
            ColorOrder::Rbg => {
                for &[r, g, b] in colors {
                    let word = u32::from_le_bytes([r, b, g, 0]);
                    std::ptr::write_unaligned(dst as *mut u32, word);
                    dst = dst.add(4);
                }
            }
            ColorOrder::Bgr => {
                for &[r, g, b] in colors {
                    let word = u32::from_le_bytes([b, g, r, 0]);
                    std::ptr::write_unaligned(dst as *mut u32, word);
                    dst = dst.add(4);
                }
            }
            ColorOrder::Brg => {
                for &[r, g, b] in colors {
                    let word = u32::from_le_bytes([b, r, g, 0]);
                    std::ptr::write_unaligned(dst as *mut u32, word);
                    dst = dst.add(4);
                }
            }
            ColorOrder::Gbr => {
                for &[r, g, b] in colors {
                    let word = u32::from_le_bytes([g, b, r, 0]);
                    std::ptr::write_unaligned(dst as *mut u32, word);
                    dst = dst.add(4);
                }
            }
            ColorOrder::Grb => {
                for &[r, g, b] in colors {
                    let word = u32::from_le_bytes([g, r, b, 0]);
                    std::ptr::write_unaligned(dst as *mut u32, word);
                    dst = dst.add(4);
                }
            }
        }
        out.set_len(old_len + byte_len);
    }
}

pub fn encode_update_leds_into(colors: &[[u8; 3]], order: ColorOrder, out: &mut Vec<u8>) {
    let count = colors.len().min(u16::MAX as usize);
    let body_len = 2 + count * 4;
    let total_size = 4 + body_len as u32;
    out.clear();
    out.reserve(total_size as usize);
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    append_reordered_orgb_colors(&colors[..count], order, out);
}

#[inline]
fn append_packet_frame(device_idx: u32, pkt_type: u32, payload: &[u8], out: &mut Vec<u8>) {
    out.reserve(16 + payload.len());
    out.extend_from_slice(ORGB_MAGIC);
    out.extend_from_slice(&device_idx.to_le_bytes());
    out.extend_from_slice(&pkt_type.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
}

#[inline]
fn append_update_leds_packet(
    device_idx: u32,
    colors: &[[u8; 3]],
    order: ColorOrder,
    out: &mut Vec<u8>,
) {
    let count = colors.len().min(u16::MAX as usize);
    let total_size = (6 + count * 4) as u32;
    out.reserve(16 + total_size as usize);
    out.extend_from_slice(ORGB_MAGIC);
    out.extend_from_slice(&device_idx.to_le_bytes());
    out.extend_from_slice(&PKT_UPDATE_LEDS.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    append_reordered_orgb_colors(&colors[..count], order, out);
}

#[inline]
fn append_update_zone_leds_packet(
    device_idx: u32,
    zone_idx: u32,
    colors: &[[u8; 3]],
    order: ColorOrder,
    out: &mut Vec<u8>,
) {
    let count = colors.len().min(u16::MAX as usize);
    let total_size = (10 + count * 4) as u32;
    out.reserve(16 + total_size as usize);
    out.extend_from_slice(ORGB_MAGIC);
    out.extend_from_slice(&device_idx.to_le_bytes());
    out.extend_from_slice(&PKT_UPDATE_ZONE_LEDS.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&zone_idx.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    append_reordered_orgb_colors(&colors[..count], order, out);
}

pub fn encode_update_leds(colors: &[[u8; 3]], order: ColorOrder) -> Vec<u8> {
    let mut buf = Vec::with_capacity(6 + colors.len().min(u16::MAX as usize) * 4);
    encode_update_leds_into(colors, order, &mut buf);
    buf
}

/// Encodes a `NET_PACKET_ID_RGBCONTROLLER_UPDATEMODE` (`1101`) payload selecting `mode_idx`
/// with the exact protocol-matched `raw_mode_bytes` received from `PKT_REQUEST_CONTROLLER_DATA`.
pub fn encode_update_mode(mode_idx: i32, raw_mode_bytes: &[u8]) -> Vec<u8> {
    let total_size = (8 + raw_mode_bytes.len()) as u32;
    let mut buf = Vec::with_capacity(total_size as usize);
    buf.extend_from_slice(&total_size.to_le_bytes());
    buf.extend_from_slice(&mode_idx.to_le_bytes());
    buf.extend_from_slice(raw_mode_bytes);
    buf
}

/// Resamples `src` cleanly to `target_len` LEDs into `out` (reusing `out`'s allocation) so
/// fallback OpenRGB pushes match each controller's real `led_count` instead of truncating or
/// leaving tail LEDs dark.
pub fn resample_colors_into(src: &[[u8; 3]], target_len: usize, out: &mut Vec<[u8; 3]>) {
    out.clear();
    append_resampled_colors(src, target_len, out);
}

fn append_resampled_colors(src: &[[u8; 3]], target_len: usize, out: &mut Vec<[u8; 3]>) {
    if src.is_empty() || target_len == 0 {
        return;
    }
    if src.len() == target_len {
        out.extend_from_slice(src);
        return;
    }
    out.reserve(target_len);
    if target_len == 1 {
        let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
        for &c in src {
            r += c[0] as u64;
            g += c[1] as u64;
            b += c[2] as u64;
        }
        let n = src.len() as u64;
        out.push([(r / n) as u8, (g / n) as u8, (b / n) as u8]);
        return;
    }
    if src.len() == 1 {
        out.resize(out.len() + target_len, src[0]);
        return;
    }
    let last_src = (src.len() - 1) as f32;
    let last_dst = (target_len - 1) as f32;
    for i in 0..target_len {
        let pos = (i as f32 / last_dst) * last_src;
        let lo = (pos.floor() as usize).min(src.len() - 1);
        let hi = (lo + 1).min(src.len() - 1);
        let frac = pos - lo as f32;
        let a = src[lo];
        let b = src[hi];
        out.push([
            (a[0] as f32 + (b[0] as f32 - a[0] as f32) * frac).round() as u8,
            (a[1] as f32 + (b[1] as f32 - a[1] as f32) * frac).round() as u8,
            (a[2] as f32 + (b[2] as f32 - a[2] as f32) * frac).round() as u8,
        ]);
    }
}

#[inline]
fn reorder_rgb(c: [u8; 3], order: ColorOrder) -> [u8; 3] {
    let [r, g, b] = c;
    match order {
        ColorOrder::Rgb => [r, g, b],
        ColorOrder::Rbg => [r, b, g],
        ColorOrder::Bgr => [b, g, r],
        ColorOrder::Brg => [b, r, g],
        ColorOrder::Gbr => [g, b, r],
        ColorOrder::Grb => [g, r, b],
    }
}

/// A custom host can resolve to loopback or to the machine's own LAN address.
/// Compare the connected socket's addresses, including IPv4-mapped IPv6.
/// Inconclusive comparisons retain the native duplicate protection.
fn remote_sdk_peer(local: Option<SocketAddr>, peer: Option<SocketAddr>) -> bool {
    let (Some(local), Some(peer)) = (local, peer) else {
        return false;
    };
    let local = local.ip().to_canonical();
    let peer = peer.ip().to_canonical();
    let unicast = |ip: IpAddr| {
        !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast() || v4.octets()[0] == 0)
    };
    local != peer && local.is_ipv4() == peer.is_ipv4() && unicast(local) && unicast(peer)
}

fn resolve_socket_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return Err(format!("Invalid address :{port}"));
    }
    // Minimal Linux images may omit localhost in /etc/hosts or map it only
    // to ::1. Never send this special-use name to an external DNS resolver.
    if trimmed.eq_ignore_ascii_case("localhost") || trimmed.eq_ignore_ascii_case("localhost.") {
        return Ok(vec![
            SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port)),
            SocketAddr::from((std::net::Ipv6Addr::LOCALHOST, port)),
        ]);
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let addr_str = format!("{trimmed}:{port}");
    if let Ok(addr) = addr_str.parse::<SocketAddr>() {
        return Ok(vec![addr]);
    }
    match (trimmed, port).to_socket_addrs() {
        Ok(iter) => {
            let mut addrs: Vec<SocketAddr> = iter.collect();
            if addrs.is_empty() {
                return Err(format!("Could not resolve {addr_str}"));
            }
            // Prefer IPv4 first (OpenRGB SDK binds 127.0.0.1 by default, avoiding an IPv6 timeout
            // when the user enters "localhost").
            addrs.sort_by_key(|a| !a.is_ipv4());
            Ok(addrs)
        }
        Err(_) => Err(format!("Invalid address {addr_str}")),
    }
}

struct ConnectedSession {
    stream: TcpStream,
    protocol: u32,
    controllers: Vec<OpenRgbControllerInfo>,
    controller_meta: Vec<OpenRgbControllerMeta>,
    mode_packets: Vec<ControllerMode>,
}

struct ProbeOutcome {
    probe_gen: u64,
    status: OpenRgbStatus,
    session: Option<ConnectedSession>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamLiveness {
    Alive,
    DeviceListUpdated,
    Dead,
}

/// The SDK writer shares a thread with fan control. A socket timeout applies
/// to just one send, so charge partial and interrupted sends to the same budget.
fn write_batch_with_budget(
    mut bytes: &[u8],
    mut budget: impl FnMut() -> Option<Duration>,
    mut send: impl FnMut(&[u8], Duration) -> std::io::Result<usize>,
) -> bool {
    while !bytes.is_empty() {
        let Some(timeout) = budget() else {
            return false;
        };
        match send(bytes, timeout) {
            Ok(0) => return false,
            Ok(n) => bytes = &bytes[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    true
}

fn check_stream_liveness(stream: &mut TcpStream) -> StreamLiveness {
    check_stream_liveness_with_deadline(stream, Instant::now() + LIVENESS_DEADLINE)
}

fn check_stream_liveness_with_deadline(
    stream: &mut TcpStream,
    deadline: Instant,
) -> StreamLiveness {
    if stream.set_nonblocking(true).is_err() {
        return StreamLiveness::Dead;
    }
    let mut state = StreamLiveness::Alive;
    let mut hdr = [0u8; 16];
    let mut drain = [0u8; 4096];
    let mut initial_read_done = false;
    for pkt_idx in 0..MAX_SKIPPED_ASYNC_PACKETS {
        if pkt_idx > 0 && Instant::now() >= deadline {
            state = StreamLiveness::Dead;
            break;
        }
        let mut hdr_read = 0usize;
        let mut eof_or_err = false;
        let mut would_block_idle = false;
        while hdr_read < hdr.len() {
            if initial_read_done && Instant::now() >= deadline {
                eof_or_err = true;
                break;
            }
            initial_read_done = true;
            match stream.read(&mut hdr[hdr_read..]) {
                Ok(0) => {
                    eof_or_err = true;
                    break;
                }
                Ok(n) => hdr_read += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if hdr_read == 0 {
                        would_block_idle = true;
                        break;
                    }
                    // Header arrived split across TCP segments; wait within the shared deadline.
                    if stream.set_nonblocking(false).is_err() {
                        eof_or_err = true;
                        break;
                    }
                    while hdr_read < hdr.len() {
                        let Some(timeout) = remaining_timeout(deadline, LIVENESS_PER_READ_MAX)
                        else {
                            eof_or_err = true;
                            break;
                        };
                        if stream.set_read_timeout(Some(timeout)).is_err() {
                            eof_or_err = true;
                            break;
                        }
                        match stream.read(&mut hdr[hdr_read..]) {
                            Ok(0) => {
                                eof_or_err = true;
                                break;
                            }
                            Ok(n) => hdr_read += n,
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    ErrorKind::Interrupted
                                        | ErrorKind::TimedOut
                                        | ErrorKind::WouldBlock
                                ) && Instant::now() < deadline => {}
                            Err(_) => {
                                eof_or_err = true;
                                break;
                            }
                        }
                    }
                    if !eof_or_err && stream.set_nonblocking(true).is_err() {
                        eof_or_err = true;
                    }
                    break;
                }
                Err(_) => {
                    eof_or_err = true;
                    break;
                }
            }
        }
        if would_block_idle {
            break;
        }
        if eof_or_err || hdr_read < hdr.len() || &hdr[0..4] != ORGB_MAGIC {
            state = StreamLiveness::Dead;
            break;
        }
        let pkt_type = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
        let body_len = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
        if body_len > 4 * 1024 * 1024 {
            state = StreamLiveness::Dead;
            break;
        }
        if pkt_type == PKT_DEVICE_LIST_UPDATED {
            // Caller disconnects immediately on DeviceListUpdated, so no need to drain body.
            state = StreamLiveness::DeviceListUpdated;
            break;
        }
        // Only a drained queue is safe. The next uninspected header might
        // invalidate the very controller indexes we are about to write.
        if pkt_idx + 1 == MAX_SKIPPED_ASYNC_PACKETS {
            state = StreamLiveness::Dead;
            break;
        }
        if body_len > 0 {
            if stream.set_nonblocking(false).is_err() {
                state = StreamLiveness::Dead;
                break;
            }
            let mut rem = body_len;
            while rem > 0 {
                let Some(timeout) = remaining_timeout(deadline, LIVENESS_PER_READ_MAX) else {
                    state = StreamLiveness::Dead;
                    break;
                };
                if stream.set_read_timeout(Some(timeout)).is_err() {
                    state = StreamLiveness::Dead;
                    break;
                }
                let take = rem.min(drain.len());
                match stream.read(&mut drain[..take]) {
                    Ok(0) => {
                        state = StreamLiveness::Dead;
                        break;
                    }
                    Ok(got) => rem -= got,
                    Err(e)
                        if matches!(
                            e.kind(),
                            ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                        ) && Instant::now() < deadline => {}
                    Err(_) => {
                        state = StreamLiveness::Dead;
                        break;
                    }
                }
            }
            if state == StreamLiveness::Dead {
                break;
            }
            if stream.set_nonblocking(true).is_err() {
                state = StreamLiveness::Dead;
                break;
            }
        }
    }
    if stream.set_nonblocking(false).is_err() && state == StreamLiveness::Alive {
        state = StreamLiveness::Dead;
    }
    if state == StreamLiveness::Alive && stream.set_read_timeout(Some(PACKET_READ_TIMEOUT)).is_err() {
        return StreamLiveness::Dead;
    }
    state
}

fn connect_and_handshake(
    host: &str,
    port: u16,
) -> (OpenRgbStatus, Option<ConnectedSession>) {
    let addrs = match resolve_socket_addrs(host, port) {
        Ok(a) => a,
        Err(msg) => {
            return (
                OpenRgbStatus {
                    starting: false,
                    connected: false,
                    controller_count: 0,
                    message: msg,
                    controllers: Vec::new(),
                },
                None,
            );
        }
    };

    let mut connected_stream: Option<TcpStream> = None;
    for addr in addrs.iter().take(4) {
        if let Ok(s) = TcpStream::connect_timeout(addr, Duration::from_millis(220)) {
            connected_stream = Some(s);
            break;
        }
    }
    let Some(mut stream) = connected_stream else {
        return (
            OpenRgbStatus {
                starting: false,
                connected: false,
                controller_count: 0,
                message: format!("OpenRGB SDK offline at {}:{port}", host.trim()),
                controllers: Vec::new(),
            },
            None,
        );
    };

    let _ = stream.set_nodelay(true);
    let deadline = Instant::now() + HANDSHAKE_DEADLINE;
    let _ = stream.set_read_timeout(Some(PACKET_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PACKET_READ_TIMEOUT));

    // Protocol 0 ignores version requests. Reserve the rest of the handshake
    // deadline for its count/data replies instead of using it all on this read.
    let ver_req = encode_packet(0, PKT_REQUEST_PROTOCOL_VERSION, &SDK_VERSION.to_le_bytes());
    let version_deadline = Instant::now() + PACKET_READ_TIMEOUT;
    let mut server_protocol = 0u32;
    if stream.write_all(&ver_req).is_ok()
        && let Some((body, _)) =
            read_packet_skip_async(&mut stream, PKT_REQUEST_PROTOCOL_VERSION, None, version_deadline)
        && body.len() >= 4
    {
        server_protocol = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    }

    if let Some(rem) = remaining_timeout(deadline, PACKET_READ_TIMEOUT) {
        let _ = stream.set_write_timeout(Some(rem));
    }
    if stream.write_all(&encode_packet(0, PKT_SET_CLIENT_NAME, b"Airglow\0")).is_err() {
        return (
            OpenRgbStatus {
                starting: false,
                connected: false,
                controller_count: 0,
                message: "OpenRGB handshake failed".to_string(),
                controllers: Vec::new(),
            },
            None,
        );
    }

    enumerate_controllers(stream, server_protocol, deadline, MAX_ENUMERATION_BYTES, true)
}

/// A controller list is indexed, so even a same-count replacement can change
/// every route. Retry a changing inventory once, keeping the original handshake
/// deadline and byte budget. No mode or pixel commands are sent during discovery.
fn enumerate_controllers(
    mut stream: TcpStream,
    server_protocol: u32,
    deadline: Instant,
    mut remaining_bytes: usize,
    can_retry: bool,
) -> (OpenRgbStatus, Option<ConnectedSession>) {
    let protocol = server_protocol.min(SDK_VERSION);
    let count_reply = remaining_timeout(deadline, PACKET_READ_TIMEOUT).and_then(|timeout| {
        stream.set_write_timeout(Some(timeout)).ok()?;
        stream.write_all(&encode_packet(0, PKT_REQUEST_CONTROLLER_COUNT, &[])).ok()?;
        read_packet_skip_async(&mut stream, PKT_REQUEST_CONTROLLER_COUNT, None, deadline)
    });
    let Some((body, _)) = count_reply.filter(|(_, changed)| can_retry || !changed) else {
        return (
            OpenRgbStatus {
                starting: false,
                connected: false,
                controller_count: 0,
                message: "OpenRGB controller count read failed".to_string(),
                controllers: Vec::new(),
            },
            None,
        );
    };
    if body.len() != 4 {
        return (
            OpenRgbStatus {
                starting: false,
                connected: false,
                controller_count: 0,
                message: "OpenRGB invalid controller count packet".to_string(),
                controllers: Vec::new(),
            },
            None,
        );
    }
    let count = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    if count == 0 {
        return (
            OpenRgbStatus {
                starting: false,
                connected: true,
                controller_count: 0,
                message: "OpenRGB SDK online (0 controllers)".to_string(),
                controllers: Vec::new(),
            },
            None,
        );
    }

    if count > MAX_CONTROLLERS as u32 {
        return (
            OpenRgbStatus {
                starting: false,
                connected: false,
                controller_count: 0,
                message: format!("OpenRGB reported {count} controllers (limit {MAX_CONTROLLERS})"),
                controllers: Vec::new(),
            },
            None,
        );
    }
    let expected_count = count;
    let remote_sdk = remote_sdk_peer(stream.local_addr().ok(), stream.peer_addr().ok());
    let mut controllers = Vec::with_capacity(expected_count as usize);
    let mut controller_meta = Vec::with_capacity(expected_count as usize);
    let mut mode_packets = Vec::with_capacity(expected_count as usize);

    for idx in 0..expected_count {
        let Some(write_timeout) = remaining_timeout(deadline, PACKET_READ_TIMEOUT) else {
            break;
        };
        let _ = stream.set_write_timeout(Some(write_timeout));
        let version = protocol.to_le_bytes();
        let req_body: &[u8] = if protocol == 0 { &[] } else { &version };
        if stream
            .write_all(&encode_packet(idx, PKT_REQUEST_CONTROLLER_DATA, req_body))
            .is_err()
        {
            break;
        }
        let pkt_deadline = deadline.min(Instant::now() + PACKET_READ_DEADLINE);
        let Some((body, list_changed)) =
            read_packet_skip_async(&mut stream, PKT_REQUEST_CONTROLLER_DATA, Some(idx), pkt_deadline)
        else {
            // Abort enumeration on timeout/EOF/desync instead of shifting subsequent replies.
            break;
        };
        if body.len() > remaining_bytes {
            break;
        }
        remaining_bytes -= body.len();
        if list_changed {
            if can_retry {
                // Consume the outstanding reply before reusing this socket. The
                // new count and every descriptor, including slot 0, must agree.
                return enumerate_controllers(stream, server_protocol, deadline, remaining_bytes, false);
            }
            break;
        }
        let (mut meta, direct_mode_bytes) = parse_controller_data(idx, &body, protocol);
        meta.link.server_protocol = server_protocol;
        meta.remote_sdk = remote_sdk;
        if !remote_sdk
            && let Some(path) = hid_location(&meta.location)
            && path.starts_with("/dev/hidraw")
            && is_placeholder_serial(&slugify(&meta.serial))
        {
            let stable = crate::devices::stable_hid_path(path);
            if stable != path {
                meta.location_key = format!("usb-{:08x}", fnv1a_32(&stable));
            }
        }
        // Discovery itself is read-only. The worker activates only the first
        // time a nonempty frame actually targets this exact controller.
        let mode = if meta.led_count == 0 {
            Vec::new()
        } else if let (Some(mode_idx), Some(raw)) = (meta.direct_mode_index, direct_mode_bytes) {
            encode_packet(idx, PKT_UPDATE_MODE, &encode_update_mode(mode_idx, &raw))
        } else {
            encode_packet(idx, PKT_SET_CUSTOM_MODE, &[])
        };
        mode_packets.push(ControllerMode { packet: mode, active: false });
        controllers.push(OpenRgbControllerInfo {
            index: idx,
            name: meta.name.clone(),
            led_count: meta.led_count,
        });
        controller_meta.push(meta);
    }

    if controllers.len() != expected_count as usize {
        return (
            OpenRgbStatus {
                starting: false,
                connected: false,
                controller_count: 0,
                message: "OpenRGB controller enumeration failed".to_string(),
                controllers: Vec::new(),
            },
            None,
        );
    }

    disambiguate_controller_location_keys(&mut controller_meta);

    let _ = stream.set_read_timeout(Some(PACKET_READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PACKET_READ_TIMEOUT));
    let loaded_count = controllers.len() as u32;
    let status = OpenRgbStatus {
        starting: false,
        connected: true,
        controller_count: loaded_count,
        message: format!("Connected ({loaded_count} controllers)"),
        controllers: controllers.clone(),
    };
    let session = ConnectedSession {
        stream,
        protocol,
        controllers,
        controller_meta,
        mode_packets,
    };
    (status, Some(session))
}

type ZoneFrameCache = HashMap<(usize, u32), (Vec<[u8; 3]>, Option<Instant>)>;

pub(crate) fn parse_zone_id(id: &str) -> Option<(&str, Option<&str>, u32)> {
    let (prefix, number) = id.strip_prefix("openrgb:")?.rsplit_once("/z")?;
    let (slug, location) = match prefix.split_once(':') {
        Some((_, "")) => return None,
        Some((slug, location)) => (slug, Some(location)),
        None => (prefix, None),
    };
    (!slug.is_empty()).then_some((slug, location, number.parse().ok()?))
}

struct ControllerMode {
    packet: Vec<u8>,
    active: bool,
}

fn append_pending_mode(modes: &mut [ControllerMode], slot: usize, packets: &mut Vec<u8>) {
    if let Some(mode) = modes.get_mut(slot)
        && !mode.active
    {
        packets.extend_from_slice(&mode.packet);
        mode.active = true;
    }
}

pub struct OpenRgbClient {
    stream: Option<TcpStream>,
    protocol: u32,
    controllers: Vec<OpenRgbControllerInfo>,
    controller_meta: Vec<OpenRgbControllerMeta>,
    controller_slugs: Vec<String>,
    pending_modes: Vec<ControllerMode>,
    native_paths: Vec<(String, u16, u16)>,
    native_vid_pids: Vec<(u16, u16)>,
    native_slots: Vec<bool>,
    last_sent: Vec<Vec<[u8; 3]>>,
    last_send_at: Vec<Option<Instant>>,
    last_zone_sent: ZoneFrameCache,
    last_keepalive: Instant,
    payload_buf: Vec<u8>,
    pkt_buf: Vec<u8>,
    scratch_rgb: Vec<[u8; 3]>,
    probe_gen: u64,
    probe_in_flight: Option<(u64, Arc<Mutex<Option<ProbeOutcome>>>)>,
    probe_thread_active: Arc<AtomicBool>,
    last_status: OpenRgbStatus,
}

impl OpenRgbClient {
    pub fn new() -> Self {
        Self {
            stream: None,
            protocol: SDK_VERSION,
            controllers: Vec::new(),
            controller_meta: Vec::new(),
            controller_slugs: Vec::new(),
            pending_modes: Vec::new(),
            native_paths: Vec::new(),
            native_vid_pids: Vec::new(),
            native_slots: Vec::new(),
            last_sent: Vec::new(),
            last_send_at: Vec::new(),
            last_zone_sent: HashMap::new(),
            last_keepalive: Instant::now(),
            payload_buf: Vec::with_capacity(2048),
            pkt_buf: Vec::with_capacity(4096),
            scratch_rgb: Vec::with_capacity(512),
            probe_gen: 0,
            probe_in_flight: None,
            probe_thread_active: Arc::new(AtomicBool::new(false)),
            last_status: OpenRgbStatus {
                starting: true,
                connected: false,
                controller_count: 0,
                message: "Scanning…".to_string(),
                controllers: Vec::new(),
            },
        }
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    /// Actual client and server sockets, in that order. A configured host or
    /// loopback port by itself does not identify a managed service.
    pub fn endpoints(&self) -> Option<(SocketAddr, SocketAddr)> {
        let stream = self.stream.as_ref()?;
        Some((stream.local_addr().ok()?, stream.peer_addr().ok()?))
    }

    pub fn controller_slugs(&self) -> &[String] {
        &self.controller_slugs
    }

    /// Rich parsed controller metadata (zones, real LED counts, Direct mode, serial/location,
    /// and USB VID/PID) for hardware zone synthesis and HID deduplication.
    pub fn controller_meta(&self) -> &[OpenRgbControllerMeta] {
        &self.controller_meta
    }

    /// True while a non-blocking background OpenRGB connect probe is still running.
    pub fn is_probe_in_flight(&self) -> bool {
        self.probe_in_flight.is_some()
    }

    pub fn disconnect(&mut self) {
        self.probe_gen = self.probe_gen.wrapping_add(1);
        self.probe_in_flight = None;
        self.stream = None;
        self.controllers.clear();
        self.controller_meta.clear();
        self.controller_slugs.clear();
        self.pending_modes.clear();
        self.native_slots.clear();
        self.last_sent.clear();
        self.last_send_at.clear();
        self.last_zone_sent.clear();
        self.last_status = OpenRgbStatus {
            starting: false,
            connected: false,
            controller_count: 0,
            message: "Disconnected".to_string(),
            controllers: Vec::new(),
        };
    }

    fn install_session(&mut self, session: ConnectedSession) {
        self.protocol = session.protocol;
        self.controller_slugs = session
            .controller_meta
            .iter()
            .map(|c| c.slug.clone())
            .collect();
        self.controllers = session.controllers;
        self.controller_meta = session.controller_meta;
        setup::mark_inventory(&mut self.controller_meta);
        self.pending_modes = session.mode_packets;
        self.last_sent = vec![Vec::new(); self.controllers.len()];
        self.last_send_at = vec![None; self.controllers.len()];
        self.last_zone_sent.clear();
        self.stream = Some(session.stream);
        self.refresh_native_slots();
    }

    /// Resolve local VID/PID from the same paths Airglow successfully
    /// opened. Never infer identity from another computer's hidraw numbering.
    pub fn set_native_rgb_paths(&mut self, paths: Vec<(String, u16, u16)>) -> bool {
        if self.native_paths == paths {
            return false;
        }
        self.native_vid_pids = paths.iter().map(|(_, v, p)| (*v, *p)).collect();
        self.native_paths = paths;
        self.refresh_native_slots();
        true
    }

    fn refresh_native_slots(&mut self) {
        self.native_slots.resize(self.controller_meta.len(), false);
        for (slot, meta) in self.controller_meta.iter_mut().enumerate() {
            if !meta.remote_sdk && let Some(path) = hid_location(&meta.location) {
                let key = crate::devices::physical_hid_key(path);
                meta.usb_vid_pid = setup::local_usb_id(&meta.location).or_else(|| {
                    self.native_paths.iter()
                        .find(|(p, _, _)| p == &key)
                        .map(|(_, v, p)| (*v, *p))
                });
            }
            let owned = meta.matches_native_hid(&self.native_vid_pids);
            meta.link.native_owned = owned;
            if self.native_slots[slot] != owned {
                // A native driver may change both mode and colors during its
                // ownership. Resend even a previously cached static frame.
                self.native_slots[slot] = owned;
                self.pending_modes[slot].active = false;
                self.last_sent[slot].clear();
                self.last_send_at[slot] = None;
                self.last_zone_sent.retain(|&(s, _), _| slot != s);
            }
        }
    }

    /// Stop using indexed IDs as soon as the server reports a list update.
    /// This also protects an active animation between periodic idle scans.
    fn flush_packets(&mut self) {
        self.flush_packets_until(Instant::now() + LIVENESS_DEADLINE);
    }

    fn flush_packets_until(&mut self, deadline: Instant) {
        if self.pkt_buf.is_empty() {
            return;
        }
        if let Some(stream) = self.stream.as_mut()
            && (check_stream_liveness_with_deadline(stream, deadline) != StreamLiveness::Alive
                || !write_batch_with_budget(
                    &self.pkt_buf,
                    || remaining_timeout(deadline, LIVENESS_DEADLINE),
                    |bytes, timeout| {
                        stream.set_write_timeout(Some(timeout))?;
                        stream.write(bytes)
                    },
                ))
        {
            self.disconnect();
        } else if self.stream.is_some() {
            // A successful TCP write proves only that the request was sent.
            // An active mode must come from a descriptor, never from a send.
            for (meta, pending) in self.controller_meta.iter_mut().zip(&self.pending_modes) {
                if pending.active && !pending.packet.is_empty() {
                    use OpenRgbModeStatus::*;
                    meta.link.mode = match (meta.has_direct_mode, meta.link.mode) {
                        (true, DirectActive) => DirectActive,
                        (true, _) => DirectRequested,
                        (false, CustomActive) => CustomActive,
                        (false, _) => CustomRequested,
                    };
                }
            }
        }
    }

    /// Checks whether a background probe started by `poll_connect` has completed without blocking.
    /// Installs the session on success and returns `Some(OpenRgbStatus)` when a result arrived.
    pub fn check_probe_ready(&mut self) -> Option<OpenRgbStatus> {
        let (probe_gen, slot) = self.probe_in_flight.as_ref()?;
        let outcome = {
            let mut guard = slot.try_lock().ok()?;
            guard.take()?
        };
        let expected_gen = *probe_gen;
        self.probe_in_flight = None;
        if outcome.probe_gen != expected_gen || outcome.probe_gen != self.probe_gen {
            return None;
        }
        if let Some(session) = outcome.session {
            self.install_session(session);
        }
        self.last_status = outcome.status.clone();
        Some(outcome.status)
    }

    /// Non-blocking connect/liveness check designed for the `airglow-hw` worker thread.
    /// Never blocks on a refused Windows TCP loopback port (unlike synchronous `ensure_connected`):
    /// spawns a short-lived background probe thread when offline and harvests its result via
    /// `check_probe_ready()` / subsequent `poll_connect()` calls.
    pub fn poll_connect(&mut self, host: &str, port: u16) -> OpenRgbStatus {
        self.poll_connect_with_hid_exclusions(host, port, &[])
    }

    /// Like [`Self::poll_connect`], skipping Direct/Custom mode switches for controllers whose
    /// USB `(vid, pid)` is already driven natively by Airglow's HID engine.
    pub fn poll_connect_with_hid_exclusions(
        &mut self,
        host: &str,
        port: u16,
        native_hid_vid_pids: &[(u16, u16)],
    ) -> OpenRgbStatus {
        if self.native_vid_pids != native_hid_vid_pids {
            native_hid_vid_pids.clone_into(&mut self.native_vid_pids);
            self.refresh_native_slots();
        }
        if let Some(status) = self.check_probe_ready() {
            return status;
        }
        if let Some(stream) = self.stream.as_mut()
            && !self.controllers.is_empty()
        {
            match check_stream_liveness(stream) {
                StreamLiveness::Alive => {
                    let status = OpenRgbStatus {
                        starting: false,
                        connected: true,
                        controller_count: self.controllers.len() as u32,
                        message: format!("Connected ({} controllers)", self.controllers.len()),
                        controllers: self.controllers.clone(),
                    };
                    self.last_status = status.clone();
                    return status;
                }
                StreamLiveness::DeviceListUpdated | StreamLiveness::Dead => {
                    self.disconnect();
                }
            }
        }
        if self.probe_in_flight.is_some()
            || self
                .probe_thread_active
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return self.last_status.clone();
        }
        self.probe_gen = self.probe_gen.wrapping_add(1);
        let probe_gen = self.probe_gen;
        let slot: Arc<Mutex<Option<ProbeOutcome>>> = Arc::new(Mutex::new(None));
        let slot_bg = Arc::clone(&slot);
        let active_bg = Arc::clone(&self.probe_thread_active);
        let host_owned = host.to_string();
        if thread::Builder::new()
            .name("airglow-orgb-probe".to_string())
            .spawn(move || {
                let _guard = ResetBoolGuard(active_bg);
                let (status, session) = connect_and_handshake(&host_owned, port);
                if let Ok(mut g) = slot_bg.lock() {
                    *g = Some(ProbeOutcome {
                        probe_gen,
                        status,
                        session,
                    });
                }
            })
            .is_ok()
        {
            self.probe_in_flight = Some((probe_gen, slot));
        } else {
            self.probe_thread_active.store(false, Ordering::Release);
            self.last_status.message = "OpenRGB discovery worker unavailable".to_string();
        }
        self.last_status.clone()
    }

    /// Synchronously acquire eligible non-native controllers. Controller-wide
    /// drivers still require a complete zoned frame before mode activation.
    /// For read-only diagnostics use `probe_server`.
    pub fn ensure_connected(&mut self, host: &str, port: u16) -> OpenRgbStatus {
        self.ensure_connected_with_hid_exclusions(host, port, &[])
    }

    pub fn ensure_connected_with_hid_exclusions(
        &mut self,
        host: &str,
        port: u16,
        native_hid_vid_pids: &[(u16, u16)],
    ) -> OpenRgbStatus {
        if self.native_vid_pids != native_hid_vid_pids {
            native_hid_vid_pids.clone_into(&mut self.native_vid_pids);
            self.refresh_native_slots();
        }
        if let Some(stream) = self.stream.as_mut()
            && !self.controllers.is_empty()
            && check_stream_liveness(stream) == StreamLiveness::Alive
        {
            let status = OpenRgbStatus {
                starting: false,
                connected: true,
                controller_count: self.controllers.len() as u32,
                message: format!("Connected ({} controllers)", self.controllers.len()),
                controllers: self.controllers.clone(),
            };
            self.last_status = status.clone();
            return status;
        }
        self.disconnect();
        let (status, session) = connect_and_handshake(host, port);
        if let Some(sess) = session {
            self.install_session(sess);
            self.pkt_buf.clear();
            for (slot, &owned) in self.native_slots.iter().enumerate() {
                if !owned && !self.controller_meta[slot].remote_sdk
                    && !self.controller_meta[slot].requires_full_frame()
                {
                    append_pending_mode(&mut self.pending_modes, slot, &mut self.pkt_buf);
                }
            }
            self.flush_packets();
            if !self.is_connected() {
                return self.last_status.clone();
            }
        }
        self.last_status = status.clone();
        status
    }

    /// Builds a per-controller skip mask covering both controllers owned by native USB HID and
    /// controllers whose zones were explicitly dismissed by the user (with no active zones left).
    pub fn build_skip_mask_with_dismissed(
        &self,
        native_hid_vid_pids: &[(u16, u16)],
        active_zone_ids: &[String],
        dismissed_zone_ids: &[String],
    ) -> Vec<bool> {
        let matches_ctrl = |id: &str, m: &OpenRgbControllerMeta| {
            parse_zone_id(id).is_some_and(|(slug, key, _)| m.matches_route_key(slug, key))
        };
        self.controller_meta
            .iter()
            .map(|m| {
                // A legacy positional frame has no remote controller binding.
                if m.remote_sdk || m.requires_full_frame() || m.matches_native_hid(native_hid_vid_pids) {
                    return true;
                }
                let has_active = active_zone_ids.iter().any(|id| matches_ctrl(id, m));
                let has_dismissed = dismissed_zone_ids.iter().any(|id| matches_ctrl(id, m));
                !has_active && has_dismissed
            })
            .collect()
    }

    fn sync_controller_slugs(&mut self) {
        if self.controller_slugs.len() != self.controllers.len() {
            self.controller_slugs = self.controllers.iter().map(|c| slugify(&c.name)).collect();
        }
    }

    /// Builds per-controller zone routes matching `openrgb:<slug>:<location_key>/z<N>` (falling
    /// back cleanly to legacy slug-only matching without duplicating identical controllers like
    /// multi-stick RAM), plus a `skip_fallback` mask marking OpenRGB controllers already driven
    /// by native USB HID.
    pub fn build_routes_for_zones(
        &self,
        zone_ids: &[String],
        native_hid_vid_pids: &[(u16, u16)],
    ) -> OpenRgbZoneRoutes {
        self.build_routes_for_zones_with_dismissed(zone_ids, native_hid_vid_pids, &[])
    }

    pub fn build_routes_for_zones_with_dismissed(
        &self,
        zone_ids: &[String],
        native_hid_vid_pids: &[(u16, u16)],
        dismissed_zone_ids: &[String],
    ) -> OpenRgbZoneRoutes {
        Self::route_inventory(
            &self.controller_meta,
            self.controllers.len(),
            |slot| self.native_slots.get(slot) == Some(&true),
            self.probe_gen,
            native_hid_vid_pids,
            zone_ids,
            dismissed_zone_ids,
        )
    }

    fn route_inventory(
        controller_meta: &[OpenRgbControllerMeta],
        controller_count: usize,
        native_owned: impl Fn(usize) -> bool,
        session_id: u64,
        native_hid_vid_pids: &[(u16, u16)],
        zone_ids: &[String],
        dismissed_zone_ids: &[String],
    ) -> OpenRgbZoneRoutes {
        let skip_fallback: Vec<bool> = controller_meta
            .iter()
            .enumerate()
            .map(|(slot, m)| {
                m.led_count == 0
                    || native_owned(slot)
                    || m.matches_native_hid(native_hid_vid_pids)
            })
            .collect();
        let has_openrgb = zone_ids.iter().any(|id| id.starts_with("openrgb:"));
        if !has_openrgb || controller_count == 0 {
            return OpenRgbZoneRoutes {
                session_id,
                has_openrgb_zones: has_openrgb,
                routes: Vec::new(),
                route_zones: Vec::new(),
                skip_fallback,
            };
        }

        // Bind explicit IDs before any legacy group. A missing physical location must
        // never turn into a model-only match after a controller is unplugged.
        let mut assigned_zones: Vec<Vec<(u32, usize)>> = vec![Vec::new(); controller_count];
        let mut legacy: HashMap<&str, Vec<(u32, usize)>> = HashMap::new();
        for (zi, id) in zone_ids.iter().enumerate() {
            let Some((slug, loc, znum)) = parse_zone_id(id) else {
                continue;
            };
            let Some(location) = loc else {
                legacy.entry(slug).or_default().push((znum, zi));
                continue;
            };
            let exact = controller_meta.iter().position(|m| {
                m.slug == slug && m.location_key == location
            });
            let slot = exact.or_else(|| {
                // A shared serial becomes the canonical ID again when only one
                // sibling remains. Accept its old location only if it is unique.
                let mut matching = controller_meta.iter().enumerate().filter(|(_, m)| {
                    m.slug == slug && m.link.location_alias.as_deref() == Some(location)
                });
                let (slot, _) = matching.next()?;
                matching.next().is_none().then_some(slot)
            });
            if let Some(slot) = slot {
                assigned_zones[slot].push((znum, zi));
            }
        }

        // Old slug-only profiles target one deterministic local device. Keep
        // all of its zones on that device, even when some have been dismissed.
        for (slug, zones) in legacy {
            let free_slot = controller_meta.iter().enumerate()
                .filter(|(slot, m)| {
                    m.slug == slug && !m.remote_sdk && assigned_zones[*slot].is_empty()
                        && !skip_fallback[*slot]
                })
                .min_by_key(|(_, m)| &m.location_key)
                .map(|(slot, _)| slot);
            if let Some(slot) = free_slot {
                assigned_zones[slot] = zones;
            }
        }

        let dismissed: Vec<_> = dismissed_zone_ids.iter().filter_map(|id| parse_zone_id(id)).collect();
        let mut routes = Vec::new();
        let mut route_zones = Vec::new();
        for (slot, mut zpairs) in assigned_zones.into_iter().enumerate() {
            if skip_fallback.get(slot) == Some(&true) {
                continue;
            }
            if let Some(meta) = controller_meta.get(slot) {
                zpairs.sort_by_key(|pair| pair.0);
                zpairs.retain(|&(z, _)| {
                    if dismissed.iter().any(|&(slug, loc, number)| {
                        number == z && meta.matches_route_key(slug, loc)
                    }) {
                        return false;
                    }
                    if meta.zones.is_empty() {
                        z == 0
                    } else {
                        meta.zones.get(z as usize).is_some_and(|zone| zone.led_count > 0)
                    }
                });
            }
            zpairs.dedup_by_key(|pair| pair.0);
            if zpairs.is_empty() {
                continue;
            }
            let zis = zpairs.iter().map(|&(_, zi)| zi).collect();
            routes.push((slot, zis));
            route_zones.push((slot, zpairs));
        }
        OpenRgbZoneRoutes {
            session_id,
            has_openrgb_zones: true,
            routes,
            route_zones,
            skip_fallback,
        }
    }

    fn routes_cover_full_controller(
        ctrl: &OpenRgbControllerInfo,
        meta: Option<&OpenRgbControllerMeta>,
        zpairs: &[(u32, usize)],
        frames: &[crate::engine::ZoneFrame],
    ) -> bool {
        if zpairs.is_empty() {
            return false;
        }
        if let Some(m) = meta
            && !m.zones.is_empty()
        {
            // A disabled header contributes no bytes. Exact coverage of every
            // nonempty channel still permits UpdateLEDs (some controllers,
            // including Nollie 8CH, commit a frame only on that path).
            let mut offset = 0usize;
            for &(znum, zi) in zpairs {
                let Some(zmeta) = m.zones.get(znum as usize) else {
                    return false;
                };
                let Some(frame) = frames.get(zi) else {
                    return false;
                };
                if zmeta.led_count == 0 || zmeta.start_led != offset
                    || zmeta.index != znum as usize || frame.colors.len() != zmeta.led_count
                {
                    return false;
                }
                offset += zmeta.led_count;
            }
            return offset == ctrl.led_count;
        }
        zpairs
            .iter()
            .enumerate()
            .all(|(k, &(znum, _))| znum as usize == k)
    }

    fn push_routed_zone_pairs_with_orders(
        &mut self,
        route_zones: &[(usize, Vec<(u32, usize)>)],
        frames: &[crate::engine::ZoneFrame],
        zone_orders: &[ColorOrder],
    ) {
        if self.stream.is_none() || self.controllers.is_empty() || route_zones.is_empty() {
            return;
        }
        let now = Instant::now();
        let force = now.duration_since(self.last_keepalive) >= Duration::from_secs(5);
        self.pkt_buf.clear();

        for (ctrl_slot, zpairs) in route_zones {
            let Some(ctrl) = self.controllers.get(*ctrl_slot) else {
                continue;
            };
            if self.native_slots.get(*ctrl_slot) == Some(&true) || ctrl.led_count == 0 {
                continue;
            }
            let meta = self.controller_meta.get(*ctrl_slot);
            let whole = meta.filter(|m| m.requires_full_frame());
            if let Some(m) = whole
                && (m.led_count != ctrl.led_count || !m.has_full_input(zpairs, frames))
            {
                // A mode request itself can affect every output. Never
                // activate or send any part of an incomplete assignment.
                if let Some(previous) = self.last_sent.get_mut(*ctrl_slot) {
                    previous.clear();
                }
                continue;
            }
            if whole.is_some() || Self::routes_cover_full_controller(ctrl, meta, zpairs, frames) {
                self.scratch_rgb.clear();
                for &(number, zi) in zpairs {
                    if let Some(frame) = frames.get(zi) {
                        let order = zone_orders.get(zi).copied().unwrap_or(ColorOrder::Rgb);
                        let start = self.scratch_rgb.len();
                        // On a confirmed resize the saved scene can still
                        // have the old lengths. Fit each zone independently
                        // so the next channel never shifts across a header.
                        let count = whole.map_or(frame.colors.len(), |m| m.zones[number as usize].led_count);
                        append_resampled_colors(&frame.colors, count, &mut self.scratch_rgb);
                        if order != ColorOrder::Rgb {
                            for color in &mut self.scratch_rgb[start..] {
                                *color = reorder_rgb(*color, order);
                            }
                        }
                    }
                }
                if self.scratch_rgb.is_empty() {
                    continue;
                }
                if self.scratch_rgb.len() != ctrl.led_count
                    && let [(0, zi)] = zpairs.as_slice()
                    && let Some(frame) = frames.get(*zi)
                {
                    // Devices without zone metadata can still have a real
                    // controller color buffer larger than the visual strip.
                    resample_colors_into(&frame.colors, ctrl.led_count, &mut self.scratch_rgb);
                    let order = zone_orders.get(*zi).copied().unwrap_or(ColorOrder::Rgb);
                    if order != ColorOrder::Rgb {
                        for c in &mut self.scratch_rgb {
                            *c = reorder_rgb(*c, order);
                        }
                    }
                }
                if self.scratch_rgb.len() != ctrl.led_count
                    || !should_send(
                        self.last_sent.get(*ctrl_slot).map(Vec::as_slice),
                        self.last_send_at.get(*ctrl_slot).copied().flatten(),
                        &self.scratch_rgb,
                        now,
                        force,
                    )
                {
                    continue;
                }
                append_pending_mode(&mut self.pending_modes, *ctrl_slot, &mut self.pkt_buf);
                append_update_leds_packet(
                    ctrl.index,
                    &self.scratch_rgb,
                    ColorOrder::Rgb,
                    &mut self.pkt_buf,
                );
                if let Some(slot) = self.last_sent.get_mut(*ctrl_slot) {
                    slot.clear();
                    slot.extend_from_slice(&self.scratch_rgb);
                }
                if let Some(at) = self.last_send_at.get_mut(*ctrl_slot) {
                    *at = Some(now);
                }
                self.last_zone_sent.retain(|&(cs, _), _| cs != *ctrl_slot);
            } else {
                if let Some(slot) = self.last_sent.get_mut(*ctrl_slot) {
                    slot.clear();
                }
                if let Some(at) = self.last_send_at.get_mut(*ctrl_slot) {
                    *at = None;
                }
                for &(znum, zi) in zpairs {
                    let Some(zone) = meta.and_then(|m| m.zones.get(znum as usize)) else {
                        continue;
                    };
                    if zone.led_count == 0 || zone.index != znum as usize {
                        continue;
                    }
                    let Some(frame) = frames.get(zi) else {
                        continue;
                    };
                    if frame.colors.is_empty() {
                        continue;
                    }
                    let order = zone_orders.get(zi).copied().unwrap_or(ColorOrder::Rgb);
                    let target_leds = zone.led_count;
                    if frame.colors.len() != target_leds {
                        resample_colors_into(&frame.colors, target_leds, &mut self.scratch_rgb);
                        if order != ColorOrder::Rgb {
                            for c in &mut self.scratch_rgb {
                                *c = reorder_rgb(*c, order);
                            }
                        }
                    } else {
                        self.scratch_rgb.clear();
                        if order == ColorOrder::Rgb {
                            self.scratch_rgb.extend_from_slice(&frame.colors);
                        } else {
                            self.scratch_rgb.reserve(frame.colors.len());
                            for &c in &frame.colors {
                                self.scratch_rgb.push(reorder_rgb(c, order));
                            }
                        }
                    }
                    let (prev_slice, prev_at) = self
                        .last_zone_sent
                        .get(&(*ctrl_slot, znum))
                        .map(|(v, at)| (Some(v.as_slice()), *at))
                        .unwrap_or((None, None));
                    if !should_send(prev_slice, prev_at, &self.scratch_rgb, now, force) {
                        continue;
                    }
                    append_pending_mode(&mut self.pending_modes, *ctrl_slot, &mut self.pkt_buf);
                    append_update_zone_leds_packet(
                        ctrl.index,
                        znum,
                        &self.scratch_rgb,
                        ColorOrder::Rgb,
                        &mut self.pkt_buf,
                    );
                    let entry = self.last_zone_sent.entry((*ctrl_slot, znum)).or_default();
                    entry.0.clear();
                    entry.0.extend_from_slice(&self.scratch_rgb);
                    entry.1 = Some(now);
                }
            }
        }

        self.flush_packets();
        if force {
            self.last_keepalive = now;
        }
    }

    /// Batch frames for a precomputed route plan. The generation protects
    /// against a reconnect reusing a controller slot for another device.
    pub fn push_routed_plan_with_orders(
        &mut self,
        plan: &OpenRgbZoneRoutes,
        frames: &[crate::engine::ZoneFrame],
        zone_orders: &[ColorOrder],
    ) {
        if plan.session_id != self.probe_gen {
            return;
        }
        if !plan.route_zones.is_empty() {
            self.push_routed_zone_pairs_with_orders(&plan.route_zones, frames, zone_orders);
        } else {
            self.push_routed_frames_with_orders(&plan.routes, frames, zone_orders);
        }
    }

    /// Convert legacy frame routes to controller/zone pairs. The render loop
    /// uses `push_routed_plan_with_orders` to avoid reparsing IDs each tick.
    pub fn push_routed_frames_with_orders(
        &mut self,
        routes: &[(usize, Vec<usize>)],
        frames: &[crate::engine::ZoneFrame],
        zone_orders: &[ColorOrder],
    ) {
        let converted: Vec<(usize, Vec<(u32, usize)>)> = routes
            .iter()
            .map(|(slot, zis)| {
                let pairs = zis
                    .iter()
                    .enumerate()
                    .map(|(k, &zi)| {
                        let znum = frames
                            .get(zi)
                            .and_then(|f| f.zone_id.strip_prefix("openrgb:"))
                            .and_then(|rest| rest.rsplit_once("/z"))
                            .and_then(|(_, s)| s.parse::<u32>().ok())
                            .unwrap_or(k as u32);
                        (znum, zi)
                    })
                    .collect();
                (*slot, pairs)
            })
            .collect();
        self.push_routed_zone_pairs_with_orders(&converted, frames, zone_orders);
    }

    /// Backwards-compatible wrapper for `push_routed_frames_with_orders` defaulting to `ColorOrder::Rgb`.
    pub fn push_routed_frames(
        &mut self,
        routes: &[(usize, Vec<usize>)],
        frames: &[crate::engine::ZoneFrame],
    ) {
        self.push_routed_frames_with_orders(routes, frames, &[]);
    }

    /// Sends every controller only the LEDs of its own zones. `by_slug` is keyed by the
    /// controller-name slug used in zone ids (`gigabyte-geforce-rtx-5080-gaming-oc`);
    /// controllers without zones are left alone.
    pub fn push_controller_colors(&mut self, by_slug: &HashMap<String, Vec<[u8; 3]>>) {
        if self.stream.is_none() || self.controllers.is_empty() || by_slug.is_empty() {
            return;
        }
        self.sync_controller_slugs();
        self.queue_controller_updates(
            |slug| by_slug.get(slug).map(Vec::as_slice),
            &[],
            ColorOrder::Rgb,
            false,
        );
    }

    /// Resample a shared frame to each controller's actual color buffer.
    /// Slots skipped by the caller or owned by native HID remain untouched.
    pub fn push_colors_with_skip(
        &mut self,
        colors: &[[u8; 3]],
        order: ColorOrder,
        skip_slots: &[bool],
    ) {
        if self.stream.is_none() || self.controllers.is_empty() || colors.is_empty() {
            return;
        }
        self.queue_controller_updates(|_| Some(colors), skip_slots, order, true);
    }

    fn queue_controller_updates<'a>(
        &mut self,
        colors_for: impl Fn(&str) -> Option<&'a [[u8; 3]]>,
        skip_slots: &[bool],
        order: ColorOrder,
        shared: bool,
    ) {
        let now = Instant::now();
        let force = now.duration_since(self.last_keepalive) >= Duration::from_secs(5);
        self.pkt_buf.clear();
        self.payload_buf.clear();
        for (i, ctrl) in self.controllers.iter().enumerate() {
            if ctrl.led_count == 0
                || self.native_slots.get(i) == Some(&true)
                || skip_slots.get(i) == Some(&true)
                || self.controller_meta.get(i).is_some_and(|meta| {
                    meta.requires_full_frame() || (shared && meta.remote_sdk)
                })
            {
                continue;
            }
            let slug = self.controller_slugs.get(i).map_or("", String::as_str);
            let Some(colors) = colors_for(slug).filter(|v| !v.is_empty()) else {
                continue;
            };
            let unmodified = ctrl.led_count == colors.len() && order == ColorOrder::Rgb;
            let next = if unmodified {
                colors
            } else {
                resample_colors_into(colors, ctrl.led_count, &mut self.scratch_rgb);
                if order != ColorOrder::Rgb {
                    for color in &mut self.scratch_rgb {
                        *color = reorder_rgb(*color, order);
                    }
                }
                self.scratch_rgb.as_slice()
            };
            if !should_send(
                self.last_sent.get(i).map(Vec::as_slice),
                self.last_send_at.get(i).copied().flatten(),
                next,
                now,
                force,
            ) {
                continue;
            }
            append_pending_mode(&mut self.pending_modes, i, &mut self.pkt_buf);
            if shared && unmodified {
                if self.payload_buf.is_empty() {
                    encode_update_leds_into(next, ColorOrder::Rgb, &mut self.payload_buf);
                }
                append_packet_frame(ctrl.index, PKT_UPDATE_LEDS, &self.payload_buf, &mut self.pkt_buf);
            } else {
                append_update_leds_packet(ctrl.index, next, ColorOrder::Rgb, &mut self.pkt_buf);
            }
            // A failed batch disconnects and discards all caches. No fixed-size
            // dirty-slot array or second pass is required for large rigs.
            if let Some(slot) = self.last_sent.get_mut(i) {
                slot.clear();
                slot.extend_from_slice(next);
            }
            if let Some(at) = self.last_send_at.get_mut(i) {
                *at = Some(now);
            }
            self.last_zone_sent.retain(|&(slot, _), _| slot != i);
        }
        self.flush_packets();
        if force {
            self.last_keepalive = now;
        }
    }

    pub fn push_colors(&mut self, colors: &[[u8; 3]], order: ColorOrder) {
        self.push_colors_with_skip(colors, order, &[]);
    }
}

impl Default for OpenRgbClient {
    fn default() -> Self {
        Self::new()
    }
}

fn read_exact_deadline(stream: &mut TcpStream, buf: &mut [u8], deadline: Instant) -> bool {
    let mut read = 0usize;
    while read < buf.len() {
        let Some(timeout) = remaining_timeout(deadline, PACKET_READ_TIMEOUT) else {
            return false;
        };
        if stream.set_read_timeout(Some(timeout)).is_err() {
            return false;
        }
        match stream.read(&mut buf[read..]) {
            Ok(0) => return false,
            Ok(n) => read += n,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::Interrupted | ErrorKind::TimedOut | ErrorKind::WouldBlock
                ) && Instant::now() < deadline => {}
            Err(_) => return false,
        }
    }
    true
}

fn read_packet_with_deadline(
    stream: &mut TcpStream,
    deadline: Instant,
) -> Option<(u32, u32, Vec<u8>)> {
    let mut hdr = [0u8; 16];
    if !read_exact_deadline(stream, &mut hdr, deadline) {
        return None;
    }
    if &hdr[0..4] != ORGB_MAGIC {
        return None;
    }
    let dev_idx = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
    let pkt_type = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
    let len = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as usize;
    if len > 4 * 1024 * 1024 {
        return None;
    }
    let mut body = vec![0u8; len];
    if len > 0 && !read_exact_deadline(stream, &mut body, deadline) {
        return None;
    }
    Some((dev_idx, pkt_type, body))
}

#[cfg(test)]
fn read_packet(stream: &mut TcpStream) -> Option<(u32, u32, Vec<u8>)> {
    read_packet_with_deadline(stream, Instant::now() + PACKET_READ_DEADLINE)
}

fn read_packet_skip_async(
    stream: &mut TcpStream,
    expected_pkt_type: u32,
    expected_dev_idx: Option<u32>,
    deadline: Instant,
) -> Option<(Vec<u8>, bool)> {
    let mut list_changed = false;
    for _ in 0..MAX_SKIPPED_ASYNC_PACKETS {
        if Instant::now() >= deadline {
            return None;
        }
        let (dev_idx, pkt_type, body) = read_packet_with_deadline(stream, deadline)?;
        if pkt_type == PKT_DEVICE_LIST_UPDATED {
            // A notification before the version/count reply is harmless. Once
            // the count is known it can invalidate even the very first slot.
            list_changed = true;
            continue;
        }
        if pkt_type != expected_pkt_type {
            return None;
        }
        if let Some(want) = expected_dev_idx
            && dev_idx != want
        {
            return None;
        }
        return Some((body, list_changed));
    }
    None
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
    canonical_strings: bool,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, canonical_strings: true }
    }

    fn read_u16(&mut self) -> Option<u16> {
        let end = self.pos.checked_add(2)?;
        if end > self.data.len() {
            return None;
        }
        let val = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        self.pos = end;
        Some(val)
    }

    fn read_u32(&mut self) -> Option<u32> {
        let end = self.pos.checked_add(4)?;
        if end > self.data.len() {
            return None;
        }
        let val = u32::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos = end;
        Some(val)
    }

    fn read_i32(&mut self) -> Option<i32> {
        self.read_u32().map(|v| v as i32)
    }

    fn read_bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        if end > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Some(slice)
    }

    fn read_bstring(&mut self) -> Option<String> {
        let len = self.read_u16()? as usize;
        let raw = self.read_bytes(len)?;
        let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
        self.canonical_strings &= trimmed.len() + 1 == len && std::str::from_utf8(trimmed).is_ok();
        Some(String::from_utf8_lossy(trimmed).trim().to_string())
    }

    fn skip_bstring(&mut self) -> Option<()> {
        let len = usize::from(self.read_u16()?);
        self.read_bytes(len).map(|_| ())
    }
}

fn fnv1a_32(s: &str) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in s.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn hid_location(location: &str) -> Option<&str> {
    let location = location.trim();
    if location.starts_with("/dev/hidraw") {
        return Some(location);
    }
    let (kind, path) = location.split_once(':')?;
    kind.trim().eq_ignore_ascii_case("hid").then_some(path.trim())
}

/// Extracts USB `(vid, pid)` from an OpenRGB controller `location` string (such as Windows
/// `HID: \\?\hid#vid_0b05&pid_19af&mi_02#...` or `VID_1E71&PID_2022`).
pub fn parse_vid_pid_from_location(location: &str) -> Option<(u16, u16)> {
    let lower = location.to_ascii_lowercase();
    let parse_id = |digits: &str| {
        let hex = digits.get(..4)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit())
            || digits.as_bytes().get(4).is_some_and(u8::is_ascii_hexdigit)
        {
            return None;
        }
        u16::from_str_radix(hex, 16).ok()
    };
    if let Some((_, rest)) = lower.split_once("vid_") {
        let vid = parse_id(rest)?;
        let pid = parse_id(rest.split_once("pid_")?.1)?;
        return Some((vid, pid));
    }
    // Linux sysfs paths identify a USB HID node as 0003:VVVV:PPPP.instance.
    // Never interpret hidapi's bus:address:interface as a VID/PID.
    for component in lower.split(['/', ' ']) {
        if let Some(pair) = component.strip_prefix("0003:")
            && let Some((vid, tail)) = pair.split_once(':')
            && let Some((pid, instance)) = tail.split_once('.')
            && !instance.is_empty()
            && instance.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some((parse_id(vid)?, parse_id(pid)?));
        }
    }
    None
}

pub(crate) fn is_placeholder_serial(slug: &str) -> bool {
    slug.is_empty()
        || matches!(
            slug,
            "n-a" | "na" | "none" | "null" | "unknown" | "default" | "0123456789"
                | "not-specified" | "not-available" | "default-string" | "tobefilledbyoem"
                | "to-be-filled-by-o-e-m"
        )
        || slug.bytes().all(|b| b == b'0' || b == b'-')
        || (slug.len() >= 4 && slug.bytes().all(|b| b == b'f' || b == b'-'))
}

/// Keep the physical key alongside a serial-backed ID so an unplugged
/// identical sibling cannot redirect a previously disambiguated zone.
fn serial_location_alias(m: &OpenRgbControllerMeta) -> Option<String> {
    if is_placeholder_serial(&slugify(&m.serial)) {
        return None;
    }
    let key = if !m.remote_sdk
        && let Some(path) = hid_location(&m.location)
        && path.starts_with("/dev/hidraw")
    {
        // Only resolve sysfs on the background discovery thread. Raw hidraw
        // numbers can be reused by an unrelated device after hotplug.
        let stable = crate::devices::stable_hid_path(path);
        if stable == path {
            return None;
        }
        format!("usb-{:08x}", fnv1a_32(&stable))
    } else {
        slugify(&m.location)
    };
    (!key.is_empty() && key != m.location_key).then_some(key)
}

/// Ensures every controller gets a unique `(slug, location_key)` pair even when identical DIMMs
/// or USB devices report the same placeholder serial or identical bus location string.
fn disambiguate_controller_location_keys(metas: &mut [OpenRgbControllerMeta]) {
    let mut pair_counts: HashMap<(String, String), usize> = HashMap::new();
    for m in metas.iter_mut() {
        m.link.location_alias = serial_location_alias(m);
        *pair_counts
            .entry((m.slug.clone(), m.location_key.clone()))
            .or_insert(0) += 1;
    }
    if pair_counts.values().all(|&c| c <= 1) {
        return;
    }
    // A non-unique serial does not identify a physical controller.
    for m in metas.iter_mut() {
        if let Some(location) = &m.link.location_alias
            && pair_counts.get(&(m.slug.clone(), m.location_key.clone())) > Some(&1)
        {
            m.location_key.clone_from(location);
        }
    }
    // Suffix any still-colliding keys with the occurrence number.
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    for m in metas.iter_mut() {
        let base = (m.slug.clone(), m.location_key.clone());
        let occ = seen.entry(base).or_insert(0);
        *occ += 1;
        if *occ > 1 {
            let mut candidate = format!("{}-{}", m.location_key, *occ);
            let mut n = *occ;
            while seen.contains_key(&(m.slug.clone(), candidate.clone())) {
                n += 1;
                candidate = format!("{}-{n}", m.location_key);
            }
            seen.insert((m.slug.clone(), candidate.clone()), 1);
            m.location_key = candidate;
        }
    }
}

/// Parses an OpenRGB `PKT_REQUEST_CONTROLLER_DATA` payload (protocol versions 0–6) into
/// `OpenRgbControllerMeta` plus the raw mode bytes of the `"Direct"` mode if present.
/// Gracefully handles truncated payloads that only contain header + controller name.
pub fn parse_controller_data(
    index: u32,
    data: &[u8],
    protocol: u32,
) -> (OpenRgbControllerMeta, Option<Vec<u8>>) {
    let mut r = BinReader::new(data);
    let data_size = r.read_u32();
    let device_type = r.read_i32().unwrap_or(0);
    let parsed_name = r.read_bstring().filter(|s| !s.is_empty());
    let name = parsed_name.unwrap_or_else(|| format!("Controller {}", u64::from(index) + 1));
    let mut slug = slugify(&name);
    if slug.is_empty() {
        slug = format!("device-{:08x}", fnv1a_32(&name));
    }

    let mut meta = OpenRgbControllerMeta {
        index,
        device_type,
        name,
        slug,
        vendor: String::new(),
        description: String::new(),
        version: String::new(),
        serial: String::new(),
        location: String::new(),
        location_key: format!("idx{index}"),
        led_count: 0,
        zones: Vec::new(),
        active_mode: 0,
        direct_mode_index: None,
        has_direct_mode: false,
        usb_vid_pid: None,
        remote_sdk: false,
        link: OpenRgbLink { protocol, server_protocol: protocol, ..OpenRgbLink::default() },
    };

    if r.pos >= data.len() {
        return (meta, None);
    }

    if protocol >= 1 {
        let Some(v) = r.read_bstring() else {
            return (meta, None);
        };
        meta.vendor = v;
    }
    let Some(description) = r.read_bstring() else {
        return (meta, None);
    };
    let Some(version) = r.read_bstring() else {
        return (meta, None);
    };
    let Some(serial) = r.read_bstring() else {
        return (meta, None);
    };
    let Some(location) = r.read_bstring() else {
        return (meta, None);
    };

    meta.description = description;
    meta.version = version;
    meta.usb_vid_pid = parse_vid_pid_from_location(&location);
    let serial_slug = slugify(&serial);
    if !is_placeholder_serial(&serial_slug) {
        meta.location_key = serial_slug;
    } else {
        let loc_slug = slugify(&location);
        if !loc_slug.is_empty() {
            meta.location_key = loc_slug;
        } else if !location.trim().is_empty() {
            meta.location_key = format!("loc-{:08x}", fnv1a_32(location.trim()));
        }
    }
    meta.serial = serial;
    meta.location = location;

    // Only publish topology and mode bytes after the complete body has been
    // validated. A truncated record can still be displayed by name, but cannot
    // become an output target or shift a neighboring controller's index.
    if data_size != Some(data.len() as u32) || protocol > 6 {
        return (meta, None);
    }
    let Some(topology) = parse_topology(&mut r, protocol) else {
        return (meta, None);
    };
    meta.active_mode = topology.active_mode;
    meta.link.flags = topology.flags;
    meta.link.mode = topology.mode;
    meta.link.direct_flags = topology.direct_flags;
    meta.link.valid = true;
    meta.link.setup_valid = topology.setup_valid && r.canonical_strings;
    meta.led_count = topology.led_count;
    meta.zones = topology.zones;
    if let Some((index, bytes)) = topology.direct {
        meta.direct_mode_index = Some(index);
        meta.has_direct_mode = true;
        (meta, Some(bytes.to_vec()))
    } else {
        (meta, None)
    }
}

struct ControllerTopology<'a> {
    active_mode: i32,
    mode: OpenRgbModeStatus,
    direct: Option<(i32, &'a [u8])>,
    direct_flags: u32,
    flags: u32,
    setup_valid: bool,
    led_count: usize,
    zones: Vec<OpenRgbZoneInfo>,
}

fn read_mode(r: &mut BinReader<'_>, protocol: u32) -> Option<(String, u32, u32)> {
    let name = r.read_bstring()?;
    if protocol < 6 {
        r.read_u32()?; // implementation-specific mode value
    }
    let flags = r.read_u32()?;
    // Speed and color bounds, speed, direction and color mode. SDK 3+
    // also includes brightness bounds and the current brightness.
    r.read_bytes(if protocol >= 3 { 9 * 4 } else { 6 * 4 })?;
    let color_mode = r.read_u32()?;
    let colors = usize::from(r.read_u16()?);
    r.read_bytes(colors * 4)?;
    Some((name, flags, color_mode))
}

fn zone_kind(raw: u32) -> OpenRgbZoneType {
    match raw {
        0 => OpenRgbZoneType::Single,
        2 | 4 | 5 => OpenRgbZoneType::Matrix,
        _ => OpenRgbZoneType::Linear,
    }
}

fn read_segment(r: &mut BinReader<'_>, protocol: u32) -> Option<OpenRgbSegment> {
    let name = r.read_bstring()?;
    let zone_type = zone_kind(r.read_u32()?);
    let start_led = r.read_u32()? as usize;
    let led_count = r.read_u32()? as usize;
    let (matrix, flags) = if protocol >= 6 {
        let n = usize::from(r.read_u16()?);
        (r.read_bytes(n)?, r.read_u32()?)
    } else {
        (&[][..], 0)
    };
    let (matrix_rows, matrix_cols, matrix_map) = parse_matrix(matrix, led_count).unwrap_or_default();
    Some(OpenRgbSegment { name, zone_type, start_led, led_count, flags, matrix_rows, matrix_cols, matrix_map })
}

fn parse_topology<'a>(r: &mut BinReader<'a>, protocol: u32) -> Option<ControllerTopology<'a>> {
    let num_modes = r.read_u16()?;
    let active_mode = r.read_i32()?;
    let mut direct = None;
    let mut direct_flags = 0;
    let mut setup_valid = (0..i32::from(num_modes)).contains(&active_mode);
    let mut mode = OpenRgbModeStatus::NoDirect;
    for mode_idx in 0..num_modes {
        let start = r.pos;
        let (name, flags, color_mode) = read_mode(r, protocol)?;
        let idx = i32::from(mode_idx);
        if name.eq_ignore_ascii_case("direct") {
            if direct.is_some() {
                setup_valid = false;
                continue;
            }
            setup_valid &= name == "Direct" && color_mode == 1;
            direct = Some((idx, &r.data[start..r.pos]));
            direct_flags = flags;
            mode = if active_mode == idx {
                OpenRgbModeStatus::DirectActive
            } else if mode == OpenRgbModeStatus::CustomActive {
                mode
            } else {
                OpenRgbModeStatus::DirectAvailable
            };
        } else if active_mode == idx && name.eq_ignore_ascii_case("custom") {
            mode = OpenRgbModeStatus::CustomActive;
        }
    }

    let num_zones = usize::from(r.read_u16()?);
    if num_zones > MAX_ZONES_PER_CONTROLLER {
        return None;
    }
    let mut zones = Vec::new();
    let mut start_led = 0usize;
    let mut remaining_segments = MAX_ZONE_LEDS;
    for index in 0..num_zones {
        let name = r.read_bstring()?;
        let raw_type = r.read_u32()?;
        let leds_min = r.read_u32()? as usize;
        let leds_max = r.read_u32()? as usize;
        let configured_leds = r.read_u32()? as usize;
        let matrix_len = usize::from(r.read_u16()?);
        let matrix = r.read_bytes(matrix_len)?;
        let mut segments = Vec::new();
        if protocol >= 4 {
            // Segment indices are subranges of the zone. They must never
            // consume a route index, even if an earlier channel is empty.
            let count = usize::from(r.read_u16()?);
            remaining_segments = remaining_segments.checked_sub(count)?;
            for _ in 0..count {
                segments.push(read_segment(r, protocol)?);
            }
        }
        let flags = if protocol >= 5 { r.read_u32()? } else { 0 };
        if protocol >= 6 {
            r.read_i32()?; // zone's active mode precedes the mode count
            for _ in 0..r.read_u16()? {
                read_mode(r, protocol)?;
            }
            r.skip_bstring()?; // display name, independent of channel identity
        }
        let led_count = if flags & ZONE_SIZE_EFFECTS_ONLY != 0 {
            configured_leds.min(1)
        } else {
            configured_leds
        };
        let next_led = start_led.checked_add(led_count)?;
        if next_led > MAX_ZONE_LEDS {
            return None;
        }
        let (matrix_rows, matrix_cols, matrix_map) =
            parse_matrix(matrix, led_count).unwrap_or_default();
        zones.push(OpenRgbZoneInfo {
            index,
            name: if name.is_empty() { format!("Zone {}", index + 1) } else { name },
            zone_type: zone_kind(raw_type),
            led_count,
            leds_min,
            leds_max,
            start_led,
            matrix_rows,
            matrix_cols,
            matrix_map,
            setup: OpenRgbZoneSetup { configured_leds, flags, segments, raw_type, has_matrix: matrix_len != 0 },
        });
        start_led = next_led;
    }

    let described_leds = usize::from(r.read_u16()?);
    for _ in 0..described_leds {
        r.skip_bstring()?;
        if protocol < 6 {
            r.read_u32()?; // implementation-specific LED value
        }
    }
    let led_count = usize::from(r.read_u16()?);
    r.read_bytes(led_count * 4)?;
    let mut flags = 0;
    if protocol >= 5 {
        for _ in 0..r.read_u16()? {
            r.skip_bstring()?;
        }
        flags = r.read_u32()?;
        if flags & CONTROLLER_HIDDEN != 0 {
            return None;
        }
    }
    if protocol >= 6 {
        r.skip_bstring()?;
        let config_len = r.read_u32()? as usize;
        r.read_bytes(config_len)?;
    }
    if r.pos != r.data.len() || start_led > led_count {
        return None;
    }
    if start_led == 0 && led_count > 0 {
        // A nonempty controller-only buffer has no zone packet target.
        // Preserve the legacy whole-controller fallback only in this case.
        zones.clear();
    }
    setup_valid &= start_led == led_count && described_leds == led_count;
    Some(ControllerTopology { active_mode, mode, direct, direct_flags, flags, setup_valid, led_count, zones })
}

fn parse_matrix(bytes: &[u8], led_count: usize) -> Option<(usize, usize, Vec<i32>)> {
    let mut r = BinReader::new(bytes);
    let rows = r.read_u32()? as usize;
    let cols = r.read_u32()? as usize;
    let cells = rows.checked_mul(cols)?;
    if cells == 0 || cells != (bytes.len() - 8) / 4 || !(bytes.len() - 8).is_multiple_of(4) {
        return None;
    }
    let mut map = Vec::with_capacity(cells);
    for _ in 0..cells {
        let led = r.read_u32()? as usize;
        map.push(if led < led_count { led as i32 } else { -1 });
    }
    Some((rows, cols, map))
}

pub fn probe_server(host: &str, port: u16) -> OpenRgbStatus {
    connect_and_handshake(host, port).0
}

#[cfg(test)]
mod compatibility;
#[cfg(test)]
mod zone_protocol;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_orgb_header_little_endian() {
        let pkt = encode_packet(1, 50, b"AB");
        assert_eq!(&pkt[0..4], b"ORGB");
        assert_eq!(u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]), 1);
        assert_eq!(u32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]), 50);
        assert_eq!(u32::from_le_bytes([pkt[12], pkt[13], pkt[14], pkt[15]]), 2);
        assert_eq!(&pkt[16..], b"AB");
    }

    #[test]
    fn controller_names_slug_like_zone_ids() {
        assert_eq!(slugify("Gigabyte GeForce RTX 5080 Gaming OC"), "gigabyte-geforce-rtx-5080-gaming-oc");
        assert_eq!(slugify("Keychron K2 HE"), "keychron-k2-he");
        assert_eq!(slugify("  ASUS  Aura (Motherboard)  "), "asus-aura-motherboard");
    }

    #[test]
    fn encodes_update_leds_with_color_order() {
        let body = encode_update_leds(&[[10, 20, 30]], ColorOrder::Grb);
        // 4 bytes total_size + 2 bytes count + 4 bytes color = 10
        assert_eq!(body.len(), 10);
        assert_eq!(u32::from_le_bytes([body[0], body[1], body[2], body[3]]), 10);
        assert_eq!(u16::from_le_bytes([body[4], body[5]]), 1);
        // GRB -> [20, 10, 30, 0]
        assert_eq!(&body[6..10], &[20, 10, 30, 0]);
    }

    #[test]
    fn classifies_frame_changes_as_none_creep_or_visible() {
        let bright = [[200, 120, 60], [90, 180, 140]];
        assert_eq!(classify_change(&bright, &bright), FrameChange::None);
        assert_eq!(
            classify_change(&bright, &[[201, 119, 60], [90, 182, 140]]),
            FrameChange::Creep
        );
        assert_eq!(
            classify_change(&bright, &[[203, 120, 60], [90, 180, 140]]),
            FrameChange::Visible
        );
        // Near black a single step is visible, so dim LEDs never creep.
        assert_eq!(
            classify_change(&[[10, 4, 0]], &[[11, 4, 0]]),
            FrameChange::Visible
        );
        // A dark channel next to a bright one is fine to hold back.
        assert_eq!(
            classify_change(&[[255, 0, 166]], &[[255, 1, 166]]),
            FrameChange::Creep
        );
        assert_eq!(classify_change(&[], &bright), FrameChange::Visible);
    }

    #[test]
    fn creep_changes_wait_for_the_interval_but_visible_ones_do_not() {
        let t0 = Instant::now();
        let prev = [[200u8, 120, 60]];
        let creep = [[201u8, 120, 60]];
        let visible = [[210u8, 120, 60]];
        let soon = t0 + Duration::from_millis(100);
        let later = t0 + CREEP_INTERVAL;

        assert!(!should_send(Some(&prev), Some(t0), &prev, soon, false));
        assert!(!should_send(Some(&prev), Some(t0), &creep, soon, false));
        assert!(should_send(Some(&prev), Some(t0), &creep, later, false));
        assert!(should_send(Some(&prev), Some(t0), &visible, soon, false));
        // Keepalive resends even an unchanged frame; a first frame always goes out.
        assert!(should_send(Some(&prev), Some(t0), &prev, soon, true));
        assert!(should_send(None, None, &prev, soon, false));
        assert!(should_send(Some(&prev), None, &creep, soon, false));
    }

    #[test]
    fn slow_drift_sends_about_four_times_a_second_and_stays_within_two_steps() {
        // 89 LEDs drifting ~0.1 step per 30 fps frame, like a speed-14 gradient.
        let truth = |frame: u32| -> Vec<[u8; 3]> {
            (0..89u32)
                .map(|i| {
                    let f = frame as f32;
                    [
                        (150.0 + i as f32 * 0.7 + 0.1 * f).round() as u8,
                        (60.0 + i as f32 * 0.5 + 0.09 * f).round() as u8,
                        (180.0 - 0.03 * f).round() as u8,
                    ]
                })
                .collect()
        };
        let t0 = Instant::now();
        let mut last: Vec<[u8; 3]> = Vec::new();
        let mut last_at = None;
        let mut sends = 0;
        let mut naive_sends = 0;
        let mut prev_truth: Vec<[u8; 3]> = Vec::new();
        for frame in 0..90u32 {
            let now = t0 + Duration::from_millis(33 * frame as u64);
            let colors = truth(frame);
            if colors != prev_truth {
                naive_sends += 1;
            }
            if should_send(Some(&last), last_at, &colors, now, false) {
                sends += 1;
                last.clone_from(&colors);
                last_at = Some(now);
            }
            let lag = last
                .iter()
                .zip(&colors)
                .flat_map(|(a, b)| (0..3).map(move |c| a[c].abs_diff(b[c])))
                .max()
                .unwrap_or(0);
            assert!(lag <= CREEP_MAX_STEP, "frame {frame}: LEDs lag by {lag} steps");
            prev_truth = colors;
        }
        assert!(naive_sends >= 80, "drift should change most frames ({naive_sends})");
        assert!((10..=14).contains(&sends), "3 s of drift took {sends} sends");
    }

    #[test]
    fn push_colors_encodes_once_dedups_identical_frames_and_reuses_buffers() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock OpenRGB");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept client");
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut received = Vec::new();
            while let Some((dev, pkt_type, body)) = read_packet(&mut s) {
                received.push((dev, pkt_type, body));
                if received.len() == 4 {
                    break;
                }
            }
            received
        });

        let stream = TcpStream::connect(addr).expect("connect mock OpenRGB");
        let mut client = OpenRgbClient::new();
        client.stream = Some(stream);
        client.controllers = vec![
            OpenRgbControllerInfo {
                index: 0,
                name: "RTX 5080".to_string(),
                led_count: 4,
            },
            OpenRgbControllerInfo {
                index: 1,
                name: "Keychron K2 HE".to_string(),
                led_count: 4,
            },
        ];
        client.last_sent = vec![Vec::new(); 2];

        let frame_a = [[0xE0, 0x7A, 0x47], [0x8F, 0xA8, 0x8B]];
        client.push_colors(&frame_a, ColorOrder::Rgb);
        // Identical frame within keepalive window must send zero packets
        client.push_colors(&frame_a, ColorOrder::Rgb);

        let payload_cap = client.payload_buf.capacity();
        let pkt_cap = client.pkt_buf.capacity();
        let last_ptr0 = client.last_sent[0].as_ptr();

        let frame_b = [[0x60, 0xA5, 0xFA], [0xF5, 0x9E, 0x0B]];
        client.push_colors(&frame_b, ColorOrder::Rgb);

        // Scratch & last_sent buffers were reused in place without reallocating
        assert_eq!(client.payload_buf.capacity(), payload_cap);
        assert_eq!(client.pkt_buf.capacity(), pkt_cap);
        assert_eq!(client.last_sent[0].as_ptr(), last_ptr0);

        client.disconnect();
        let received = server.join().expect("server thread");
        assert_eq!(received.len(), 4);
        assert_eq!(received[0].0, 0);
        assert_eq!(received[1].0, 1);
        assert_eq!(received[0].1, PKT_UPDATE_LEDS);
        assert_eq!(received[0].2, received[1].2);
        assert_eq!(received[2].0, 0);
        assert_eq!(received[3].0, 1);
        assert_eq!(received[2].2, received[3].2);
        assert_ne!(received[0].2, received[2].2);
    }

    #[test]
    fn empty_sdk_is_online_without_a_writer_and_recovers_on_a_later_probe() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock OpenRGB");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            // Attempt 1: drop connection before sending controller count
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = read_packet(&mut s); // protocol version
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_PROTOCOL_VERSION,
                    &3u32.to_le_bytes(),
                ));
                let _ = read_packet(&mut s); // client name
                let _ = read_packet(&mut s); // controller count -> close without replying
            }

            // Attempt 2: reply with 0 controllers (OpenRGB still initializing)
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = read_packet(&mut s);
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_PROTOCOL_VERSION,
                    &3u32.to_le_bytes(),
                ));
                let _ = read_packet(&mut s);
                let _ = read_packet(&mut s);
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_CONTROLLER_COUNT,
                    &0u32.to_le_bytes(),
                ));
            }

            // Attempt 3: reply count = 2, then close before sending controller data
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = read_packet(&mut s);
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_PROTOCOL_VERSION,
                    &3u32.to_le_bytes(),
                ));
                let _ = read_packet(&mut s);
                let _ = read_packet(&mut s);
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_CONTROLLER_COUNT,
                    &2u32.to_le_bytes(),
                ));
                let _ = read_packet(&mut s); // controller data 0 -> close
            }

            // Attempt 4: reply with 1 valid controller so periodic rescan recovers cleanly
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = read_packet(&mut s);
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_PROTOCOL_VERSION,
                    &3u32.to_le_bytes(),
                ));
                let _ = read_packet(&mut s);
                let _ = read_packet(&mut s);
                let _ = s.write_all(&encode_packet(
                    0,
                    PKT_REQUEST_CONTROLLER_COUNT,
                    &1u32.to_le_bytes(),
                ));
                let _ = read_packet(&mut s); // controller data 0
                let name = b"RTX 5080\0";
                let mut data = Vec::with_capacity(10 + name.len());
                data.extend_from_slice(&((10 + name.len()) as u32).to_le_bytes());
                data.extend_from_slice(&0i32.to_le_bytes());
                data.extend_from_slice(&(name.len() as u16).to_le_bytes());
                data.extend_from_slice(name);
                let _ = s.write_all(&encode_packet(0, PKT_REQUEST_CONTROLLER_DATA, &data));
                let _ = read_packet(&mut s); // set custom mode
            }
        });

        let mut client = OpenRgbClient::new();

        let st1 = client.ensure_connected("127.0.0.1", addr.port());
        assert!(!st1.connected);
        assert!(!client.is_connected());
        assert_eq!(st1.controller_count, 0);

        let st2 = client.ensure_connected("127.0.0.1", addr.port());
        // An empty server completed the SDK handshake. It has no stream for
        // lighting output, so later discovery must still be able to retry.
        assert!(st2.connected);
        assert!(!st2.has_controllers());
        assert!(!st2.starting);
        assert!(!client.is_connected());
        assert_eq!(st2.controller_count, 0);

        let st3 = client.ensure_connected("127.0.0.1", addr.port());
        assert!(!st3.connected);
        assert!(!client.is_connected());
        assert!(st3.controllers.is_empty());

        let st4 = client.ensure_connected("127.0.0.1", addr.port());
        assert!(st4.connected);
        assert!(st4.has_controllers());
        assert!(client.is_connected());
        assert_eq!(st4.controller_count, 1);
        assert_eq!(st4.controllers.len(), 1);
        assert_eq!(st4.controllers[0].name, "RTX 5080");

        client.disconnect();
        server.join().expect("mock server thread");
    }

    pub(super) fn write_bstring(buf: &mut Vec<u8>, s: &str) {
        let len = (s.len() + 1) as u16;
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
        buf.push(0);
    }

    pub(super) fn build_mock_controller_data(
        name: &str,
        vendor: &str,
        serial: &str,
        location: &str,
        modes: &[&str],
        zones: &[(&str, i32, u32)],
        protocol: u32,
    ) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend_from_slice(&0u32.to_le_bytes()); // data_size placeholder
        body.extend_from_slice(&1i32.to_le_bytes()); // device_type
        write_bstring(&mut body, name);
        if protocol >= 1 {
            write_bstring(&mut body, vendor);
        }
        write_bstring(&mut body, "Mock device");
        write_bstring(&mut body, "1.0");
        write_bstring(&mut body, serial);
        write_bstring(&mut body, location);

        body.extend_from_slice(&(modes.len() as u16).to_le_bytes());
        body.extend_from_slice(&0i32.to_le_bytes()); // active_mode
        for (mi, mname) in modes.iter().enumerate() {
            write_bstring(&mut body, mname);
            body.extend_from_slice(&(mi as i32).to_le_bytes()); // value
            body.extend_from_slice(&0u32.to_le_bytes()); // flags
            body.extend_from_slice(&0u32.to_le_bytes()); // speed_min
            body.extend_from_slice(&100u32.to_le_bytes()); // speed_max
            if protocol >= 3 {
                body.extend_from_slice(&0u32.to_le_bytes()); // brightness_min
                body.extend_from_slice(&100u32.to_le_bytes()); // brightness_max
            }
            body.extend_from_slice(&0u32.to_le_bytes()); // colors_min
            body.extend_from_slice(&0u32.to_le_bytes()); // colors_max
            body.extend_from_slice(&50u32.to_le_bytes()); // speed
            if protocol >= 3 {
                body.extend_from_slice(&100u32.to_le_bytes()); // brightness
            }
            body.extend_from_slice(&0u32.to_le_bytes()); // direction
            body.extend_from_slice(&1u32.to_le_bytes()); // color_mode = PER_LED
            body.extend_from_slice(&0u16.to_le_bytes()); // num_colors
        }

        body.extend_from_slice(&(zones.len() as u16).to_le_bytes());
        let mut total_leds = 0u32;
        for &(zname, ztype, zleds) in zones {
            write_bstring(&mut body, zname);
            body.extend_from_slice(&ztype.to_le_bytes());
            body.extend_from_slice(&0u32.to_le_bytes()); // leds_min
            body.extend_from_slice(&zleds.to_le_bytes()); // leds_max
            body.extend_from_slice(&zleds.to_le_bytes()); // leds_count
            body.extend_from_slice(&0u16.to_le_bytes()); // matrix_len
            if protocol >= 4 {
                body.extend_from_slice(&0u16.to_le_bytes()); // segment count
            }
            if protocol >= 5 {
                body.extend_from_slice(&0u32.to_le_bytes()); // zone flags
            }
            total_leds += zleds;
        }

        body.extend_from_slice(&(total_leds as u16).to_le_bytes());
        for i in 0..total_leds {
            write_bstring(&mut body, &format!("LED {i}"));
            body.extend_from_slice(&i.to_le_bytes());
        }
        body.extend_from_slice(&(total_leds as u16).to_le_bytes());
        for _ in 0..total_leds {
            body.extend_from_slice(&[0u8; 4]);
        }
        if protocol >= 5 {
            body.extend_from_slice(&0u16.to_le_bytes()); // alternate LED names
            body.extend_from_slice(&0u32.to_le_bytes()); // controller flags
        }

        let len = body.len() as u32;
        body[0..4].copy_from_slice(&len.to_le_bytes());
        body
    }

    #[test]
    fn parses_full_controller_data_zones_modes_vid_pid_and_selects_direct_mode() {
        use std::net::TcpListener;
        use std::thread;

        let raw = build_mock_controller_data(
            "ASUS AURA LED Controller",
            "ASUS",
            "SER-999",
            r"HID: \\?\hid#vid_0b05&pid_19af&mi_02#7&1234",
            &["Static", "Breathing", "Direct"],
            &[("ARGB 1", 1, 16), ("ARGB 2", 1, 24)],
            3,
        );
        let (meta, direct_bytes) = parse_controller_data(0, &raw, 3);
        assert_eq!(meta.name, "ASUS AURA LED Controller");
        assert_eq!(meta.led_count, 40);
        assert_eq!(meta.zones.len(), 2);
        assert_eq!(meta.zones[0].start_led, 0);
        assert_eq!(meta.zones[1].start_led, 16);
        assert_eq!(meta.direct_mode_index, Some(2));
        assert!(direct_bytes.is_some());
        assert_eq!(meta.usb_vid_pid, Some((0x0B05, 0x19AF)));
        assert!(meta.matches_native_hid(&[(0x0B05, 0x19AF)]));
        assert!(!meta.matches_native_hid(&[(0x1E71, 0x2022)]));

        // End-to-end handshake: server injects async DEVICE_LIST_UPDATED (100) before replies
        // and verifies client sends PKT_UPDATE_MODE (1101) with mode_idx=2 instead of 1100.
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        let raw_clone = raw.clone();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = read_packet(&mut s); // protocol version
            let _ = s.write_all(&encode_packet(0, PKT_DEVICE_LIST_UPDATED, &[])); // async noise!
            let _ = s.write_all(&encode_packet(
                0,
                PKT_REQUEST_PROTOCOL_VERSION,
                &3u32.to_le_bytes(),
            ));
            let _ = read_packet(&mut s); // client name
            let _ = read_packet(&mut s); // controller count
            let _ = s.write_all(&encode_packet(0, PKT_DEVICE_LIST_UPDATED, &[])); // async noise!
            let _ = s.write_all(&encode_packet(
                0,
                PKT_REQUEST_CONTROLLER_COUNT,
                &1u32.to_le_bytes(),
            ));
            let _ = read_packet(&mut s); // controller data 0
            let _ = s.write_all(&encode_packet(0, PKT_DEVICE_LIST_UPDATED, &[])); // async noise!
            let _ = s.write_all(&encode_packet(0, PKT_REQUEST_CONTROLLER_DATA, &raw_clone));
            // A change after the count invalidates the entire inventory.
            assert_eq!(read_packet(&mut s).unwrap(), (0, PKT_REQUEST_CONTROLLER_COUNT, vec![]));
            s.write_all(&encode_packet(0, PKT_REQUEST_CONTROLLER_COUNT, &1u32.to_le_bytes())).unwrap();
            assert_eq!(read_packet(&mut s).unwrap().1, PKT_REQUEST_CONTROLLER_DATA);
            s.write_all(&encode_packet(0, PKT_REQUEST_CONTROLLER_DATA, &raw_clone)).unwrap();
            read_packet(&mut s) // expect PKT_UPDATE_MODE (1101)
        });

        let mut client = OpenRgbClient::new();
        let st = client.ensure_connected("localhost", addr.port());
        assert!(st.connected, "localhost resolution & async skip should succeed: {}", st.message);
        assert_eq!(st.controllers[0].led_count, 40);
        assert_eq!(client.controller_meta()[0].direct_mode_index, Some(2));
        let mode_pkt = srv.join().expect("srv").expect("mode packet");
        assert_eq!(mode_pkt.0, 0);
        assert_eq!(mode_pkt.1, PKT_UPDATE_MODE);
        assert_eq!(
            i32::from_le_bytes([mode_pkt.2[4], mode_pkt.2[5], mode_pkt.2[6], mode_pkt.2[7]]),
            2
        );
        client.disconnect();
    }

    #[test]
    fn resample_colors_fits_small_and_large_openrgb_controllers() {
        let src: Vec<[u8; 3]> = (0..120).map(|i| [(i * 2) as u8, 100, (240 - i * 2) as u8]).collect();
        let mut small = Vec::new();
        resample_colors_into(&src, 8, &mut small);
        assert_eq!(small.len(), 8);
        assert_eq!(small[0], src[0]);
        assert_eq!(small[7], src[119]);

        let mut single = Vec::new();
        resample_colors_into(&[[100, 0, 0], [0, 100, 0]], 1, &mut single);
        assert_eq!(single, vec![[50, 50, 0]]);

        let mut big = Vec::new();
        resample_colors_into(&src, 150, &mut big);
        assert_eq!(big.len(), 150);
        assert_eq!(big[0], src[0]);
        assert_eq!(big[149], src[119]);
    }

    #[test]
    fn resolves_localhost_and_disambiguates_duplicate_openrgb_ram_sticks() {
        let addrs = resolve_socket_addrs("localhost", 6742).expect("resolve localhost");
        assert!(!addrs.is_empty());
        assert!(addrs[0].is_ipv4(), "IPv4 should sort before IPv6 for OpenRGB");

        let ram_a = build_mock_controller_data(
            "Corsair Vengeance Pro RGB",
            "Corsair",
            "",
            "I2C: AMD PIIX4, address 0x58",
            &["Direct"],
            &[("DIMM", 1, 10)],
            3,
        );
        let ram_b = build_mock_controller_data(
            "Corsair Vengeance Pro RGB",
            "Corsair",
            "",
            "I2C: AMD PIIX4, address 0x59",
            &["Direct"],
            &[("DIMM", 1, 10)],
            3,
        );
        let (meta_a, _) = parse_controller_data(0, &ram_a, 3);
        let (meta_b, _) = parse_controller_data(1, &ram_b, 3);
        assert_ne!(meta_a.location_key, meta_b.location_key);

        let mut client = OpenRgbClient::new();
        client.controllers = vec![
            OpenRgbControllerInfo {
                index: 0,
                name: meta_a.name.clone(),
                led_count: 10,
            },
            OpenRgbControllerInfo {
                index: 1,
                name: meta_b.name.clone(),
                led_count: 10,
            },
        ];
        client.controller_slugs = vec![meta_a.slug.clone(), meta_b.slug.clone()];
        let z0 = meta_a.zone_id(0);
        let z1 = meta_b.zone_id(0);
        client.controller_meta = vec![meta_a, meta_b];

        let plan = client.build_routes_for_zones(&[z0, z1], &[]);
        assert!(plan.has_openrgb_zones);
        assert_eq!(plan.routes, vec![(0, vec![0]), (1, vec![1])]);
    }

    fn ram_routes(serial: &str, locations: &[&str]) -> OpenRgbClient {
        let mut client = OpenRgbClient::new();
        for (i, location) in locations.iter().enumerate() {
            let raw = build_mock_controller_data(
                "RAM", "Vendor", serial, location, &["Direct"],
                &[("Left", 1, 2), ("Right", 1, 2)], 3,
            );
            let (meta, _) = parse_controller_data(i as u32, &raw, 3);
            client.controllers.push(OpenRgbControllerInfo {
                index: meta.index,
                name: meta.name.clone(),
                led_count: meta.led_count,
            });
            client.controller_slugs.push(meta.slug.clone());
            client.controller_meta.push(meta);
        }
        disambiguate_controller_location_keys(&mut client.controller_meta);
        client
    }

    fn checked_preview(
        client: &OpenRgbClient,
        native: &[(u16, u16)],
        active: &[String],
        dismissed: &[String],
    ) -> OpenRgbZoneRoutes {
        let preview = inventory_routes(client.controller_meta(), native, active, dismissed);
        let mut actual = client.build_routes_for_zones_with_dismissed(active, native, dismissed);
        assert_eq!(actual.session_id, client.probe_gen);
        actual.session_id = 0;
        assert_eq!(preview, actual);
        let mut outputs = std::collections::HashSet::new();
        let mut bindings = std::collections::HashSet::new();
        for (slot, zones) in &preview.route_zones {
            for &(zone, binding) in zones {
                assert!(outputs.insert((*slot, zone)), "duplicate SDK writer");
                assert!(bindings.insert(binding), "one saved zone drove multiple outputs");
            }
        }
        preview
    }

    #[test]
    fn inventory_routes_preserve_old_paths_and_deduplicate_canonical_bindings() {
        let pair = ram_routes("shared", &["Slot A", "Slot B"]);
        let mut client = ram_routes("shared", &["Slot B"]);
        client.probe_gen = 17;
        let old = pair.controller_meta[1].zone_id(0);
        let current = &client.controller_meta[0];
        let active = [
            pair.controller_meta[0].zone_id(0),
            old.clone(),
            current.zone_id(0),
            current.zone_id(1),
        ];
        let preview = checked_preview(&client, &[], &active, &[]);
        assert_eq!(preview.route_zones, [(0, vec![(0, 1), (1, 3)])]);
        let dismissed = checked_preview(&client, &[], &active, &[old]);
        assert_eq!(dismissed.route_zones, [(0, vec![(1, 3)])]);
        // The surviving controller's serial alone cannot bind a pair.
        assert!(checked_preview(&pair, &[], &active[2..], &[]).routes.is_empty());
    }

    #[test]
    fn inventory_routes_expose_model_only_group_movement_before_adding_a_sibling() {
        let client = ram_routes("", &["Slot B", "Slot A"]);
        let mut ids = vec!["openrgb:ram/z1".to_string(), "openrgb:ram/z1".to_string()];
        assert_eq!(checked_preview(&client, &[], &ids, &[]).route_zones, [(1, vec![(1, 0)])]);
        ids.push(client.controller_meta[1].zone_id(0));
        let moved = checked_preview(&client, &[], &ids, &[]);
        assert_eq!(moved.route_zones, [(0, vec![(1, 0)]), (1, vec![(0, 2)])]);
        let blocked = checked_preview(&client, &[], &ids, &ids[..1]);
        assert_eq!(blocked.route_zones, [(1, vec![(0, 2)])]);
        let single = ram_routes("", &["Slot A"]);
        let displaced = checked_preview(&single, &[], &ids, &[]);
        assert_eq!(displaced.route_zones, [(0, vec![(0, 2)])]);
    }

    #[test]
    fn inventory_routes_respect_cached_native_slots_usb_exclusions_and_remote_identity() {
        let mut client = ram_routes("", &["Local", "USB", "Remote", "Empty"]);
        let usb = (0x1234, 0x5678);
        client.native_slots = vec![true, false, false, false];
        client.controller_meta[0].link.native_owned = true;
        client.controller_meta[1].usb_vid_pid = Some(usb);
        client.controller_meta[2].usb_vid_pid = Some(usb);
        client.controller_meta[2].remote_sdk = true;
        client.controller_meta[3].led_count = 0;
        let mut ids = vec!["openrgb:ram/z1".to_string()];
        assert!(checked_preview(&client, &[usb], &ids, &[]).routes.is_empty());
        ids.extend(client.controller_meta.iter().map(|m| m.zone_id(0)));
        let plan = checked_preview(&client, &[usb], &ids, &[]);
        assert_eq!(plan.skip_fallback, [true, true, false, true]);
        assert_eq!(plan.route_zones, [(2, vec![(0, 3)])]);
        assert!(!checked_preview(&client, &[usb], &[], &[]).has_openrgb_zones);
        assert!(checked_preview(&OpenRgbClient::new(), &[], &ids, &[]).routes.is_empty());
    }

    #[test]
    fn missing_location_never_drives_a_different_local_or_remote_controller() {
        let mut client = ram_routes("", &["Slot B"]);
        let saved = ["openrgb:ram:slot-a/z0".to_string()];
        for remote in [false, true] {
            client.controller_meta[0].remote_sdk = remote;
            let plan = client.build_routes_for_zones(&saved, &[]);
            assert!(plan.has_openrgb_zones, "do not fall through to generic output");
            assert!(plan.routes.is_empty() && plan.route_zones.is_empty());
            let exact = [client.controller_meta[0].zone_id(0)];
            assert_eq!(client.build_routes_for_zones(&exact, &[]).routes, [(0, vec![0])]);
        }
    }

    #[test]
    fn dismissed_controller_receives_no_mode_frame_or_blackout_after_sibling_unplug() {
        let mut client = ram_routes("", &["Slot B"]);
        let saved = ["openrgb:ram:slot-a/z0".to_string()];
        let dismissed = [client.controller_meta[0].zone_id(0)];
        let plan = client.build_routes_for_zones_with_dismissed(&saved, &[], &dismissed);
        let (mut writer, mut peer) = loopback_writer();
        client.stream = writer.stream.take();
        client.pending_modes.push(ControllerMode {
            packet: encode_packet(0, PKT_UPDATE_MODE, &[]),
            active: false,
        });
        for colors in [vec![[1, 2, 3]; 2], vec![[0, 0, 0]; 64]] {
            let frame = crate::engine::ZoneFrame {
                zone_id: saved[0].clone(),
                zone_name: String::new(),
                enabled: true,
                layout: crate::geometry::ZoneLayout::Strip {
                    leds: colors.len(),
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.3,
                    reverse: false,
                },
                canvas_pos: Arc::new(Vec::new()),
                fan_rings: Arc::new(Vec::new()),
                colors,
            };
            client.push_routed_plan_with_orders(&plan, &[frame], &[]);
        }
        client.disconnect();
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0, "unexpected SDK traffic");
    }

    #[test]
    fn same_serial_survivor_matches_only_its_own_historical_location_and_dismissals() {
        let pair = ram_routes("shared", &["Slot A", "Slot B"]);
        let a = pair.controller_meta[0].zone_id(0);
        let b = pair.controller_meta[1].zone_id(0);
        let single = ram_routes("shared", &["Slot B"]);
        let current = single.controller_meta[0].zone_id(0);
        assert_ne!(b, current);
        let plan = single.build_routes_for_zones(&[a, b.clone()], &[]);
        assert_eq!(plan.routes, [(0, vec![1])]);
        let plan = single.build_routes_for_zones_with_dismissed(
            &[current.clone(), single.controller_meta[0].zone_id(1)], &[], &[b],
        );
        assert_eq!(plan.route_zones, [(0, vec![(1, 1)])]);
        // A shared serial by itself cannot select one of two matching sticks.
        assert!(pair.build_routes_for_zones(&[current], &[]).routes.is_empty());
    }

    #[test]
    fn legacy_slug_only_routes_stay_together_and_respect_per_zone_dismissals() {
        let client = ram_routes("", &["Slot B", "Slot A"]);
        let zones = ["openrgb:ram/z1".to_string(), "openrgb:ram/z0".to_string()];
        let plan = client.build_routes_for_zones(&zones, &[]);
        assert_eq!(plan.route_zones, [(1, vec![(0, 1), (1, 0)])]);
        let dismissed = [client.controller_meta[1].zone_id(0)];
        let plan = client.build_routes_for_zones_with_dismissed(&zones, &[], &dismissed);
        assert_eq!(plan.route_zones, [(1, vec![(1, 0)])]);
        let plan = client.build_routes_for_zones_with_dismissed(&zones, &[], &zones);
        assert!(plan.routes.is_empty() && plan.route_zones.is_empty());
    }

    #[test]
    fn poll_connect_does_not_block_caller_while_probing() {
        let mut client = OpenRgbClient::new();
        let t0 = Instant::now();
        let _ = client.poll_connect("127.0.0.1", 6749);
        assert!(
            t0.elapsed() < Duration::from_millis(50),
            "poll_connect must return immediately without blocking on Windows loopback SYN timeout"
        );
        assert!(client.is_probe_in_flight());
        client.disconnect();
        assert!(!client.is_probe_in_flight());
    }

    #[test]
    fn push_routed_frames_with_orders_reorders_colors_and_flushes_on_order_change() {
        use crate::engine::ZoneFrame;
        use crate::geometry::ZoneLayout;
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let p1 = read_packet(&mut s).expect("rgb packet");
            let p2 = read_packet(&mut s).expect("grb packet");
            (p1, p2)
        });

        let stream = TcpStream::connect(addr).expect("connect");
        let mut client = OpenRgbClient::new();
        client.stream = Some(stream);
        client.controllers = vec![OpenRgbControllerInfo {
            index: 0,
            name: "GPU".to_string(),
            led_count: 1,
        }];
        client.last_sent = vec![Vec::new()];
        client.last_send_at = vec![None];

        let frames = vec![ZoneFrame {
            zone_id: "openrgb:gpu:loc/z0".to_string(),
            zone_name: "GPU".to_string(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 1,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.3,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[0.5, 0.5]]),
            fan_rings: Arc::new(Vec::new()),
            colors: vec![[10, 20, 30]],
        }];
        let routes = vec![(0usize, vec![0usize])];

        client.push_routed_frames_with_orders(&routes, &frames, &[ColorOrder::Rgb]);
        // Changing only ColorOrder on an identical frame must flush immediately as Visible!
        client.push_routed_frames_with_orders(&routes, &frames, &[ColorOrder::Grb]);
        client.disconnect();

        let (p1, p2) = srv.join().expect("srv");
        assert_eq!(&p1.2[6..10], &[10, 20, 30, 0]);
        assert_eq!(&p2.2[6..10], &[20, 10, 30, 0]);
    }

    #[test]
    fn location_key_matches_legacy_migrated_openrgb_zone_ids() {
        let gpu_raw = build_mock_controller_data(
            "Gigabyte GeForce RTX 5080 Gaming OC",
            "Gigabyte",
            "",
            "I2C: Nvidia NvAPI I2C on GPU 0, address 0x75",
            &["Direct"],
            &[
                ("Right fan", 1, 1),
                ("Left fan", 1, 1),
                ("Center fan", 1, 1),
                ("Side", 1, 1),
            ],
            3,
        );
        let (gpu_meta, _) = parse_controller_data(0, &gpu_raw, 3);
        assert_eq!(
            gpu_meta.location_key,
            "i2c-nvidia-nvapi-i2c-on-gpu-0-address-0x75"
        );
        for z in 0..4 {
            assert_eq!(
                gpu_meta.zone_id(z),
                format!(
                    "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:i2c-nvidia-nvapi-i2c-on-gpu-0-address-0x75/z{z}"
                )
            );
        }

        // Non-empty serial takes precedence via slugify(&serial).
        let serial_raw = build_mock_controller_data(
            "Keychron K2 HE",
            "Keychron",
            "SN-A1B2",
            "HID: \\\\?\\hid#vid_3434&pid_0a21",
            &["Direct"],
            &[("Keyboard", 2, 84)],
            3,
        );
        let (serial_meta, _) = parse_controller_data(1, &serial_raw, 3);
        assert_eq!(serial_meta.location_key, "sn-a1b2");
        assert_eq!(serial_meta.zone_id(0), "openrgb:keychron-k2-he:sn-a1b2/z0");

        // Punctuation/non-ASCII-only location falls back to deterministic loc-{hash}.
        let sym_raw = build_mock_controller_data(
            "Custom LED",
            "Vendor",
            "",
            "///:::",
            &["Direct"],
            &[("Strip", 1, 10)],
            3,
        );
        let (sym_meta, _) = parse_controller_data(2, &sym_raw, 3);
        assert!(
            sym_meta.location_key.starts_with("loc-"),
            "empty slug should fall back to loc-hash, got {}",
            sym_meta.location_key
        );

        // Route matching hits exact migrated zone IDs cleanly.
        let mut client = OpenRgbClient::new();
        client.controllers = vec![OpenRgbControllerInfo {
            index: 0,
            name: gpu_meta.name.clone(),
            led_count: 4,
        }];
        client.controller_slugs = vec![gpu_meta.slug.clone()];
        let migrated_ids: Vec<String> = (0..4).map(|z| gpu_meta.zone_id(z)).collect();
        client.controller_meta = vec![gpu_meta];
        let plan = client.build_routes_for_zones(&migrated_ids, &[]);
        assert!(plan.has_openrgb_zones);
        assert_eq!(plan.routes, vec![(0, vec![0, 1, 2, 3])]);
    }

    #[test]
    fn hid_dedup_does_not_block_non_native_asus_terminal_or_fan_only_nzxt_openrgb_devices() {
        // ASUS Aura motherboard (native HID 0x19AF) + external ASUS Aura Terminal (0x1889)
        let mobo_raw = build_mock_controller_data(
            "ASUS AURA LED Controller",
            "ASUS",
            "",
            r"HID: \\?\hid#vid_0b05&pid_19af&mi_02#7&1234",
            &["Direct"],
            &[("ARGB 1", 1, 16)],
            3,
        );
        let terminal_raw = build_mock_controller_data(
            "ASUS ROG Aura Terminal Addressable",
            "ASUS",
            "",
            r"HID: \\?\hid#vid_0b05&pid_1889&mi_00#7&5678",
            &["Direct"],
            &[("Channel 1", 1, 20)],
            3,
        );
        // NZXT RGB & Fan Controller 2011 (fan-only in Airglow native HID -> RGB must go via OpenRGB)
        let nzxt_2011_raw = build_mock_controller_data(
            "NZXT RGB & Fan Controller",
            "NZXT",
            "",
            r"HID: \\?\hid#vid_1e71&pid_2011#7&9999",
            &["Direct"],
            &[("LED 1", 1, 24)],
            3,
        );

        let (mobo, _) = parse_controller_data(0, &mobo_raw, 3);
        let (terminal, _) = parse_controller_data(1, &terminal_raw, 3);
        let (nzxt_2011, _) = parse_controller_data(2, &nzxt_2011_raw, 3);

        // Native RGB HID controllers present: ASUS motherboard 0x19AF + NZXT HUE 2 0x2001
        // (fan-only 0x2011 is excluded from native_rgb_vid_pids).
        let native_rgb = &[(0x0B05u16, 0x19AFu16), (0x1E71, 0x2001)];
        assert!(mobo.matches_native_hid(native_rgb));
        assert!(
            !terminal.matches_native_hid(native_rgb),
            "ASUS Aura Terminal (0x1889) must not be blocked when motherboard (0x19AF) is native"
        );
        assert!(
            !nzxt_2011.matches_native_hid(native_rgb),
            "NZXT 0x2011 must not be blocked by name heuristic when another NZXT hub is native"
        );

        let mut client = OpenRgbClient::new();
        client.controllers = vec![
            OpenRgbControllerInfo {
                index: 0,
                name: mobo.name.clone(),
                led_count: 16,
            },
            OpenRgbControllerInfo {
                index: 1,
                name: terminal.name.clone(),
                led_count: 20,
            },
            OpenRgbControllerInfo {
                index: 2,
                name: nzxt_2011.name.clone(),
                led_count: 24,
            },
        ];
        client.controller_slugs = vec![
            mobo.slug.clone(),
            terminal.slug.clone(),
            nzxt_2011.slug.clone(),
        ];
        client.controller_meta = vec![mobo, terminal, nzxt_2011];

        let plan = client.build_routes_for_zones(&[], native_rgb);
        assert_eq!(plan.skip_fallback, vec![true, false, false]);
    }

    #[test]
    fn partial_or_resized_zones_emit_update_zone_leds_without_shifting_earlier_zones() {
        use crate::engine::ZoneFrame;
        use crate::geometry::ZoneLayout;
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::thread;

        let mobo_raw = build_mock_controller_data(
            "ASUS AURA LED Controller",
            "ASUS",
            "SN123",
            r"HID: \\?\hid#vid_0b05&pid_19af#1",
            &["Direct"],
            &[("ARGB 1", 1, 4), ("ARGB 2", 1, 2)],
            3,
        );
        let (meta, _) = parse_controller_data(0, &mobo_raw, 3);
        let z0_id = meta.zone_id(0);
        let z1_id = meta.zone_id(1);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let p_only_z1 = read_packet(&mut s).expect("partial update_zone_leds packet");
            let p_resized_z0 = read_packet(&mut s).expect("resized z0 packet");
            let p_resized_z1 = read_packet(&mut s).expect("resized z1 packet");
            let p_full = read_packet(&mut s).expect("contiguous full update_leds packet");
            (p_only_z1, p_resized_z0, p_resized_z1, p_full)
        });

        let stream = TcpStream::connect(addr).expect("connect");
        let mut client = OpenRgbClient::new();
        client.stream = Some(stream);
        client.controllers = vec![OpenRgbControllerInfo {
            index: 0,
            name: meta.name.clone(),
            led_count: meta.led_count,
        }];
        client.controller_slugs = vec![meta.slug.clone()];
        client.controller_meta = vec![meta];
        client.last_sent = vec![Vec::new()];
        client.last_send_at = vec![None];

        let mk_frame = |id: &str, colors: Vec<[u8; 3]>| ZoneFrame {
            zone_id: id.to_string(),
            zone_name: id.to_string(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: colors.len(),
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.3,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[0.5, 0.5]; colors.len()]),
            fan_rings: Arc::new(Vec::new()),
            colors,
        };

        // 1. User removed z0 leaving only z1 -> must emit PKT_UPDATE_ZONE_LEDS with zone_idx=1.
        let plan_z1 = client.build_routes_for_zones(std::slice::from_ref(&z1_id), &[]);
        assert_eq!(plan_z1.route_zones, vec![(0, vec![(1, 0)])]);
        let frames_only_z1 = vec![mk_frame(&z1_id, vec![[1, 2, 3], [4, 5, 6]])];
        client.push_routed_plan_with_orders(&plan_z1, &frames_only_z1, &[ColorOrder::Rgb]);

        // 2. Both zones present, but z0 resized to 2 LEDs instead of 4 -> must emit per-zone
        // PKT_UPDATE_ZONE_LEDS (zone 0 and zone 1) so z1 still addresses zone 1, not shifted LEDs.
        let plan_both = client.build_routes_for_zones(&[z0_id.clone(), z1_id.clone()], &[]);
        let frames_resized = vec![
            mk_frame(&z0_id, vec![[10, 20, 30]; 2]),
            mk_frame(&z1_id, vec![[7, 8, 9], [11, 12, 13]]),
        ];
        client.push_routed_plan_with_orders(
            &plan_both,
            &frames_resized,
            &[ColorOrder::Rgb, ColorOrder::Rgb],
        );

        // 3. Contiguous exact zone counts (4 + 2 = 6) -> uses fast-path PKT_UPDATE_LEDS (1050).
        let frames_full = vec![
            mk_frame(&z0_id, vec![[50, 60, 70]; 4]),
            mk_frame(&z1_id, vec![[80, 90, 100]; 2]),
        ];
        client.push_routed_plan_with_orders(
            &plan_both,
            &frames_full,
            &[ColorOrder::Rgb, ColorOrder::Rgb],
        );
        client.disconnect();
        assert!(!client.last_status.connected);

        let (p_only_z1, p_resized_z0, p_resized_z1, p_full) = srv.join().expect("srv");
        assert_eq!(p_only_z1.1, PKT_UPDATE_ZONE_LEDS);
        assert_eq!(u32::from_le_bytes(p_only_z1.2[4..8].try_into().unwrap()), 1);
        assert_eq!(u16::from_le_bytes(p_only_z1.2[8..10].try_into().unwrap()), 2);
        assert_eq!(&p_only_z1.2[10..18], &[1, 2, 3, 0, 4, 5, 6, 0]);

        assert_eq!(p_resized_z0.1, PKT_UPDATE_ZONE_LEDS);
        assert_eq!(u32::from_le_bytes(p_resized_z0.2[4..8].try_into().unwrap()), 0);
        // Resized z0 (2 logical LEDs on a 4-LED hardware zone) must resample to 4 hardware LEDs.
        assert_eq!(u16::from_le_bytes(p_resized_z0.2[8..10].try_into().unwrap()), 4);
        assert_eq!(p_resized_z1.1, PKT_UPDATE_ZONE_LEDS);
        assert_eq!(u32::from_le_bytes(p_resized_z1.2[4..8].try_into().unwrap()), 1);

        assert_eq!(p_full.1, PKT_UPDATE_LEDS);
        assert_eq!(u16::from_le_bytes(p_full.2[4..6].try_into().unwrap()), 6);
    }

    fn loopback_writer() -> (OpenRgbClient, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = OpenRgbClient::new();
        client.stream = Some(TcpStream::connect(listener.local_addr().unwrap()).unwrap());
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        (client, peer)
    }

    #[test]
    fn expired_output_budget_stops_even_a_writable_socket_after_the_idle_probe() {
        let (mut client, mut peer) = loopback_writer();
        client.pkt_buf = encode_packet(0, PKT_UPDATE_LEDS, &[1, 2, 3]);
        client.flush_packets_until(Instant::now());
        assert!(!client.is_connected(), "no budget left to send even the first byte");
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
    }

    #[test]
    fn async_packet_limit_must_not_hide_a_queued_controller_list_change() {
        let (mut client, mut peer) = loopback_writer();
        let mut events = encode_packet(0, PKT_SET_CLIENT_NAME, &[]).repeat(MAX_SKIPPED_ASYNC_PACKETS);
        events.extend(encode_packet(0, PKT_DEVICE_LIST_UPDATED, &[]));
        peer.write_all(&events).unwrap();
        let stream = client.stream.as_ref().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        assert!(stream.peek(&mut [0; 1]).unwrap() > 0);
        client.pkt_buf = encode_packet(0, PKT_UPDATE_MODE, &[]);
        client.flush_packets();
        assert!(!client.is_connected(), "uninspected events cannot authorize a mode change");
        // A close with unread bytes can cause a TCP reset on Windows.
        match peer.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(e) if e.kind() == ErrorKind::ConnectionReset => {}
            result => panic!("unexpected outbound traffic: {result:?}"),
        }
    }

    #[test]
    fn short_sends_do_not_restart_the_budget_or_retry_a_partial_frame_after_expiry() {
        let (mut client, mut peer) = loopback_writer();
        let stream = client.stream.as_mut().unwrap();
        let mut budget = [Duration::from_millis(40), Duration::from_millis(5)].into_iter();
        let mut timeouts = Vec::new();
        let sent = write_batch_with_budget(
            &[1, 2, 3, 4],
            || budget.next(),
            |bytes, timeout| {
                timeouts.push(timeout.as_millis());
                stream.write(&bytes[..1])
            },
        );
        assert!(!sent);
        assert_eq!(timeouts, [40, 5]);
        client.disconnect();
        let mut received = Vec::new();
        peer.read_to_end(&mut received).unwrap();
        assert_eq!(received, [1, 2]);
    }

    #[test]
    fn large_controller_batches_reach_a_healthy_loopback_peer_intact() {
        let (mut client, mut peer) = loopback_writer();
        for index in 0..4 {
            append_update_leds_packet(
                index, &vec![[index as u8, 2, 3]; MAX_ZONE_LEDS], ColorOrder::Rgb,
                &mut client.pkt_buf,
            );
        }
        let expected = client.pkt_buf.clone();
        let reader = thread::spawn(move || {
            let mut actual = vec![0; expected.len()];
            peer.read_exact(&mut actual).unwrap();
            assert!(actual == expected, "frame batch changed in transit");
        });
        client.flush_packets();
        assert!(client.is_connected());
        reader.join().unwrap();
    }

    #[test]
    fn check_stream_liveness_handles_split_headers_and_rejects_corrupt_streams() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let pkt = encode_packet(0, PKT_DEVICE_LIST_UPDATED, &[]);
            // Split the 16-byte header across two writes so first read returns <16 bytes.
            s.write_all(&pkt[..6]).expect("write first 6");
            thread::sleep(Duration::from_millis(10));
            s.write_all(&pkt[6..]).expect("write remaining 10");
            let _ = s.flush();
            s
        });

        let mut client_stream = TcpStream::connect(addr).expect("connect");
        thread::sleep(Duration::from_millis(2));
        assert_eq!(
            check_stream_liveness(&mut client_stream),
            StreamLiveness::DeviceListUpdated
        );
        let _keep_s = srv.join().expect("srv");

        // Garbage / non-ORGB bytes must report Dead rather than silently discarding framing bytes.
        let bad_listener = TcpListener::bind("127.0.0.1:0").expect("bind bad");
        let bad_addr = bad_listener.local_addr().unwrap();
        let bad_srv = thread::spawn(move || {
            let (mut s, _) = bad_listener.accept().expect("accept");
            s.write_all(b"NOT_ORGB_PACKET!").expect("write bad");
            s
        });
        let mut bad_stream = TcpStream::connect(bad_addr).expect("connect bad");
        thread::sleep(Duration::from_millis(5));
        assert_eq!(check_stream_liveness(&mut bad_stream), StreamLiveness::Dead);
        let _keep_bad = bad_srv.join().expect("bad_srv");
    }

    #[test]
    fn check_stream_liveness_returns_immediately_on_pkt_100_and_bounds_slow_drip() {
        use std::net::TcpListener;
        use std::thread;

        // Packet 100 with unsent body must return DeviceListUpdated immediately.
        let l1 = TcpListener::bind("127.0.0.1:0").expect("bind p100");
        let a1 = l1.local_addr().unwrap();
        let s1 = thread::spawn(move || {
            let (mut s, _) = l1.accept().expect("accept p100");
            let mut hdr = [0u8; 16];
            hdr[0..4].copy_from_slice(ORGB_MAGIC);
            hdr[8..12].copy_from_slice(&PKT_DEVICE_LIST_UPDATED.to_le_bytes());
            hdr[12..16].copy_from_slice(&4096u32.to_le_bytes());
            s.write_all(&hdr).expect("write hdr");
            let _ = s.flush();
            thread::sleep(Duration::from_millis(80));
            s
        });
        let mut c1 = TcpStream::connect(a1).expect("connect p100");
        thread::sleep(Duration::from_millis(5));
        let t1 = Instant::now();
        assert_eq!(
            check_stream_liveness(&mut c1),
            StreamLiveness::DeviceListUpdated
        );
        assert!(t1.elapsed() < Duration::from_millis(50));
        let _ = s1.join();

        // Non-100 packet slow-dripping 1 byte every 25ms must hit the 100ms total deadline.
        let l2 = TcpListener::bind("127.0.0.1:0").expect("bind drip");
        let a2 = l2.local_addr().unwrap();
        let s2 = thread::spawn(move || {
            let (mut s, _) = l2.accept().expect("accept drip");
            let mut hdr = [0u8; 16];
            hdr[0..4].copy_from_slice(ORGB_MAGIC);
            hdr[8..12].copy_from_slice(&999u32.to_le_bytes());
            hdr[12..16].copy_from_slice(&512u32.to_le_bytes());
            let _ = s.write_all(&hdr);
            for _ in 0..12 {
                thread::sleep(Duration::from_millis(25));
                if s.write_all(&[0u8]).is_err() {
                    break;
                }
            }
        });
        let mut c2 = TcpStream::connect(a2).expect("connect drip");
        thread::sleep(Duration::from_millis(5));
        let t2 = Instant::now();
        assert_eq!(check_stream_liveness(&mut c2), StreamLiveness::Dead);
        assert!(t2.elapsed() < Duration::from_millis(220));
        let _ = s2.join();
    }

    #[test]
    fn poll_connect_caps_concurrent_probe_threads_at_one() {
        use std::net::TcpListener;
        use std::sync::atomic::AtomicUsize;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind hanging");
        let addr = listener.local_addr().unwrap();
        let _ = listener.set_nonblocking(true);
        let accepted = Arc::new(AtomicUsize::new(0));
        let accepted_bg = Arc::clone(&accepted);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let srv = thread::spawn(move || {
            let mut held = Vec::new();
            while !stop_bg.load(Ordering::Relaxed) {
                if let Ok((s, _)) = listener.accept() {
                    accepted_bg.fetch_add(1, Ordering::SeqCst);
                    held.push(s);
                } else {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        });

        let mut client = OpenRgbClient::new();
        let _ = client.poll_connect("127.0.0.1", addr.port());
        let wait_accept = Instant::now() + Duration::from_millis(200);
        while Instant::now() < wait_accept && accepted.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 1);

        // Disconnect clears `probe_in_flight` but must NOT allow a second concurrent probe thread.
        client.disconnect();
        assert!(!client.is_probe_in_flight());
        assert!(client.probe_thread_active.load(Ordering::Acquire));
        let _ = client.poll_connect("127.0.0.1", addr.port());
        thread::sleep(Duration::from_millis(40));
        assert_eq!(accepted.load(Ordering::SeqCst), 1);

        stop.store(true, Ordering::Relaxed);
        let _ = srv.join();
    }

    #[test]
    fn read_packet_with_deadline_stops_slow_drip_within_total_deadline() {
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind slow pkt");
        let addr = listener.local_addr().unwrap();
        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut hdr = [0u8; 16];
            hdr[0..4].copy_from_slice(ORGB_MAGIC);
            hdr[8..12].copy_from_slice(&PKT_REQUEST_CONTROLLER_COUNT.to_le_bytes());
            hdr[12..16].copy_from_slice(&64u32.to_le_bytes());
            let _ = s.write_all(&hdr);
            for _ in 0..6 {
                thread::sleep(Duration::from_millis(80));
                if s.write_all(&[0u8]).is_err() {
                    break;
                }
            }
        });
        let mut client = TcpStream::connect(addr).expect("connect");
        let t0 = Instant::now();
        assert!(read_packet_with_deadline(&mut client, t0 + Duration::from_millis(160)).is_none());
        assert!(t0.elapsed() < Duration::from_millis(320));
        let _ = srv.join();
    }

    #[test]
    fn check_stream_liveness_performs_initial_nonblocking_read_even_past_deadline() {
        use std::net::TcpListener;

        // Healthy idle socket must remain Alive when the deadline has already elapsed before entry.
        let idle_listener = TcpListener::bind("127.0.0.1:0").expect("bind idle");
        let idle_addr = idle_listener.local_addr().unwrap();
        let idle_srv = thread::spawn(move || {
            let (s, _) = idle_listener.accept().expect("accept idle");
            thread::sleep(Duration::from_millis(30));
            s
        });
        let mut idle_client = TcpStream::connect(idle_addr).expect("connect idle");
        assert_eq!(
            check_stream_liveness_with_deadline(&mut idle_client, Instant::now()),
            StreamLiveness::Alive
        );
        let _ = idle_srv.join();

        // A partial header must still fail when the deadline has already elapsed.
        let split_listener = TcpListener::bind("127.0.0.1:0").expect("bind split");
        let split_addr = split_listener.local_addr().unwrap();
        let split_srv = thread::spawn(move || {
            let (mut s, _) = split_listener.accept().expect("accept split");
            let _ = s.write_all(&ORGB_MAGIC[..2]);
            let _ = s.flush();
            thread::sleep(Duration::from_millis(30));
            s
        });
        let mut split_client = TcpStream::connect(split_addr).expect("connect split");
        split_client
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut peek_buf = [0u8; 1];
        assert_eq!(split_client.peek(&mut peek_buf).expect("peek partial header"), 1);
        assert_eq!(
            check_stream_liveness_with_deadline(&mut split_client, Instant::now()),
            StreamLiveness::Dead
        );
        let _ = split_srv.join();
    }

    #[test]
    fn placeholder_serials_and_duplicate_controllers_are_disambiguated() {
        assert!(is_placeholder_serial("00000000"));
        assert!(is_placeholder_serial("n-a"));
        assert!(is_placeholder_serial("ffffffff"));
        assert!(!is_placeholder_serial("1d0068000b51"));

        let mk = |idx: u32, loc: &str| OpenRgbControllerMeta {
            index: idx,
            device_type: 1,
            name: "Corsair Vengeance RGB".to_string(),
            slug: "corsair-vengeance-rgb".to_string(),
            vendor: "Corsair".to_string(),
            description: String::new(),
            version: String::new(),
            serial: "00000000".to_string(),
            location: loc.to_string(),
            location_key: "i2c-0".to_string(),
            led_count: 10,
            zones: Vec::new(),
            active_mode: 0,
            direct_mode_index: None,
            has_direct_mode: false,
            usb_vid_pid: None,
            remote_sdk: false,
            link: OpenRgbLink::default(),
        };
        let mut metas = vec![mk(0, "I2C: 0x58"), mk(1, "I2C: 0x58"), mk(2, "I2C: 0x5A")];
        disambiguate_controller_location_keys(&mut metas);
        let keys: std::collections::HashSet<&str> =
            metas.iter().map(|m| m.location_key.as_str()).collect();
        assert_eq!(keys.len(), 3, "duplicate controllers must get unique keys: {metas:?}");
    }

    #[test]
    fn build_skip_mask_with_dismissed_skips_dismissed_and_name_matched_native_hid_controllers() {
        let mk_meta =
            |idx: u32, name: &str, slug: &str, loc: &str, loc_key: &str| OpenRgbControllerMeta {
                index: idx,
                device_type: 0,
                name: name.to_string(),
                slug: slug.to_string(),
                vendor: String::new(),
                description: String::new(),
                version: String::new(),
                serial: String::new(),
                location: loc.to_string(),
                location_key: loc_key.to_string(),
                led_count: 8,
                zones: Vec::new(),
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: None, // No VID/PID parsed -> relies on matches_native_hid name heuristic!
                remote_sdk: false,
                link: OpenRgbLink::default(),
            };

        let mut client = OpenRgbClient::new();
        client.controller_meta = vec![
            mk_meta(
                0,
                "ASUS Aura LED Controller",
                "asus-aura-led-controller",
                "HID: \\\\?\\hid#aura",
                "hid-0",
            ),
            mk_meta(
                1,
                "Corsair Vengeance RGB",
                "corsair-vengeance-rgb",
                "I2C: 0x58",
                "i2c-0",
            ),
            mk_meta(
                2,
                "Corsair Vengeance RGB",
                "corsair-vengeance-rgb",
                "I2C: 0x59",
                "i2c-1",
            ),
        ];

        let active = vec!["openrgb:corsair-vengeance-rgb:i2c-0/z0".to_string()];
        let dismissed = vec!["openrgb:corsair-vengeance-rgb:i2c-1/z0".to_string()];
        let mask = client.build_skip_mask_with_dismissed(
            &[(crate::devices::ASUS_VID, 0x19AF)],
            &active,
            &dismissed,
        );
        // Slot 0 skipped via matches_native_hid, slot 1 active (false), slot 2 dismissed (true).
        assert_eq!(mask, vec![true, false, true]);
    }
}
