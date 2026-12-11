//! OpenRGB SDK TCP client (discovery, controller metadata parsing, and UpdateLEDs streaming).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::config::ColorOrder;

const ORGB_MAGIC: &[u8; 4] = b"ORGB";
const PKT_REQUEST_CONTROLLER_COUNT: u32 = 0;
const PKT_REQUEST_CONTROLLER_DATA: u32 = 1;
const PKT_REQUEST_PROTOCOL_VERSION: u32 = 40;
const PKT_SET_CLIENT_NAME: u32 = 50;
const PKT_UPDATE_LEDS: u32 = 1050;
const PKT_SET_CUSTOM_MODE: u32 = 1100;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbControllerInfo {
    pub index: u32,
    pub name: String,
    pub led_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbStatus {
    pub connected: bool,
    pub controller_count: u32,
    pub message: String,
    pub controllers: Vec<OpenRgbControllerInfo>,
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
    match order {
        ColorOrder::Rgb => {
            for &[r, g, b] in colors {
                out.extend_from_slice(&[r, g, b, 0]);
            }
        }
        ColorOrder::Rbg => {
            for &[r, g, b] in colors {
                out.extend_from_slice(&[r, b, g, 0]);
            }
        }
        ColorOrder::Bgr => {
            for &[r, g, b] in colors {
                out.extend_from_slice(&[b, g, r, 0]);
            }
        }
        ColorOrder::Brg => {
            for &[r, g, b] in colors {
                out.extend_from_slice(&[b, r, g, 0]);
            }
        }
        ColorOrder::Gbr => {
            for &[r, g, b] in colors {
                out.extend_from_slice(&[g, b, r, 0]);
            }
        }
        ColorOrder::Grb => {
            for &[r, g, b] in colors {
                out.extend_from_slice(&[g, r, b, 0]);
            }
        }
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

pub fn encode_update_leds(colors: &[[u8; 3]], order: ColorOrder) -> Vec<u8> {
    let mut buf = Vec::with_capacity(6 + colors.len().min(u16::MAX as usize) * 4);
    encode_update_leds_into(colors, order, &mut buf);
    buf
}

pub struct OpenRgbClient {
    stream: Option<TcpStream>,
    protocol: u32,
    controllers: Vec<OpenRgbControllerInfo>,
    controller_slugs: Vec<String>,
    last_sent: Vec<Vec<[u8; 3]>>,
    last_send_at: Vec<Option<Instant>>,
    last_keepalive: Instant,
    payload_buf: Vec<u8>,
    pkt_buf: Vec<u8>,
    scratch_rgb: Vec<[u8; 3]>,
}

impl OpenRgbClient {
    pub fn new() -> Self {
        Self {
            stream: None,
            protocol: 3,
            controllers: Vec::new(),
            controller_slugs: Vec::new(),
            last_sent: Vec::new(),
            last_send_at: Vec::new(),
            last_keepalive: Instant::now(),
            payload_buf: Vec::with_capacity(2048),
            pkt_buf: Vec::with_capacity(4096),
            scratch_rgb: Vec::with_capacity(512),
        }
    }

    pub fn is_connected(&self) -> bool {
        self.stream.is_some()
    }

    pub fn controller_slugs(&self) -> &[String] {
        &self.controller_slugs
    }

    pub fn disconnect(&mut self) {
        self.stream = None;
        self.controllers.clear();
        self.controller_slugs.clear();
        self.last_sent.clear();
        self.last_send_at.clear();
    }

    pub fn ensure_connected(&mut self, host: &str, port: u16) -> OpenRgbStatus {
        if self.stream.is_some() && !self.controllers.is_empty() {
            return OpenRgbStatus {
                connected: true,
                controller_count: self.controllers.len() as u32,
                message: format!("Connected ({} controllers)", self.controllers.len()),
                controllers: self.controllers.clone(),
            };
        }
        self.disconnect();

        let addr_str = format!("{host}:{port}");
        let Ok(addr) = addr_str.parse::<SocketAddr>() else {
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: format!("Invalid address {addr_str}"),
                controllers: Vec::new(),
            };
        };

        let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(220)) else {
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: format!("OpenRGB SDK offline at {addr_str}"),
                controllers: Vec::new(),
            };
        };

        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));

        // Negotiate protocol version (ask for 3 or 5; protocol 0 servers may not answer).
        let ver_req = encode_packet(0, PKT_REQUEST_PROTOCOL_VERSION, &3u32.to_le_bytes());
        let mut protocol = 0u32;
        if stream.write_all(&ver_req).is_ok()
            && let Some((_, pkt_type, body)) = read_packet(&mut stream)
            && pkt_type == PKT_REQUEST_PROTOCOL_VERSION
            && body.len() >= 4
        {
            protocol = u32::from_le_bytes([body[0], body[1], body[2], body[3]]).min(3);
        }

        let _ = stream.write_all(&encode_packet(0, PKT_SET_CLIENT_NAME, b"Airglow\0"));
        if stream
            .write_all(&encode_packet(0, PKT_REQUEST_CONTROLLER_COUNT, &[]))
            .is_err()
        {
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: "OpenRGB handshake failed".to_string(),
                controllers: Vec::new(),
            };
        }

        let Some((_, PKT_REQUEST_CONTROLLER_COUNT, body)) = read_packet(&mut stream) else {
            self.disconnect();
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: "OpenRGB controller count read failed".to_string(),
                controllers: Vec::new(),
            };
        };
        if body.len() < 4 {
            self.disconnect();
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: "OpenRGB invalid controller count packet".to_string(),
                controllers: Vec::new(),
            };
        }
        let count = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
        if count == 0 {
            self.disconnect();
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: "OpenRGB SDK online (0 controllers)".to_string(),
                controllers: Vec::new(),
            };
        }

        let mut controllers = Vec::new();
        for idx in 0..count.min(32) {
            let req_body = protocol.to_le_bytes();
            if stream
                .write_all(&encode_packet(idx, PKT_REQUEST_CONTROLLER_DATA, &req_body))
                .is_err()
            {
                break;
            }
            if let Some((_, PKT_REQUEST_CONTROLLER_DATA, body)) = read_packet(&mut stream) {
                let name = parse_controller_name(&body)
                    .unwrap_or_else(|| format!("Controller {}", idx + 1));
                let _ = stream.write_all(&encode_packet(idx, PKT_SET_CUSTOM_MODE, &[]));
                controllers.push(OpenRgbControllerInfo {
                    index: idx,
                    name,
                    led_count: 0,
                });
            }
        }

        if controllers.is_empty() {
            self.disconnect();
            return OpenRgbStatus {
                connected: false,
                controller_count: 0,
                message: "OpenRGB controller enumeration failed".to_string(),
                controllers: Vec::new(),
            };
        }

        let loaded_count = controllers.len() as u32;
        self.protocol = protocol;
        self.controller_slugs = controllers.iter().map(|c| slugify(&c.name)).collect();
        self.controllers = controllers.clone();
        self.last_sent = vec![Vec::new(); controllers.len()];
        self.last_send_at = vec![None; controllers.len()];
        self.stream = Some(stream);

        OpenRgbStatus {
            connected: true,
            controller_count: loaded_count,
            message: format!("Connected ({loaded_count} controllers)"),
            controllers,
        }
    }

    fn sync_controller_slugs(&mut self) {
        if self.controller_slugs.len() != self.controllers.len() {
            self.controller_slugs = self.controllers.iter().map(|c| slugify(&c.name)).collect();
        }
    }

    /// Zero-allocation, single-syscall batched frame push using pre-resolved
    /// `(controller_slot, zone_indices)` routes directly from `ZoneFrame` slices.
    pub fn push_routed_frames(
        &mut self,
        routes: &[(usize, Vec<usize>)],
        frames: &[crate::engine::ZoneFrame],
    ) {
        if self.stream.is_none() || self.controllers.is_empty() || routes.is_empty() {
            return;
        }
        let now = Instant::now();
        let force = now.duration_since(self.last_keepalive) >= Duration::from_secs(5);
        self.pkt_buf.clear();

        for (ctrl_slot, zone_indices) in routes {
            let Some(ctrl) = self.controllers.get(*ctrl_slot) else {
                continue;
            };
            self.scratch_rgb.clear();
            for &zi in zone_indices {
                if let Some(frame) = frames.get(zi) {
                    self.scratch_rgb.extend_from_slice(&frame.colors);
                }
            }
            if self.scratch_rgb.is_empty()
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
        }

        let mut any_failed = false;
        if !self.pkt_buf.is_empty()
            && let Some(stream) = self.stream.as_mut()
            && stream.write_all(&self.pkt_buf).is_err()
        {
            any_failed = true;
        }
        if force {
            self.last_keepalive = now;
        }
        if any_failed {
            self.disconnect();
        }
    }

    /// Sends every controller only the LEDs of its own zones. `by_slug` is keyed by the
    /// controller-name slug used in zone ids (`gigabyte-geforce-rtx-5080-gaming-oc`);
    /// controllers without zones are left alone.
    pub fn push_controller_colors(&mut self, by_slug: &HashMap<String, Vec<[u8; 3]>>) {
        if self.stream.is_none() || self.controllers.is_empty() || by_slug.is_empty() {
            return;
        }
        self.sync_controller_slugs();
        let now = Instant::now();
        let force = now.duration_since(self.last_keepalive) >= Duration::from_secs(5);
        self.pkt_buf.clear();

        let mut dirty_slots = [usize::MAX; 32];
        let mut dirty_count = 0usize;
        for (i, (ctrl, slug)) in self
            .controllers
            .iter()
            .zip(self.controller_slugs.iter())
            .enumerate()
        {
            let Some(colors) = by_slug.get(slug.as_str()) else {
                continue;
            };
            if colors.is_empty()
                || !should_send(
                    self.last_sent.get(i).map(Vec::as_slice),
                    self.last_send_at.get(i).copied().flatten(),
                    colors,
                    now,
                    force,
                )
            {
                continue;
            }
            append_update_leds_packet(ctrl.index, colors, ColorOrder::Rgb, &mut self.pkt_buf);
            if dirty_count < dirty_slots.len() {
                dirty_slots[dirty_count] = i;
                dirty_count += 1;
            }
        }

        let mut any_failed = false;
        if !self.pkt_buf.is_empty()
            && let Some(stream) = self.stream.as_mut()
        {
            if stream.write_all(&self.pkt_buf).is_err() {
                any_failed = true;
            } else {
                for &i in &dirty_slots[..dirty_count] {
                    if let Some(slug) = self.controller_slugs.get(i)
                        && let Some(colors) = by_slug.get(slug.as_str())
                        && let Some(slot) = self.last_sent.get_mut(i)
                    {
                        slot.clear();
                        slot.extend_from_slice(colors);
                    }
                    if let Some(at) = self.last_send_at.get_mut(i) {
                        *at = Some(now);
                    }
                }
            }
        }
        if force {
            self.last_keepalive = now;
        }
        if any_failed {
            self.disconnect();
        }
    }

    pub fn push_colors(&mut self, colors: &[[u8; 3]], order: ColorOrder) {
        if self.stream.is_none() || self.controllers.is_empty() || colors.is_empty() {
            return;
        }
        let now = Instant::now();
        let force = now.duration_since(self.last_keepalive) >= Duration::from_secs(5);
        let mut dirty_slots = [usize::MAX; 32];
        let mut dirty_count = 0usize;
        for i in 0..self.controllers.len().min(dirty_slots.len()) {
            if should_send(
                self.last_sent.get(i).map(Vec::as_slice),
                self.last_send_at.get(i).copied().flatten(),
                colors,
                now,
                force,
            ) {
                dirty_slots[dirty_count] = i;
                dirty_count += 1;
            }
        }
        if dirty_count == 0 {
            return;
        }

        // Encode UpdateLEDs body once per frame outside the controller loop into reusable scratch,
        // then batch all dirty controllers' framed packets into one TCP write_all syscall.
        encode_update_leds_into(colors, order, &mut self.payload_buf);
        self.pkt_buf.clear();
        for &i in &dirty_slots[..dirty_count] {
            let ctrl_index = self.controllers[i].index;
            append_packet_frame(ctrl_index, PKT_UPDATE_LEDS, &self.payload_buf, &mut self.pkt_buf);
        }

        let mut any_failed = false;
        if !self.pkt_buf.is_empty()
            && let Some(stream) = self.stream.as_mut()
        {
            if stream.write_all(&self.pkt_buf).is_err() {
                any_failed = true;
            } else {
                for &i in &dirty_slots[..dirty_count] {
                    if let Some(slot) = self.last_sent.get_mut(i) {
                        slot.clear();
                        slot.extend_from_slice(colors);
                    }
                    if let Some(at) = self.last_send_at.get_mut(i) {
                        *at = Some(now);
                    }
                }
            }
        }
        if force {
            self.last_keepalive = now;
        }
        if any_failed {
            self.disconnect();
        }
    }
}

impl Default for OpenRgbClient {
    fn default() -> Self {
        Self::new()
    }
}

fn read_packet(stream: &mut TcpStream) -> Option<(u32, u32, Vec<u8>)> {
    let mut hdr = [0u8; 16];
    stream.read_exact(&mut hdr).ok()?;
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
    if len > 0 {
        stream.read_exact(&mut body).ok()?;
    }
    Some((dev_idx, pkt_type, body))
}

fn parse_controller_name(data: &[u8]) -> Option<String> {
    // Layout: u32 data_size, i32 type, u16 name_len, [u8; name_len]
    if data.len() < 10 {
        return None;
    }
    let name_len = u16::from_le_bytes([data[8], data[9]]) as usize;
    let end = 10usize.checked_add(name_len)?;
    if end > data.len() {
        return None;
    }
    let raw = &data[10..end];
    let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
    let s = String::from_utf8_lossy(trimmed).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

pub fn probe_server(host: &str, port: u16) -> OpenRgbStatus {
    let mut client = OpenRgbClient::new();
    client.ensure_connected(host, port)
}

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
    fn ensure_connected_disconnects_on_failed_count_read_or_zero_controllers_and_recovers() {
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
        assert!(!st2.connected);
        assert!(!client.is_connected());
        assert_eq!(st2.controller_count, 0);

        let st3 = client.ensure_connected("127.0.0.1", addr.port());
        assert!(!st3.connected);
        assert!(!client.is_connected());
        assert!(st3.controllers.is_empty());

        let st4 = client.ensure_connected("127.0.0.1", addr.port());
        assert!(st4.connected);
        assert!(client.is_connected());
        assert_eq!(st4.controller_count, 1);
        assert_eq!(st4.controllers.len(), 1);
        assert_eq!(st4.controllers[0].name, "RTX 5080");

        client.disconnect();
        server.join().expect("mock server thread");
    }
}
