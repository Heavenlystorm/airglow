//! Sensor polling via LibreHardwareMonitor, native system statistics, and Linux hwmon.

use serde::de::{self, DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use sysinfo::Networks;
#[cfg(not(windows))]
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, get_current_pid};

use crate::config::TempUnit;

#[cfg(any(target_os = "linux", test))]
mod linux_hwmon;
pub mod kraken;

mod arc_str_serde {
    use serde::{Deserializer, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer>(val: &Arc<str>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(val)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Arc<str>, D::Error> {
        struct ArcStrVisitor;
        impl<'de> serde::de::Visitor<'de> for ArcStrVisitor {
            type Value = Arc<str>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a string")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(Arc::from(v))
            }
        }
        deserializer.deserialize_str(ArcStrVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorReading {
    pub id: String,
    pub name: String,
    #[serde(with = "arc_str_serde")]
    pub hardware: Arc<str>,
    pub hw_kind: Cow<'static, str>,
    pub sensor_type: Cow<'static, str>,
    pub unit: Cow<'static, str>,
    pub value: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LhmFanReading {
    pub id: String,
    pub name: String,
    pub hardware: String,
    pub fan_id: Option<String>,
    pub rpm: Option<u16>,
    pub duty: Option<f32>,
    pub is_pump: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorSnapshot {
    pub online: bool,
    pub lhm_connected: bool,
    /// Present only on samples from the local Linux sensor reader.
    pub native: Option<NativeSensorStatus>,
    /// Missing peers from the current LibreHardwareMonitor endpoint.
    pub lhm_thermal: ThermalStatus,
    pub is_cached_fallback: bool,
    pub recovered_from_miss: bool,
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub gpu_hotspot: Option<f32>,
    pub liquid_temp: Option<f32>,
    pub ssd_temp: Option<f32>,
    pub cpu_load: f32,
    pub gpu_load: f32,
    pub ram_load: f32,
    pub ram_used_gb: Option<f32>,
    pub ram_total_gb: Option<f32>,
    pub net_down_bps: Option<f32>,
    pub net_up_bps: Option<f32>,
    pub cpu_power_w: Option<f32>,
    pub gpu_power_w: Option<f32>,
    pub total_power_w: Option<f32>,
    pub cpu_name: String,
    pub gpu_name: String,
    pub lhm_fan_channels: Vec<LhmFanReading>,
    pub readings: Vec<SensorReading>,
    pub app_cpu_pct: f32,
    pub app_mem_mb: f32,
}

/// A cooler peer must not clear an alarm for a sensor that just went missing.
/// The remaining live readings are still available for display.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NativeSensorStatus {
    pub cpu_missing: bool,
    /// A lower-ranked socket input reached the emergency limit. The CPU
    /// summary includes the hottest reading selected per socket.
    pub cpu_peer_hot: bool,
    pub gpu_missing: bool,
    pub hotspot_missing: bool,
    pub liquid_missing: bool,
    pub gpu_load_available: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ThermalStatus {
    pub cpu_missing: bool,
    pub cpu_peer_hot: bool,
    pub gpu_missing: bool,
    pub hotspot_missing: bool,
    pub liquid_missing: bool,
}

#[derive(Default)]
struct LhmThermalHistory {
    source: String,
    known: [HashSet<String>; 4],
    // A temporary substitute that trips the guard needs its own proof of
    // cooling, even if it is never promoted to a regularly expected sensor.
    hot: [HashSet<String>; 4],
    hot_overflow: [bool; 4],
}

impl LhmThermalHistory {
    /// Remember only stable LHM paths. Legacy display labels can change on
    /// every poll and a renamed sensor must never latch a permanent outage.
    fn observe(&mut self, source: &str, snap: &mut SensorSnapshot) {
        const MAX_PEERS: usize = 64;
        if self.source != source {
            *self = Self { source: source.to_owned(), ..Self::default() };
        }
        // A cooler fallback on the same socket cannot prove that a missing
        // package sensor has cooled. Conversely, a still-valid reading can
        // recover even if another sensor now wins the display ranking.
        let mut present: [HashMap<String, bool>; 4] = Default::default();
        for r in &snap.readings {
            if let Some((role, _)) = lhm_thermal_rank(r)
                && lhm_device_path(&r.id).is_some()
            {
                // Conflicting duplicate paths cannot supply proof of cooling.
                *present[role as usize].entry(r.id.to_ascii_lowercase()).or_default() |=
                    r.value >= role.safety_limit();
            }
        }
        let mut missing: [bool; 4] = std::array::from_fn(|i| {
            self.known[i].iter().any(|id| !present[i].contains_key(id))
        });
        let mut visible_hot: [HashSet<String>; 4] = Default::default();
        for (role, r, preferred) in lhm_temperatures(&snap.readings) {
            if lhm_device_path(&r.id).is_none() {
                continue;
            }
            let i = role as usize;
            // A live fallback can retire when the discrete GPU wakes. Its
            // alarm remains independent until this exact sensor reads cool.
            if !preferred {
                self.known[i].remove(&r.id.to_ascii_lowercase());
            } else if !missing[i] && self.known[i].len() < MAX_PEERS {
                self.known[i].insert(r.id.to_ascii_lowercase());
            }
            if r.value >= role.safety_limit() {
                visible_hot[i].insert(r.id.to_ascii_lowercase());
            }
        }
        for (i, active) in visible_hot.into_iter().enumerate() {
            // A valid cool sample clears its own trip regardless of ranking.
            // A currently selected hot path will trip again below. Anything
            // left is absent or still hot behind a cooler preferred reading.
            let hot = &mut self.hot[i];
            hot.retain(|id| !active.contains(id) && present[i].get(id) != Some(&false));
            let remaining = MAX_PEERS - hot.len();
            // Bound remote history without silently forgetting an unverified trip.
            self.hot_overflow[i] |= active.len() > remaining;
            missing[i] |= !hot.is_empty() || self.hot_overflow[i];
            hot.extend(active.into_iter().take(remaining));
        }
        let [cpu_missing, gpu_missing, hotspot_missing, liquid_missing] = missing;
        snap.lhm_thermal = ThermalStatus {
            cpu_missing,
            gpu_missing,
            hotspot_missing,
            liquid_missing,
            ..ThermalStatus::default()
        };
    }
}

impl SensorSnapshot {
    pub fn has_native_sensors(&self) -> bool {
        self.native.is_some() && self.online && !self.lhm_connected && !self.is_cached_fallback
    }

    /// Real, uncached sensor data. Check the requested component separately.
    pub fn has_live_sensors(&self) -> bool {
        (self.lhm_connected && !self.is_cached_fallback) || self.has_native_sensors()
    }

    pub fn is_simulated(&self) -> bool {
        self.online && !self.lhm_connected && self.native.is_none() && !self.is_cached_fallback
    }

    pub fn native_core_missing(&self) -> bool {
        self.native.is_some_and(|s| s.cpu_missing || s.gpu_missing)
    }

    pub fn native_thermal_incomplete(&self) -> bool {
        self.native_core_missing()
            || self.native.is_some_and(|s| s.hotspot_missing || s.liquid_missing)
    }

    pub fn thermal_status(&self) -> ThermalStatus {
        match self.native {
            Some(status) => ThermalStatus {
                cpu_missing: status.cpu_missing,
                cpu_peer_hot: status.cpu_peer_hot,
                gpu_missing: status.gpu_missing,
                hotspot_missing: status.hotspot_missing,
                liquid_missing: status.liquid_missing,
            },
            None => self.lhm_thermal,
        }
    }

    pub fn thermal_incomplete(&self) -> bool {
        let s = self.thermal_status();
        s.cpu_missing || s.gpu_missing || s.hotspot_missing || s.liquid_missing
    }

    /// The kernel does not expose a utilization counter on every GPU.
    /// Leave legacy LHM and demo display behavior intact.
    pub fn gpu_load_reading(&self) -> Option<f32> {
        if let Some(native) = self.native
            && (!self.has_native_sensors() || !native.gpu_load_available)
        {
            return None;
        }
        Some(self.gpu_load)
    }
}

impl Default for SensorSnapshot {
    fn default() -> Self {
        Self {
            online: false,
            lhm_connected: false,
            native: None,
            is_cached_fallback: false,
            lhm_thermal: ThermalStatus::default(),
            recovered_from_miss: false,
            cpu_temp: None,
            gpu_temp: None,
            gpu_hotspot: None,
            liquid_temp: None,
            ssd_temp: None,
            cpu_load: 0.0,
            gpu_load: 0.0,
            ram_load: 0.0,
            ram_used_gb: None,
            ram_total_gb: None,
            net_down_bps: None,
            net_up_bps: None,
            cpu_power_w: None,
            gpu_power_w: None,
            total_power_w: None,
            cpu_name: "Processor".to_string(),
            gpu_name: "Graphics".to_string(),
            lhm_fan_channels: Vec::new(),
            readings: Vec::new(),
            app_cpu_pct: 0.0,
            app_mem_mb: 0.0,
        }
    }
}

pub fn format_temp(temp_c: Option<f32>, unit: TempUnit) -> String {
    match temp_c {
        Some(v) => unit.format_temp(v),
        None => "—".to_string(),
    }
}

pub fn format_throughput(bps: Option<f32>) -> String {
    let Some(v) = bps else {
        return "—".to_string();
    };
    const GB: f32 = 1024.0 * 1024.0 * 1024.0;
    const MB: f32 = 1024.0 * 1024.0;
    const KB: f32 = 1024.0;
    if v >= GB {
        format!("{:.1} GB/s", v / GB)
    } else if v >= MB {
        format!("{:.1} MB/s", v / MB)
    } else if v >= KB {
        format!("{:.1} KB/s", v / KB)
    } else {
        format!("{:.0} B/s", v.max(0.0))
    }
}

const LHM_MAX_HEADER_BYTES: usize = 16 * 1024;
pub(crate) const LHM_MAX_BODY_BYTES: usize = 8 * 1024 * 1024;
/// Longest a single unframed LHM response may take to arrive in full. Per-read timeouts alone
/// let a peer that drips bytes hold the reader forever.
pub(crate) const LHM_READ_DEADLINE: std::time::Duration = std::time::Duration::from_secs(3);

/// `read_to_end` with a size cap and an overall deadline (both fail the read).
pub(crate) fn read_to_end_bounded(
    stream: &mut std::net::TcpStream,
    buf: &mut Vec<u8>,
    cap: usize,
    deadline: std::time::Instant,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Read};
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Err(Error::new(ErrorKind::TimedOut, "response took too long"));
        }
        let _ = stream.set_read_timeout(Some(left.max(std::time::Duration::from_millis(1))));
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if buf.len().saturating_add(n) > cap {
                    return Err(Error::new(ErrorKind::InvalidData, "response too large"));
                }
                buf.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

enum BodySlice {
    Raw(std::ops::Range<usize>),
    Chunked,
}

enum FetchOutcome<'a> {
    Ok(&'a [u8]),
    /// Skipped because an offline backoff window is still active (not a fresh miss).
    BackoffSkipped,
    /// A real probe failed (reason recorded in `self.last_error`).
    Err,
}

/// Persistent HTTP/1.1 keep-alive client for LibreHardwareMonitor (`http://127.0.0.1:8085/data.json`).
/// Reuses one loopback TCP socket across 2s polls (eliminating ephemeral `TIME_WAIT` churn),
/// caches the parsed address and request bytes, uses a single receive buffer for `Content-Length`
/// responses, enforces an overall 3 s read deadline, surfaces concise error diagnostics, and
/// applies backoff only after consecutive failures.
struct LhmKeepAliveClient {
    conn: Option<(SocketAddr, TcpStream)>,
    raw_buf: Vec<u8>,
    body_buf: Vec<u8>,
    io_buf: Vec<u8>,
    cached_url: String,
    cached_auth: Option<String>,
    cached_target: Option<Result<(SocketAddr, Vec<u8>), String>>,
    consecutive_failures: u8,
    next_retry_at: Option<Instant>,
    last_error: Option<String>,
}

impl LhmKeepAliveClient {
    fn new() -> Self {
        Self {
            conn: None,
            raw_buf: Vec::new(),
            body_buf: Vec::new(),
            io_buf: Vec::new(),
            cached_url: String::new(),
            cached_auth: None,
            cached_target: None,
            consecutive_failures: 0,
            next_retry_at: None,
            last_error: None,
        }
    }

    fn disconnect(&mut self) {
        self.conn = None;
    }

    fn reset_backoff(&mut self) {
        self.consecutive_failures = 0;
        self.next_retry_at = None;
    }

    fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    fn record_failure(&mut self, err: String) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.last_error = Some(err);
        // Allow up to 3 genuine consecutive probes before engaging offline backoff so two
        // transient hiccups never cascade into a synthetic 3rd miss via backoff skipping.
        let delay = match self.consecutive_failures {
            0..=2 => None,
            3 => Some(Duration::from_secs(3)),
            _ => Some(Duration::from_secs(5)),
        };
        self.next_retry_at = delay.map(|d| Instant::now() + d);
    }

    fn ensure_cached_request(
        &mut self,
        base_url: &str,
        auth_header: Option<&str>,
    ) -> Result<SocketAddr, String> {
        let url_changed = self.cached_url != base_url;
        let auth_changed = self.cached_auth.as_deref() != auth_header;
        let retry_failed_parse = self
            .cached_target
            .as_ref()
            .is_some_and(Result::is_err);
        if url_changed || auth_changed || self.cached_target.is_none() || retry_failed_parse {
            if url_changed || auth_changed {
                self.reset_backoff();
            }
            self.cached_url.clear();
            self.cached_url.push_str(base_url);
            self.cached_auth = auth_header.map(str::to_string);
            self.cached_target = Some((|| {
                if let Some(auth) = auth_header
                    && auth.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
                {
                    return Err(
                        "Invalid LHM Authorization header (contains control characters)"
                            .to_string(),
                    );
                }
                let (addr, host, path) = parse_lhm_url(base_url)?;
                let mut req = Vec::with_capacity(128);
                req.extend_from_slice(b"GET ");
                req.extend_from_slice(path.as_bytes());
                req.extend_from_slice(b" HTTP/1.1\r\nHost: ");
                req.extend_from_slice(host.as_bytes());
                req.extend_from_slice(b"\r\nConnection: keep-alive\r\n");
                if let Some(auth) = auth_header.map(str::trim).filter(|a| !a.is_empty()) {
                    req.extend_from_slice(b"Authorization: ");
                    req.extend_from_slice(auth.as_bytes());
                    req.extend_from_slice(b"\r\n");
                }
                req.extend_from_slice(b"\r\n");
                Ok((addr, req))
            })());
        }
        match self.cached_target.as_ref() {
            Some(Ok((addr, _))) => Ok(*addr),
            Some(Err(e)) => Err(e.clone()),
            None => Err("Invalid LHM URL".to_string()),
        }
    }

    fn fetch_outcome<'a>(
        &'a mut self,
        base_url: &str,
        auth_header: Option<&str>,
    ) -> FetchOutcome<'a> {
        let addr = match self.ensure_cached_request(base_url, auth_header) {
            Ok(addr) => addr,
            Err(e) => {
                self.record_failure(e);
                return FetchOutcome::Err;
            }
        };

        if self
            .next_retry_at
            .is_some_and(|at| Instant::now() < at)
        {
            return FetchOutcome::BackoffSkipped;
        }

        // Try reusing an existing keep-alive socket first; if stale/reset, retry once on a fresh socket.
        let had_existing = self
            .conn
            .as_ref()
            .is_some_and(|(cached_addr, _)| *cached_addr == addr);
        if !had_existing {
            self.conn = None;
        }

        let max_attempts = if had_existing { 2 } else { 1 };
        let mut last_err = "LibreHardwareMonitor did not respond".to_string();
        for attempt in 0..max_attempts {
            if self.conn.is_none() {
                let stream = match TcpStream::connect_timeout(&addr, Duration::from_millis(500)) {
                    Ok(s) => s,
                    Err(e) => {
                        self.record_failure(classify_connect_error(&e));
                        return FetchOutcome::Err;
                    }
                };
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(LHM_READ_DEADLINE));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                self.conn = Some((addr, stream));
            }

            match self.exchange_once() {
                Ok(slice) => {
                    self.reset_backoff();
                    self.last_error = None;
                    return FetchOutcome::Ok(match slice {
                        BodySlice::Raw(range) => &self.raw_buf[range],
                        BodySlice::Chunked => &self.body_buf,
                    });
                }
                Err(e) => {
                    last_err = e;
                    self.disconnect();
                    if attempt + 1 >= max_attempts {
                        self.record_failure(last_err);
                        return FetchOutcome::Err;
                    }
                }
            }
        }
        self.record_failure(last_err);
        FetchOutcome::Err
    }

    #[cfg(test)]
    fn fetch_bytes<'a>(&'a mut self, base_url: &str, auth_header: Option<&str>) -> Option<&'a [u8]> {
        match self.fetch_outcome(base_url, auth_header) {
            FetchOutcome::Ok(bytes) => Some(bytes),
            FetchOutcome::BackoffSkipped | FetchOutcome::Err => None,
        }
    }

    fn exchange_once(&mut self) -> Result<BodySlice, String> {
        let (peer_addr, mut stream) = self
            .conn
            .take()
            .ok_or_else(|| "No active connection to LibreHardwareMonitor".to_string())?;
        let req_bytes = match self.cached_target.as_ref() {
            Some(Ok((_, req))) => req.as_slice(),
            _ => return Err("Invalid LHM URL".to_string()),
        };

        if let Err(e) = stream.write_all(req_bytes) {
            return Err(classify_io_error("writing to", &e));
        }

        let deadline = Instant::now() + LHM_READ_DEADLINE;
        if self.raw_buf.capacity() < 64 * 1024 {
            self.raw_buf.reserve(64 * 1024);
        }
        self.raw_buf.clear();
        if self.io_buf.is_empty() {
            self.io_buf.resize(32 * 1024, 0);
        }
        let mut scan_from = 0usize;
        let split = loop {
            if let Some(rel) = self.raw_buf[scan_from..]
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
            {
                break scan_from + rel;
            }
            scan_from = self.raw_buf.len().saturating_sub(3);
            if self.raw_buf.len() >= LHM_MAX_HEADER_BYTES {
                return Err("LibreHardwareMonitor sent an oversized HTTP header".to_string());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("Timed out waiting for LibreHardwareMonitor".to_string());
            }
            let _ = stream.set_read_timeout(Some(left.max(Duration::from_millis(1))));
            match stream.read(&mut self.io_buf) {
                Ok(0) => {
                    return Err("LibreHardwareMonitor closed the connection unexpectedly".to_string());
                }
                Ok(n) => self.raw_buf.extend_from_slice(&self.io_buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(classify_io_error("reading from", &e)),
            }
        };

        let head_str = std::str::from_utf8(&self.raw_buf[..split])
            .map_err(|_| "LibreHardwareMonitor sent malformed HTTP headers".to_string())?;
        let mut lines = head_str.lines();
        let status_line = lines.next().unwrap_or("");
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .unwrap_or(0);
        if status_code != 200 {
            return Err(classify_http_status(status_code));
        }

        let mut content_length: Option<usize> = None;
        let mut is_chunked = false;
        let mut server_close = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim();
                let val = v.trim();
                if key.eq_ignore_ascii_case("content-length") {
                    content_length = val.parse::<usize>().ok();
                } else if key.eq_ignore_ascii_case("transfer-encoding")
                    && contains_ascii_icase(val, "chunked")
                {
                    is_chunked = true;
                } else if key.eq_ignore_ascii_case("connection")
                    && contains_ascii_icase(val, "close")
                {
                    server_close = true;
                }
            }
        }

        let body_start = split + 4;
        let mut keep_socket = !server_close;

        let body_slice = if is_chunked {
            self.body_buf.clear();
            let mut cursor = body_start;
            loop {
                let mut line_scan = cursor;
                let line_end = loop {
                    if let Some(rel) = self.raw_buf[line_scan..]
                        .windows(2)
                        .position(|w| w == b"\r\n")
                    {
                        break line_scan + rel;
                    }
                    line_scan = self.raw_buf.len().saturating_sub(1).max(cursor);
                    if self.raw_buf.len() >= LHM_MAX_BODY_BYTES {
                        return Err("LibreHardwareMonitor response exceeded 8 MB limit".to_string());
                    }
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err("Timed out waiting for LibreHardwareMonitor".to_string());
                    }
                    let _ = stream.set_read_timeout(Some(left.max(Duration::from_millis(1))));
                    match stream.read(&mut self.io_buf) {
                        Ok(0) => {
                            return Err("LibreHardwareMonitor truncated chunked response".to_string());
                        }
                        Ok(n) => self.raw_buf.extend_from_slice(&self.io_buf[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(classify_io_error("reading from", &e)),
                    }
                };
                let size_str = std::str::from_utf8(&self.raw_buf[cursor..line_end])
                    .map_err(|_| "Malformed chunked response from LibreHardwareMonitor".to_string())?;
                let size_hex = size_str.split(';').next().unwrap_or("").trim();
                let chunk_len = usize::from_str_radix(size_hex, 16)
                    .map_err(|_| "Malformed chunk size from LibreHardwareMonitor".to_string())?;
                cursor = line_end + 2;
                if chunk_len == 0 {
                    // Consume optional HTTP/1.1 chunked trailer headers up to the final empty CRLF line.
                    loop {
                        let mut tr_scan = cursor;
                        let tr_end = loop {
                            if let Some(rel) = self.raw_buf[tr_scan..]
                                .windows(2)
                                .position(|w| w == b"\r\n")
                            {
                                break Some(tr_scan + rel);
                            }
                            tr_scan = self.raw_buf.len().saturating_sub(1).max(cursor);
                            if self.raw_buf.len().saturating_sub(cursor) >= LHM_MAX_HEADER_BYTES {
                                keep_socket = false;
                                break None;
                            }
                            let left = deadline.saturating_duration_since(Instant::now());
                            if left.is_zero() {
                                keep_socket = false;
                                break None;
                            }
                            let _ = stream.set_read_timeout(Some(left.max(Duration::from_millis(1))));
                            match stream.read(&mut self.io_buf) {
                                Ok(0) => {
                                    keep_socket = false;
                                    break None;
                                }
                                Ok(n) => self.raw_buf.extend_from_slice(&self.io_buf[..n]),
                                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                                Err(_) => {
                                    keep_socket = false;
                                    break None;
                                }
                            }
                        };
                        let Some(end_idx) = tr_end else {
                            break;
                        };
                        let line_len = end_idx - cursor;
                        cursor = end_idx + 2;
                        if line_len == 0 {
                            break;
                        }
                    }
                    break;
                }
                if self.body_buf.len().saturating_add(chunk_len) > LHM_MAX_BODY_BYTES {
                    return Err("LibreHardwareMonitor response exceeded 8 MB limit".to_string());
                }
                let needed = cursor
                    .checked_add(chunk_len)
                    .and_then(|v| v.checked_add(2))
                    .ok_or_else(|| "Malformed chunk length from LibreHardwareMonitor".to_string())?;
                while self.raw_buf.len() < needed {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err("Timed out waiting for LibreHardwareMonitor".to_string());
                    }
                    let _ = stream.set_read_timeout(Some(left.max(Duration::from_millis(1))));
                    match stream.read(&mut self.io_buf) {
                        Ok(0) => {
                            return Err("LibreHardwareMonitor truncated chunked response".to_string());
                        }
                        Ok(n) => self.raw_buf.extend_from_slice(&self.io_buf[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(classify_io_error("reading from", &e)),
                    }
                }
                self.body_buf
                    .extend_from_slice(&self.raw_buf[cursor..cursor + chunk_len]);
                cursor += chunk_len + 2;
            }
            if self.raw_buf.len() > cursor {
                keep_socket = false;
            }
            BodySlice::Chunked
        } else if let Some(cl) = content_length {
            if cl > LHM_MAX_BODY_BYTES {
                return Err("LibreHardwareMonitor response exceeded 8 MB limit".to_string());
            }
            let target_len = body_start
                .checked_add(cl)
                .ok_or_else(|| "Invalid Content-Length from LibreHardwareMonitor".to_string())?;
            if target_len > self.raw_buf.len() {
                self.raw_buf.reserve(target_len - self.raw_buf.len());
                while self.raw_buf.len() < target_len {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err("Timed out waiting for LibreHardwareMonitor".to_string());
                    }
                    let _ = stream.set_read_timeout(Some(left.max(Duration::from_millis(1))));
                    let want = (target_len - self.raw_buf.len()).min(self.io_buf.len());
                    match stream.read(&mut self.io_buf[..want]) {
                        Ok(0) => {
                            return Err("LibreHardwareMonitor closed connection mid-response".to_string());
                        }
                        Ok(n) => self.raw_buf.extend_from_slice(&self.io_buf[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(classify_io_error("reading from", &e)),
                    }
                }
            }
            if self.raw_buf.len() > target_len {
                keep_socket = false;
            }
            BodySlice::Raw(body_start..target_len)
        } else {
            // Unknown framing: read until EOF directly into `raw_buf` and do not reuse the socket.
            keep_socket = false;
            let cap = body_start.saturating_add(LHM_MAX_BODY_BYTES);
            read_to_end_bounded(&mut stream, &mut self.raw_buf, cap, deadline)
                .map_err(|e| classify_io_error("reading from", &e))?;
            BodySlice::Raw(body_start..self.raw_buf.len())
        };

        if keep_socket {
            let _ = stream.set_read_timeout(Some(LHM_READ_DEADLINE));
            self.conn = Some((peer_addr, stream));
        }
        Ok(body_slice)
    }
}

fn classify_connect_error(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::ConnectionRefused => {
            "Sensor backend offline — run Full install under Settings → Sensors and devices, or start LibreHardwareMonitor"
                .to_string()
        }
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            "Timed out connecting to LibreHardwareMonitor".to_string()
        }
        _ => format!("Could not connect to LibreHardwareMonitor ({e})"),
    }
}

fn classify_io_error(verb: &str, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => {
            "Timed out reading LibreHardwareMonitor".to_string()
        }
        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted => {
            "LibreHardwareMonitor reset the connection".to_string()
        }
        _ => format!("Error {verb} LibreHardwareMonitor ({e})"),
    }
}

fn classify_http_status(code: u16) -> String {
    match code {
        401 | 403 => {
            format!("Authentication required (HTTP {code}) — check lhm-auth.json")
        }
        400 => "HTTP 400 Bad Request — check LHM URL / Listener IP".to_string(),
        404 => "HTTP 404 Not Found — check LHM URL".to_string(),
        0 => "Malformed HTTP response from LibreHardwareMonitor".to_string(),
        _ => format!("LibreHardwareMonitor returned HTTP {code}"),
    }
}

/// Split the authority without resolving the address. Settings can validate drafts
/// with the same syntax as the worker without performing DNS on the UI thread.
fn split_lhm_host_port(host_port: &str) -> Result<(String, u16), String> {
    let host_port = host_port.trim();
    if host_port.is_empty() {
        return Err("LHM URL is missing a host".to_string());
    }
    if host_port.bytes().any(|b| b <= b' ' || b == 0x7F) {
        return Err("Invalid LHM URL host (contains whitespace or control characters)".to_string());
    }

    let (host_part, port_opt) = if let Some(rest) = host_port.strip_prefix('[') {
        let Some((ipv6, after)) = rest.split_once(']') else {
            return Err(format!("Invalid IPv6 host in LHM URL '{host_port}'"));
        };
        let port = if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else if after.is_empty() {
            None
        } else {
            return Err(format!("Invalid host in LHM URL '{host_port}'"));
        };
        (format!("[{ipv6}]"), port)
    } else if let Some((h, p)) = host_port.rsplit_once(':') {
        if h.contains(':') {
            // Bare IPv6 address without brackets
            (format!("[{host_port}]"), None)
        } else {
            (h.to_string(), Some(p))
        }
    } else {
        (host_port.to_string(), None)
    };

    let port = match port_opt {
        Some(p) => p
            .parse::<u16>()
            .map_err(|_| format!("Invalid port '{p}' in LHM URL"))?,
        None => 8085,
    };

    let lookup_host = if host_part.eq_ignore_ascii_case("localhost") {
        "127.0.0.1".to_string()
    } else {
        host_part
    };

    Ok((lookup_host, port))
}

pub(crate) fn resolve_lhm_host_port(host_port: &str) -> Result<(SocketAddr, String), String> {
    use std::net::ToSocketAddrs;

    let (lookup_host, port) = split_lhm_host_port(host_port)?;
    let addr_str = format!("{lookup_host}:{port}");
    let addr: SocketAddr = addr_str
        .parse()
        .or_else(|_| {
            let mut resolved = addr_str
                .to_socket_addrs()
                .map_err(|e| format!("Could not resolve LHM host '{addr_str}': {e}"))?;
            let mut first_v6: Option<SocketAddr> = None;
            for a in &mut resolved {
                if a.is_ipv4() {
                    return Ok(a);
                }
                if first_v6.is_none() {
                    first_v6 = Some(a);
                }
            }
            first_v6.ok_or_else(|| format!("Could not resolve LHM host '{addr_str}'"))
        })?;

    Ok((addr, host_port.trim().to_string()))
}

/// Strips `?`/`#` query or fragment components, rejects embedded whitespace/control characters,
/// and strips a trailing `/data.json` (or `data.json`) path segment so pasting the full JSON URL
/// into Settings still resolves cleanly for both `GET /data.json` and `POST /Sensor`.
pub(crate) fn normalize_lhm_base_path(raw_path: &str) -> Result<String, String> {
    let without_qf = raw_path
        .split_once(['?', '#'])
        .map_or(raw_path, |(path, _)| path);
    if without_qf.bytes().any(|b| b <= b' ' || b == 0x7F) {
        return Err("Invalid LHM URL path (contains whitespace or control characters)".to_string());
    }
    let trimmed = without_qf.trim_matches('/');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("data.json") {
        return Ok(String::new());
    }
    const SUFFIX: &str = "/data.json";
    if let Some(split_at) = trimmed.len().checked_sub(SUFFIX.len())
        && trimmed
            .get(split_at..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(SUFFIX))
    {
        let prefix = trimmed[..split_at].trim_matches('/');
        return Ok(if prefix.is_empty() {
            String::new()
        } else {
            format!("/{prefix}")
        });
    }
    Ok(format!("/{trimmed}"))
}

fn split_lhm_url(base_url: &str) -> Result<(&str, String), String> {
    let trimmed = base_url.trim();
    if trimmed.bytes().any(|b| b < b' ' || b == 0x7F) {
        return Err("Invalid LHM URL (contains control characters)".to_string());
    }
    let Some(after_scheme) = trimmed
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .map(|_| &trimmed[7..])
    else {
        return Err("Invalid LHM URL (must start with http://)".to_string());
    };
    let without_qf = after_scheme
        .split_once(['?', '#'])
        .map_or(after_scheme, |(before, _)| before)
        .trim_end_matches('/');
    let (host_port, base_path) = match without_qf.split_once('/') {
        Some((hp, p)) => (hp, normalize_lhm_base_path(p)?),
        None => (without_qf, String::new()),
    };
    Ok((host_port, base_path))
}

/// Local telemetry may describe hardware on this machine. Never relabel a
/// remote feed as a local device or perform a DNS query to classify it.
pub(crate) fn lhm_is_local(url:&str) -> bool {
    let Ok((authority,_)) = split_lhm_url(url) else { return false; };
    let Ok((host,port)) = split_lhm_host_port(authority) else { return false; };
    port != 0 && format!("{host}:{port}").parse::<SocketAddr>().is_ok_and(|addr| addr.ip().is_loopback())
}

#[cfg(test)]
#[test]
fn local_telemetry_rejects_names_credentials_and_external_addresses_without_dns() {
    for address in ["http://localhost:8085","http://127.0.0.1/test/","http://[::1]:8085"] {
        assert!(lhm_is_local(address),"{address}");
    }
    for address in ["http://remote","http://localhost.external","http://10.0.0.1:8085","http://host@localhost","http://127.0.0.1:0","http://[::2]","bad"] {
        assert!(!lhm_is_local(address),"{address}");
    }
}

/// Use the same host, port and path semantics as both the poller and the
/// controller. No DNS, credentials or plaintext addresses in the history.
pub(crate) fn fan_server_key(url: &str) -> Option<String> {
    let (authority, path) = split_lhm_url(url).ok()?;
    let (host, port) = split_lhm_host_port(authority).ok()?;
    let endpoint = format!("{}:{port}{path}", host.to_ascii_lowercase());
    Some(airglow_setup::payload::sha256_bytes(endpoint.as_bytes()))
}

/// Check a proposed address locally. This does not resolve a hostname or make a
/// request. Fixed messages avoid reflecting credentials or URL parameters.
pub fn validate_lhm_url_syntax(base_url: &str) -> Result<(), &'static str> {
    let (authority, _) = split_lhm_url(base_url)
        .map_err(|_| "Enter an HTTP address, such as http://127.0.0.1:8085, without spaces.")?;
    if authority.contains('@') {
        return Err("Keep credentials out of the address. Use lhm-auth.json for authentication.");
    }
    let (host, port) = split_lhm_host_port(authority)
        .map_err(|_| "Enter a server name or IP address and an optional port from 1 to 65535.")?;
    if port == 0 {
        return Err("Use a port from 1 to 65535.");
    }
    if host.is_empty()
        || host.contains('\\')
        || (host.contains(['[', ']']) && format!("{host}:{port}").parse::<SocketAddr>().is_err())
    {
        return Err("Enter a server name or IP address. Use [::1]:8085 for IPv6 with a port.");
    }
    Ok(())
}

fn parse_lhm_url(base_url: &str) -> Result<(SocketAddr, String, String), String> {
    let (host_port, base_path) = split_lhm_url(base_url)?;
    let (addr, host_header) = resolve_lhm_host_port(host_port)?;
    let path = format!("{base_path}/data.json");
    Ok((addr, host_header, path))
}

#[cfg(windows)]
mod win_telemetry {
    use std::ffi::c_void;
    use std::time::Instant;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        #[inline]
        fn as_u64(self) -> u64 {
            ((self.high as u64) << 32) | (self.low as u64)
        }
    }

    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(
            lp_idle_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(
            h_process: *mut c_void,
            lp_creation_time: *mut FileTime,
            lp_exit_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            ppsmem_counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    type HKey = isize;
    const HKEY_LOCAL_MACHINE: HKey = 0x80000002u32 as i32 as isize;
    const KEY_READ: u32 = 0x20019;
    const ERROR_SUCCESS: i32 = 0;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            h_key: HKey,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut HKey,
        ) -> i32;
        fn RegQueryValueExW(
            h_key: HKey,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        fn RegCloseKey(h_key: HKey) -> i32;
    }

    pub struct WinSysSampler {
        prev_sys_idle: u64,
        prev_sys_kernel: u64,
        prev_sys_user: u64,
        has_sys_baseline: bool,
        prev_proc_time: u64,
        prev_proc_wall: Instant,
        has_proc_baseline: bool,
        logical_cpus: f64,
    }

    impl WinSysSampler {
        pub fn new() -> Self {
            let logical_cpus = std::thread::available_parallelism()
                .map(|n| n.get().max(1) as f64)
                .unwrap_or(1.0);
            let mut sampler = Self {
                prev_sys_idle: 0,
                prev_sys_kernel: 0,
                prev_sys_user: 0,
                has_sys_baseline: false,
                prev_proc_time: 0,
                prev_proc_wall: Instant::now(),
                has_proc_baseline: false,
                logical_cpus,
            };
            let _ = sampler.sample_cpu_load();
            let _ = sampler.sample_self_process();
            sampler
        }

        /// Direct Win32 `GetSystemTimes` global CPU usage (~200 ns, zero PDH init/counters).
        pub fn sample_cpu_load(&mut self) -> f32 {
            let (mut idle, mut kernel, mut user) =
                (FileTime::default(), FileTime::default(), FileTime::default());
            if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
                return 0.0;
            }
            let (i, k, u) = (idle.as_u64(), kernel.as_u64(), user.as_u64());
            let pct = if self.has_sys_baseline {
                let di = i.saturating_sub(self.prev_sys_idle);
                let dk = k.saturating_sub(self.prev_sys_kernel);
                let du = u.saturating_sub(self.prev_sys_user);
                // `kernel` includes `idle` time on Windows.
                let total = dk.saturating_add(du);
                if total > 0 {
                    let busy = total.saturating_sub(di);
                    ((busy as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32
                } else {
                    0.0
                }
            } else {
                0.0
            };
            self.prev_sys_idle = i;
            self.prev_sys_kernel = k;
            self.prev_sys_user = u;
            self.has_sys_baseline = true;
            pct
        }

        /// Direct Win32 `GlobalMemoryStatusEx` returning `(total_bytes, used_bytes)`.
        pub fn sample_memory(&self) -> (u64, u64) {
            let mut ms = MemoryStatusEx {
                dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
                dw_memory_load: 0,
                ull_total_phys: 0,
                ull_avail_phys: 0,
                ull_total_page_file: 0,
                ull_avail_page_file: 0,
                ull_total_virtual: 0,
                ull_avail_virtual: 0,
                ull_avail_extended_virtual: 0,
            };
            if unsafe { GlobalMemoryStatusEx(&mut ms) } == 0 {
                return (0, 0);
            }
            (ms.ull_total_phys, ms.ull_total_phys.saturating_sub(ms.ull_avail_phys))
        }

        /// Direct Win32 `GetCurrentProcess` + `GetProcessTimes` + `K32GetProcessMemoryInfo`
        /// (<2 µs, zero Toolhelp32 snapshot, zero OS process enumeration).
        pub fn sample_self_process(&mut self) -> (f32, f32) {
            let handle = unsafe { GetCurrentProcess() };
            let mut creation = FileTime::default();
            let mut exit = FileTime::default();
            let mut kernel = FileTime::default();
            let mut user = FileTime::default();
            let now = Instant::now();
            let cpu = if unsafe {
                GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
            } != 0
            {
                let cur = kernel.as_u64().saturating_add(user.as_u64());
                let pct = if self.has_proc_baseline {
                    let dt_100ns = now.duration_since(self.prev_proc_wall).as_secs_f64() * 1e7;
                    let dproc = cur.saturating_sub(self.prev_proc_time) as f64;
                    if dt_100ns > 1.0 {
                        ((dproc / (dt_100ns * self.logical_cpus)) * 100.0).clamp(0.0, 100.0) as f32
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };
                self.prev_proc_time = cur;
                self.prev_proc_wall = now;
                self.has_proc_baseline = true;
                pct
            } else {
                0.0
            };

            let mut pmc = ProcessMemoryCounters {
                cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
                ..ProcessMemoryCounters::default()
            };
            let mem_mb = if unsafe {
                K32GetProcessMemoryInfo(
                    handle,
                    &mut pmc,
                    std::mem::size_of::<ProcessMemoryCounters>() as u32,
                )
            } != 0
            {
                pmc.working_set_size as f32 / (1024.0 * 1024.0)
            } else {
                0.0
            };
            (cpu, mem_mb)
        }
    }

    pub fn read_cpu_brand_name() -> Option<String> {
        let subkey: Vec<u16> = r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let value_name: Vec<u16> = "ProcessorNameString"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut hkey: HKey = 0;
        let rc = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey.as_ptr(),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let mut reg_type = 0u32;
        let mut size_bytes = 0u32;
        let rc_len = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut size_bytes,
            )
        };
        if rc_len != ERROR_SUCCESS || size_bytes < 2 {
            unsafe { RegCloseKey(hkey) };
            return None;
        }
        let mut buf = vec![0u16; (size_bytes as usize).div_ceil(2)];
        let rc_val = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                buf.as_mut_ptr() as *mut u8,
                &mut size_bytes,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc_val != ERROR_SUCCESS {
            return None;
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        let brand = String::from_utf16_lossy(&buf).trim().to_string();
        (!brand.is_empty()).then_some(brand)
    }
}

pub struct SensorPoller {
    #[cfg(any(target_os = "linux", test))]
    native: Option<linux_hwmon::Sampler>,
    #[cfg(windows)]
    win_sys: win_telemetry::WinSysSampler,
    #[cfg(not(windows))]
    sys: System,
    #[cfg(not(windows))]
    current_pid: Option<Pid>,
    networks: Option<Networks>,
    last_net_poll: Instant,
    cached_cpu_name: Option<String>,
    ever_connected_lhm: bool,
    missed_lhm_polls: u8,
    last_lhm_snap: Option<Arc<SensorSnapshot>>,
    lhm_thermal: LhmThermalHistory,
    lhm_client: LhmKeepAliveClient,
}

impl SensorPoller {
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            Self {
                #[cfg(test)]
                native: None,
                win_sys: win_telemetry::WinSysSampler::new(),
                networks: None,
                last_net_poll: Instant::now(),
                cached_cpu_name: None,
                ever_connected_lhm: false,
                missed_lhm_polls: 0,
                last_lhm_snap: None,
                lhm_thermal: LhmThermalHistory::default(),
                lhm_client: LhmKeepAliveClient::new(),
            }
        }
        #[cfg(not(windows))]
        {
            let mut sys = System::new();
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            let current_pid = get_current_pid().ok();
            if let Some(pid) = current_pid {
                sys.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[pid]),
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );
            }
            let cached_cpu_name = sys
                .cpus()
                .first()
                .map(|c| c.brand().trim().to_string())
                .filter(|s| !s.is_empty());
            Self {
                #[cfg(any(target_os = "linux", test))]
                native: None,
                sys,
                current_pid,
                networks: None,
                last_net_poll: Instant::now(),
                cached_cpu_name,
                ever_connected_lhm: false,
                missed_lhm_polls: 0,
                last_lhm_snap: None,
                lhm_thermal: LhmThermalHistory::default(),
                lhm_client: LhmKeepAliveClient::new(),
            }
        }
    }

    /// The hardware worker opts in explicitly. A preview or a standalone poller
    /// must never start probing sysfs just because its LHM address is empty.
    pub fn enable_native_sensors(&mut self) {
        #[cfg(target_os = "linux")]
        self.native
            .get_or_insert_with(|| linux_hwmon::Sampler::new("/sys".into()));
    }

    /// Resets any unreachable-LHM reconnect backoff so the next `poll_arc` connects immediately.
    pub fn reset_lhm_backoff(&mut self) {
        self.lhm_client.reset_backoff();
    }

    /// Concise user-facing diagnostic for the latest failed LHM poll (`None` when connected or
    /// before any failed attempt).
    pub fn last_lhm_error(&self) -> Option<&str> {
        self.lhm_client.last_error()
    }

    fn cpu_name_fallback(&mut self) -> String {
        if let Some(ref name) = self.cached_cpu_name {
            return name.clone();
        }
        #[cfg(windows)]
        let resolved = win_telemetry::read_cpu_brand_name()
            .unwrap_or_else(|| "Processor".to_string());
        #[cfg(not(windows))]
        let resolved = self
            .sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Processor".to_string());
        self.cached_cpu_name = Some(resolved.clone());
        resolved
    }

    fn sample_self_process(&mut self) -> (f32, f32) {
        #[cfg(windows)]
        {
            self.win_sys.sample_self_process()
        }
        #[cfg(not(windows))]
        {
            let Some(pid) = self.current_pid else {
                return (0.0, 0.0);
            };
            self.sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[pid]),
                true,
                ProcessRefreshKind::nothing().with_cpu().with_memory(),
            );
            let logical_cpus = self.sys.cpus().len().max(1) as f32;
            if let Some(proc_info) = self.sys.process(pid) {
                let cpu = (proc_info.cpu_usage() / logical_cpus).clamp(0.0, 100.0);
                let mem_mb = proc_info.memory() as f32 / (1024.0 * 1024.0);
                (cpu, mem_mb)
            } else {
                (0.0, 0.0)
            }
        }
    }

    fn sample_cpu_and_memory(&mut self) -> (f32, f32, Option<f32>, Option<f32>) {
        #[cfg(windows)]
        let (cpu_load, total_mem, used_mem) = {
            let cpu = self.win_sys.sample_cpu_load();
            let (total, used) = self.win_sys.sample_memory();
            (cpu, total, used)
        };
        #[cfg(not(windows))]
        let (cpu_load, total_mem, used_mem) = {
            self.sys.refresh_cpu_usage();
            self.sys.refresh_memory();
            (
                self.sys.global_cpu_usage(),
                self.sys.total_memory(),
                self.sys.used_memory(),
            )
        };
        let ram_load = if total_mem > 0 {
            (used_mem as f32 / total_mem as f32) * 100.0
        } else {
            0.0
        };
        const BYTES_PER_GIB: f32 = 1024.0 * 1024.0 * 1024.0;
        let ram_total_gb = (total_mem > 0).then_some(total_mem as f32 / BYTES_PER_GIB);
        let ram_used_gb = (total_mem > 0).then_some(used_mem as f32 / BYTES_PER_GIB);
        (cpu_load, ram_load, ram_used_gb, ram_total_gb)
    }

    fn sample_networks_lazy(&mut self) -> (f32, f32) {
        let now = Instant::now();
        let Some(ref mut nets) = self.networks else {
            self.networks = Some(Networks::new_with_refreshed_list());
            self.last_net_poll = now;
            return (0.0, 0.0);
        };
        let net_dt = now.duration_since(self.last_net_poll).as_secs_f32().max(0.1);
        self.last_net_poll = now;
        nets.refresh(false);
        let mut rx_bytes = 0u64;
        let mut tx_bytes = 0u64;
        for data in nets.values() {
            rx_bytes = rx_bytes.saturating_add(data.received());
            tx_bytes = tx_bytes.saturating_add(data.transmitted());
        }
        (rx_bytes as f32 / net_dt, tx_bytes as f32 / net_dt)
    }

    /// Polls LHM over a persistent HTTP/1.1 keep-alive connection using streaming single-pass
    /// JSON deserialization and returns a shared `Arc<SensorSnapshot>` to avoid deep-cloning
    /// 200+ sensor readings into `last_lhm_snap` and `airglow-engine`.
    pub fn poll_arc(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        demo_mode: bool,
        elapsed_s: f32,
    ) -> Arc<SensorSnapshot> {
        let (app_cpu_pct, app_mem_mb) = self.sample_self_process();

        // Never mix local temperatures into remote telemetry, including during
        // an outage. A configured LHM server retains its existing retry policy.
        #[cfg(any(target_os = "linux", test))]
        if lhm_url.trim().is_empty()
            && let Some(reader) = self.native.as_mut()
        {
            let mut snap = reader.sample();
            if snap.online || reader.ever_online() || !demo_mode {
                (snap.cpu_load, snap.ram_load, snap.ram_used_gb, snap.ram_total_gb) =
                    self.sample_cpu_and_memory();
                let (down, up) = self.sample_networks_lazy();
                snap.net_down_bps = Some(down);
                snap.net_up_bps = Some(up);
                snap.cpu_name = self.cpu_name_fallback();
                snap.app_cpu_pct = app_cpu_pct;
                snap.app_mem_mb = app_mem_mb;
                return Arc::new(snap);
            }
        }

        if !self.lhm_client.cached_url.is_empty() && self.lhm_client.cached_url != lhm_url {
            self.last_lhm_snap = None;
            self.missed_lhm_polls = 0;
            self.lhm_thermal = LhmThermalHistory::default();
        }
        let mut backoff_skipped = false;
        match self.lhm_client.fetch_outcome(lhm_url, auth_header) {
            FetchOutcome::Ok(json_bytes) => {
                if let Some(mut snap) = parse_lhm_bytes(json_bytes) {
                    snap.online = true;
                    snap.lhm_connected = true;
                    self.lhm_thermal.observe(lhm_url, &mut snap);
                    let need_sys_cpu_mem = snap.cpu_load == 0.0
                        || snap.ram_load == 0.0
                        || snap.ram_used_gb.is_none()
                        || snap.ram_total_gb.is_none();
                    if need_sys_cpu_mem {
                        let (cpu_load, ram_load, ram_used_gb, ram_total_gb) =
                            self.sample_cpu_and_memory();
                        if snap.cpu_load == 0.0 {
                            snap.cpu_load = cpu_load;
                        }
                        if snap.ram_load == 0.0 {
                            snap.ram_load = ram_load;
                        }
                        if snap.ram_used_gb.is_none() {
                            snap.ram_used_gb = ram_used_gb;
                        }
                        if snap.ram_total_gb.is_none() {
                            snap.ram_total_gb = ram_total_gb;
                        }
                    }
                    let lhm_net_zero = snap.net_down_bps.is_none_or(|v| v <= 0.0)
                        && snap.net_up_bps.is_none_or(|v| v <= 0.0);
                    if lhm_net_zero {
                        let (sys_net_down, sys_net_up) = self.sample_networks_lazy();
                        if snap.net_down_bps.is_none() || sys_net_down > 0.0 {
                            snap.net_down_bps = Some(sys_net_down);
                        }
                        if snap.net_up_bps.is_none() || sys_net_up > 0.0 {
                            snap.net_up_bps = Some(sys_net_up);
                        }
                    }
                    if snap.cpu_name == "Processor" {
                        snap.cpu_name = self.cpu_name_fallback();
                    }
                    snap.app_cpu_pct = app_cpu_pct;
                    snap.app_mem_mb = app_mem_mb;
                    snap.is_cached_fallback = false;
                    snap.recovered_from_miss = self.missed_lhm_polls > 0;
                    self.ever_connected_lhm = true;
                    self.missed_lhm_polls = 0;
                    let arc = Arc::new(snap);
                    self.last_lhm_snap = Some(Arc::clone(&arc));
                    return arc;
                }
                self.lhm_client.record_failure(
                    "LibreHardwareMonitor returned invalid JSON".to_string(),
                );
            }
            FetchOutcome::BackoffSkipped => {
                backoff_skipped = true;
            }
            FetchOutcome::Err => {}
        }

        let (cpu_load, ram_load, ram_used_gb, ram_total_gb) = self.sample_cpu_and_memory();
        let (sys_net_down, sys_net_up) = self.sample_networks_lazy();

        // Once real LHM telemetry has been observed, never fall back to synthetic demo sine waves:
        // hold the last real LHM reading across up to 2 genuine HTTP misses, then report offline.
        if self.ever_connected_lhm {
            if !backoff_skipped {
                self.missed_lhm_polls = self.missed_lhm_polls.saturating_add(1);
            }
            if self.missed_lhm_polls <= 2
                && let Some(prev_arc) = self.last_lhm_snap.as_ref()
            {
                let mut prev = (**prev_arc).clone();
                prev.is_cached_fallback = true;
                prev.recovered_from_miss = false;
                prev.cpu_load = cpu_load;
                prev.ram_load = ram_load;
                prev.ram_used_gb = ram_used_gb;
                prev.ram_total_gb = ram_total_gb;
                prev.net_down_bps = Some(sys_net_down);
                prev.net_up_bps = Some(sys_net_up);
                prev.app_cpu_pct = app_cpu_pct;
                prev.app_mem_mb = app_mem_mb;
                return Arc::new(prev);
            }
            let cpu_name = self.cpu_name_fallback();
            return Arc::new(SensorSnapshot {
                online: false,
                lhm_connected: false,
                cpu_load,
                ram_load,
                ram_used_gb,
                ram_total_gb,
                net_down_bps: Some(sys_net_down),
                net_up_bps: Some(sys_net_up),
                cpu_name,
                app_cpu_pct,
                app_mem_mb,
                ..SensorSnapshot::default()
            });
        }

        let cpu_name = self.cpu_name_fallback();
        if demo_mode {
            // Smooth simulated telemetry mixed with real CPU/RAM/Network stats from sysinfo.
            let wave_a = (elapsed_s * 0.35).sin();
            let wave_b = (elapsed_s * 0.22 + 1.1).cos();
            let cpu_temp = 47.0 + wave_a * 7.5 + (cpu_load * 0.22);
            let gpu_temp = 43.0 + wave_b * 6.0;
            let ssd_temp = 38.0 + wave_a * 2.5;
            let cpu_power = 42.0 + cpu_load * 0.75 + wave_a * 6.0;
            let gpu_power = 58.0 + (wave_b + 1.0) * 18.0;
            let net_down = if sys_net_down > 100.0 {
                sys_net_down
            } else {
                (1.8 + (wave_b + 1.0) * 2.4) * 1024.0 * 1024.0
            };
            return Arc::new(SensorSnapshot {
                online: true,
                lhm_connected: false,
                cpu_temp: Some(cpu_temp),
                gpu_temp: Some(gpu_temp),
                gpu_hotspot: Some(gpu_temp + 10.5),
                liquid_temp: Some(33.4 + wave_a * 1.4),
                ssd_temp: Some(ssd_temp),
                cpu_load,
                gpu_load: (22.0 + (wave_b + 1.0) * 14.0).clamp(0.0, 100.0),
                ram_load,
                ram_used_gb,
                ram_total_gb,
                net_down_bps: Some(net_down),
                net_up_bps: Some(sys_net_up),
                cpu_power_w: Some(cpu_power),
                gpu_power_w: Some(gpu_power),
                total_power_w: Some(cpu_power + gpu_power + 35.0),
                cpu_name,
                gpu_name: "Demo GPU".to_string(),
                lhm_fan_channels: Vec::new(),
                readings: Vec::new(),
                app_cpu_pct,
                app_mem_mb,
                ..SensorSnapshot::default()
            });
        }

        Arc::new(SensorSnapshot {
            online: false,
            lhm_connected: false,
            cpu_load,
            ram_load,
            ram_used_gb,
            ram_total_gb,
            net_down_bps: Some(sys_net_down),
            net_up_bps: Some(sys_net_up),
            cpu_name,
            app_cpu_pct,
            app_mem_mb,
            ..SensorSnapshot::default()
        })
    }

    /// Scans running processes once (only when `collect_exes` or `check_conflicts` is true)
    /// and returns optional running exe names and conflicts.
    pub fn poll_processes(
        &mut self,
        collect_exes: bool,
        check_conflicts: bool,
    ) -> (Option<HashSet<String>>, Option<Vec<crate::system::ConflictingApp>>) {
        if !collect_exes && !check_conflicts {
            return (None, None);
        }
        #[cfg(windows)]
        {
            crate::system::scan_processes_win32(collect_exes, None, check_conflicts, None)
        }
        #[cfg(not(windows))]
        {
            self.sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing(),
            );
            let exes = collect_exes.then(|| {
                self.sys
                    .processes()
                    .values()
                    .map(|p| p.name().to_string_lossy().to_ascii_lowercase())
                    .collect()
            });
            let conflicts = check_conflicts.then(|| {
                crate::system::detect_conflicting_apps_from_refreshed_system(&mut self.sys, None)
            });
            (exes, conflicts)
        }
    }

    /// Targeted process scan that only collects running exes matching `watched_exes_lower`
    /// (plus optional conflict detection) in a single pass with near-zero heap allocations.
    pub fn poll_processes_matching(
        &mut self,
        watched_exes_lower: Option<&[String]>,
        check_conflicts: bool,
    ) -> (Option<HashSet<String>>, Option<Vec<crate::system::ConflictingApp>>) {
        self.poll_processes_matching_with_vendors(watched_exes_lower, check_conflicts, None)
    }

    /// Like [`Self::poll_processes_matching`], additionally forwarding active lighting vendor
    /// tokens so vendor-scoped conflict rules (such as NZXT CAM or Corsair iCUE) only flag when
    /// Airglow actually owns matching hardware.
    pub fn poll_processes_matching_with_vendors(
        &mut self,
        watched_exes_lower: Option<&[String]>,
        check_conflicts: bool,
        lit_vendors: Option<&[&str]>,
    ) -> (Option<HashSet<String>>, Option<Vec<crate::system::ConflictingApp>>) {
        let watched = watched_exes_lower.filter(|w| !w.is_empty());
        if watched.is_none() && !check_conflicts {
            return (None, None);
        }
        #[cfg(windows)]
        {
            crate::system::scan_processes_win32(false, watched, check_conflicts, lit_vendors)
        }
        #[cfg(not(windows))]
        {
            if cfg!(test) || crate::engine::hardware_output_disabled() {
                return (watched.map(|_| HashSet::new()), check_conflicts.then(Vec::new));
            }
            // Linux truncates the process name in /proc. Check the executable
            // basename too so long native application names remain usable.
            self.sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing().with_exe(sysinfo::UpdateKind::OnlyIfNotSet),
            );
            let exes = watched.map(|targets| {
                let mut found = HashSet::with_capacity(targets.len());
                for p in self.sys.processes().values() {
                    let raw = p.name().to_string_lossy();
                    let filename = p.exe().and_then(|path| path.file_name()).and_then(|n| n.to_str());
                    for t in targets {
                        if !found.contains(t.as_str()) && (raw.eq_ignore_ascii_case(t)
                            || filename.is_some_and(|s| s.eq_ignore_ascii_case(t))) {
                            found.insert(t.clone());
                        }
                    }
                }
                found
            });
            let conflicts = check_conflicts.then(|| {
                crate::system::detect_conflicting_apps_from_refreshed_system(
                    &mut self.sys,
                    lit_vendors,
                )
            });
            (exes, conflicts)
        }
    }
}

impl Default for SensorPoller {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn contains_ascii_icase(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    let nlen = nb.len();
    if nlen == 0 {
        return true;
    }
    if hb.len() < nlen {
        return false;
    }
    let first_lo = nb[0];
    let first_hi = first_lo.to_ascii_uppercase();
    let limit = hb.len() - nlen;
    let mut i = 0;
    while i <= limit {
        let b = hb[i];
        if (b == first_lo || b == first_hi)
            && hb[i + 1..i + nlen].eq_ignore_ascii_case(&nb[1..])
        {
            return true;
        }
        i += 1;
    }
    false
}

#[inline]
fn starts_with_ascii_icase(haystack: &str, prefix_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let pb = prefix_lower.as_bytes();
    hb.len() >= pb.len() && hb[..pb.len()].eq_ignore_ascii_case(pb)
}

#[inline]
fn ends_with_ascii_icase(haystack: &str, suffix_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let sb = suffix_lower.as_bytes();
    hb.len() >= sb.len() && hb[hb.len() - sb.len()..].eq_ignore_ascii_case(sb)
}

#[inline]
fn skip_leading_number_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if b == 0xC2 && i + 1 < bytes.len() && bytes[i + 1] == 0xA0 {
            // U+00A0 NO-BREAK SPACE
            i += 2;
        } else if b == 0xE2
            && i + 2 < bytes.len()
            && bytes[i + 1] == 0x80
            && matches!(bytes[i + 2], 0xAF | 0x89)
        {
            // U+202F NARROW NO-BREAK SPACE or U+2009 THIN SPACE
            i += 3;
        } else {
            break;
        }
    }
    i
}

#[inline]
fn trim_trailing_number_ws(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 {
        if bytes[end - 1].is_ascii_whitespace() {
            end -= 1;
        } else if end >= 2 && bytes[end - 2] == 0xC2 && bytes[end - 1] == 0xA0 {
            end -= 2;
        } else if end >= 3
            && bytes[end - 3] == 0xE2
            && bytes[end - 2] == 0x80
            && matches!(bytes[end - 1], 0xAF | 0x89)
        {
            end -= 3;
        } else {
            break;
        }
    }
    &bytes[..end]
}

/// Checks if `bytes[i..]` starts with a locale thousands grouping separator (`' '`, `'\''`,
/// NBSP `U+00A0`, NNBSP `U+202F`, thin space `U+2009`, right single quote `U+2019`) followed by
/// exactly 3 ASCII digits and a non-digit boundary. Returns the byte length of the separator.
#[inline]
fn grouping_sep_len(bytes: &[u8], i: usize) -> usize {
    let sep_len = match bytes.get(i).copied() {
        Some(b' ' | b'\'') => 1,
        Some(0xC2) if bytes.get(i + 1) == Some(&0xA0) => 2,
        Some(0xE2)
            if bytes.get(i + 1) == Some(&0x80)
                && matches!(bytes.get(i + 2), Some(0xAF | 0x89 | 0x99)) =>
        {
            3
        }
        _ => return 0,
    };
    let d_start = i + sep_len;
    if d_start + 3 <= bytes.len()
        && bytes[d_start].is_ascii_digit()
        && bytes[d_start + 1].is_ascii_digit()
        && bytes[d_start + 2].is_ascii_digit()
        && !bytes
            .get(d_start + 3)
            .is_some_and(|next| next.is_ascii_digit())
    {
        sep_len
    } else {
        0
    }
}

#[inline]
fn extract_unit_token(bytes: &[u8], after_num_idx: usize) -> &[u8] {
    if after_num_idx >= bytes.len() {
        return b"";
    }
    let start = skip_leading_number_ws(bytes, after_num_idx);
    trim_trailing_number_ws(&bytes[start..])
}

#[inline]
fn is_rpm_unit(unit: &[u8]) -> bool {
    unit.eq_ignore_ascii_case(b"rpm")
}

/// Units that LibreHardwareMonitor formats as grouped integers rather than 3-decimal quantities.
/// For every other unit (e.g. `V`, `A`, `W`, `GB`, `MB`, `MB/s`, `%`, `°C`, or unitless `Factor`),
/// a single comma followed by 3 digits (`"1,250 A"`, `"1,500 MB/s"`, `"1,050"`) is a European
/// decimal point (`1.25`, `1.5`, `1.05`).
#[inline]
fn is_integer_grouped_comma_unit(unit: &[u8]) -> bool {
    unit.eq_ignore_ascii_case(b"rpm")
        || unit.eq_ignore_ascii_case(b"mhz")
        || unit.eq_ignore_ascii_case(b"khz")
        || unit.eq_ignore_ascii_case(b"hz")
        || unit.eq_ignore_ascii_case(b"mwh")
        || unit.eq_ignore_ascii_case(b"wh")
        || unit.eq_ignore_ascii_case(b"b/s")
}

#[cold]
fn parse_number_fallback_bytes(bytes: &[u8]) -> Option<f32> {
    let mut i = skip_leading_number_ws(bytes, 0);
    if i >= bytes.len() {
        return None;
    }
    let mut raw = [0u8; 48];
    let mut raw_len = 0usize;
    if bytes[i] == b'-' || bytes[i] == b'+' {
        if bytes[i] == b'-' {
            raw[raw_len] = b'-';
            raw_len += 1;
        }
        i += 1;
    } else if bytes[i] == 0xE2
        && i + 2 < bytes.len()
        && bytes[i + 1] == 0x88
        && bytes[i + 2] == 0x92
    {
        // U+2212 MINUS SIGN
        raw[raw_len] = b'-';
        raw_len += 1;
        i += 3;
    }
    if i >= bytes.len() || !bytes[i].is_ascii_digit() {
        return None;
    }

    let mut started = false;
    let mut dots = 0usize;
    let mut commas = 0usize;
    let mut last_dot = None;
    let mut last_comma = None;
    let mut exp_pos = None;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            started = true;
            if raw_len >= raw.len() {
                return None;
            }
            raw[raw_len] = b;
            raw_len += 1;
            i += 1;
        } else if started && dots == 0 && commas == 0 && exp_pos.is_none() && {
            let glen = grouping_sep_len(bytes, i);
            if glen > 0 {
                i += glen;
                true
            } else {
                false
            }
        } {
            continue;
        } else if (b == b'.' || b == b',') && started && exp_pos.is_none() {
            if i + 1 >= bytes.len() || !bytes[i + 1].is_ascii_digit() {
                break;
            }
            if raw_len >= raw.len() {
                return None;
            }
            if b == b'.' {
                dots += 1;
                last_dot = Some(raw_len);
            } else {
                commas += 1;
                last_comma = Some(raw_len);
            }
            raw[raw_len] = b;
            raw_len += 1;
            i += 1;
        } else if (b == b'e' || b == b'E') && started && exp_pos.is_none() {
            // Only accept scientific notation if followed by optional sign + digit.
            let mut next = i + 1;
            if next < bytes.len() && matches!(bytes[next], b'+' | b'-') {
                next += 1;
            }
            if next < bytes.len() && bytes[next].is_ascii_digit() {
                if raw_len >= raw.len() {
                    return None;
                }
                exp_pos = Some(raw_len);
                raw[raw_len] = b'e';
                raw_len += 1;
                if i + 1 < bytes.len() && matches!(bytes[i + 1], b'+' | b'-') {
                    if raw_len >= raw.len() {
                        return None;
                    }
                    raw[raw_len] = bytes[i + 1];
                    raw_len += 1;
                    i += 1;
                }
                i += 1;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    let unit = extract_unit_token(bytes, i);
    let mantissa_end = exp_pos.unwrap_or(raw_len);
    let m_len = mantissa_end;
    if m_len == 0 || (m_len == 1 && raw[0] == b'-') {
        return None;
    }
    let decimal_idx = match (last_dot, last_comma) {
        (Some(d), Some(c)) => Some(d.max(c)),
        (Some(d), None) if dots == 1 => {
            let int_part = &raw[..d];
            let frac_len = m_len - d - 1;
            let int_digits = int_part.iter().filter(|b| b.is_ascii_digit()).count();
            let is_zero = int_part == b"0" || int_part == b"-0";
            if !is_zero
                && (1..=3).contains(&int_digits)
                && frac_len == 3
                && exp_pos.is_none()
                && is_rpm_unit(unit)
            {
                None // e.g. "1.450 RPM"
            } else {
                Some(d)
            }
        }
        (None, Some(c)) if commas == 1 => {
            let int_part = &raw[..c];
            let frac_len = m_len - c - 1;
            let int_digits = int_part.iter().filter(|b| b.is_ascii_digit()).count();
            let is_zero = int_part == b"0" || int_part == b"-0";
            if !is_zero
                && (1..=3).contains(&int_digits)
                && frac_len == 3
                && exp_pos.is_none()
                && is_integer_grouped_comma_unit(unit)
            {
                None // e.g. "1,450 RPM" or "1,234 MHz"
            } else {
                Some(c) // e.g. "45,6 %", "1,250 A", "1,500 MB/s", "1,050", "1,180 V"
            }
        }
        _ => None,
    };
    let mut norm = [0u8; 48];
    let mut norm_len = 0usize;
    for (idx, &b) in raw[..m_len].iter().enumerate() {
        if matches!(b, b'.' | b',') {
            if decimal_idx == Some(idx) {
                norm[norm_len] = b'.';
                norm_len += 1;
            }
        } else {
            norm[norm_len] = b;
            norm_len += 1;
        }
    }
    if let Some(ep) = exp_pos {
        let tail = &raw[ep..raw_len];
        if norm_len + tail.len() > norm.len() {
            return None;
        }
        norm[norm_len..norm_len + tail.len()].copy_from_slice(tail);
        norm_len += tail.len();
    }
    std::str::from_utf8(&norm[..norm_len])
        .ok()?
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

#[inline]
fn parse_number_bytes(bytes: &[u8]) -> Option<f32> {
    const POW10_INV: [f64; 10] = [
        1.0, 1e-1, 1e-2, 1e-3, 1e-4, 1e-5, 1e-6, 1e-7, 1e-8, 1e-9,
    ];
    let mut i = skip_leading_number_ws(bytes, 0);
    if i >= bytes.len() {
        return None;
    }
    let mut neg = false;
    if bytes[i] == b'-' || bytes[i] == b'+' {
        neg = bytes[i] == b'-';
        i += 1;
    } else if bytes[i] == 0xE2
        && i + 2 < bytes.len()
        && bytes[i + 1] == 0x88
        && bytes[i + 2] == 0x92
    {
        // U+2212 MINUS SIGN
        neg = true;
        i += 3;
    }
    if i >= bytes.len() || !bytes[i].is_ascii_digit() {
        return None;
    }
    let mut int_part: u64 = 0;
    let mut int_digits = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        if int_digits < 15 {
            int_part = int_part * 10 + (bytes[i] - b'0') as u64;
        }
        int_digits += 1;
        i += 1;
    }
    if i < bytes.len() && grouping_sep_len(bytes, i) > 0 {
        return parse_number_fallback_bytes(bytes);
    }
    let mut digits = int_digits;
    let mut frac_part: u64 = 0;
    let mut frac_digits = 0usize;
    let mut sep_byte = 0u8;
    if i < bytes.len()
        && (bytes[i] == b'.' || bytes[i] == b',')
        && i + 1 < bytes.len()
        && bytes[i + 1].is_ascii_digit()
    {
        sep_byte = bytes[i];
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            if frac_digits < 9 {
                frac_part = frac_part * 10 + (bytes[i] - b'0') as u64;
                frac_digits += 1;
            }
            digits += 1;
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == b'.' || bytes[i] == b',') {
            return parse_number_fallback_bytes(bytes);
        }
    }
    if digits == 0 {
        return None;
    }
    if digits > 15 || (i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E')) {
        return parse_number_fallback_bytes(bytes);
    }
    let grouped_thousands = if frac_digits == 3 && int_part != 0 && (1..=3).contains(&int_digits) {
        if sep_byte == b',' {
            is_integer_grouped_comma_unit(extract_unit_token(bytes, i))
        } else if sep_byte == b'.' {
            is_rpm_unit(extract_unit_token(bytes, i))
        } else {
            false
        }
    } else {
        false
    };
    let mut val = if grouped_thousands {
        (int_part * 1000 + frac_part) as f64
    } else {
        let mut v = int_part as f64;
        if frac_digits > 0 {
            v += frac_part as f64 * POW10_INV[frac_digits];
        }
        v
    };
    if neg {
        val = -val;
    }
    Some(val as f32)
}

#[inline]
pub(crate) fn parse_lhm_number(s: &str) -> Option<f32> {
    parse_number_bytes(s.as_bytes())
}

#[inline]
fn parse_number(s: &str) -> Option<f32> {
    parse_number_bytes(s.as_bytes())
}

#[inline]
fn throughput_multiplier_bytes(raw: &[u8]) -> f32 {
    let b = trim_trailing_number_ws(raw);
    let end = b.len();
    if end < 4 || !b[end - 1].eq_ignore_ascii_case(&b's') {
        return 1.0;
    }
    let slash_pos = if b[end - 2] == b'/' {
        if end >= 3 && b[end - 3] == b'\\' {
            end - 3
        } else {
            end - 2
        }
    } else {
        return 1.0;
    };
    if slash_pos < 2 {
        return 1.0;
    }
    let unit = &b[slash_pos - 2..slash_pos];
    if unit.eq_ignore_ascii_case(b"mb") {
        1024.0 * 1024.0
    } else if unit.eq_ignore_ascii_case(b"kb") {
        1024.0
    } else if unit.eq_ignore_ascii_case(b"gb") {
        1024.0 * 1024.0 * 1024.0
    } else {
        1.0
    }
}

#[inline]
fn throughput_multiplier(val_str: &str) -> f32 {
    throughput_multiplier_bytes(val_str.as_bytes())
}

#[inline]
fn value_is_fahrenheit_bytes(raw: &[u8]) -> bool {
    let b = trim_trailing_number_ws(raw);
    let end = b.len();
    if end < 2 || !matches!(b[end - 1], b'F' | b'f') {
        return false;
    }
    if b[end - 2].is_ascii_whitespace() {
        return true;
    }
    // Raw UTF-8 "°F" (`0xC2 0xB0`) or NBSP + "F" (`0xC2 0xA0`)
    if end >= 3 && b[end - 3] == 0xC2 && matches!(b[end - 2], 0xB0 | 0xA0) {
        return true;
    }
    // NNBSP / thin space + "F" (`0xE2 0x80 0xAF` / `0x89`)
    if end >= 4 && b[end - 4] == 0xE2 && b[end - 3] == 0x80 && matches!(b[end - 2], 0xAF | 0x89) {
        return true;
    }
    // JSON-escaped "\u00b0F" / "\u00B0F"
    if end >= 7 && b[end - 7..end - 1].eq_ignore_ascii_case(b"\\u00b0") {
        return true;
    }
    false
}

fn sensor_unit(sensor_type: &str) -> &'static str {
    match sensor_type {
        "temperature" | "temperatures" => "°C",
        "load" | "control" | "controls" | "level" => "%",
        "power" => "W",
        "clock" => "MHz",
        "data" => "GB",
        "smalldata" => "MB",
        "fan" | "fans" => "RPM",
        "voltage" => "V",
        "throughput" => "B/s",
        "flow" => "L/h",
        "conductivity" => "µS/cm",
        "current" => "A",
        "frequency" => "Hz",
        _ => "",
    }
}

#[inline]
fn value_is_fahrenheit(val_str: &str) -> bool {
    value_is_fahrenheit_bytes(val_str.as_bytes())
}

fn is_igpu_name(name: &str) -> bool {
    if contains_ascii_icase(name, "radeon(tm) graphics")
        || contains_ascii_icase(name, "intel(r) graphics")
        || contains_ascii_icase(name, "intel(r) uhd")
        || contains_ascii_icase(name, "intel(r) iris")
        || contains_ascii_icase(name, "uhd graphics")
        || contains_ascii_icase(name, "hd graphics")
        || contains_ascii_icase(name, "iris(r) xe")
        || contains_ascii_icase(name, "iris xe")
        || contains_ascii_icase(name, "iris plus")
        || contains_ascii_icase(name, "arc(tm) graphics")
        || contains_ascii_icase(name, "arc(tm) 140v")
        || contains_ascii_icase(name, "arc(tm) 130v")
        || contains_ascii_icase(name, "arc(tm) 140t")
        || contains_ascii_icase(name, "arc(tm) 130t")
        || contains_ascii_icase(name, "arc 140v")
        || contains_ascii_icase(name, "arc 130v")
    {
        return true;
    }
    if contains_ascii_icase(name, "radeon") {
        if contains_ascii_icase(name, "780m")
            || contains_ascii_icase(name, "890m")
            || contains_ascii_icase(name, "880m")
            || contains_ascii_icase(name, "760m")
            || contains_ascii_icase(name, "740m")
            || contains_ascii_icase(name, "680m")
            || contains_ascii_icase(name, "660m")
            || contains_ascii_icase(name, "610m")
        {
            return true;
        }
        // Integrated Ryzen APUs often report "AMD Radeon Graphics" (discrete cards use "RX ...").
        if contains_ascii_icase(name, "radeon graphics") && !contains_ascii_icase(name, "rx ") {
            return true;
        }
        // Integrated Vega APUs ("Radeon Vega 8/11 Graphics"), excluding discrete RX Vega 56/64/Frontier.
        if contains_ascii_icase(name, "vega")
            && !contains_ascii_icase(name, "rx vega")
            && !contains_ascii_icase(name, "vega 56")
            && !contains_ascii_icase(name, "vega 64")
            && !contains_ascii_icase(name, "vega frontier")
        {
            return true;
        }
    }
    false
}

fn looks_like_cpu_text(text: &str) -> bool {
    let has_gpu_hint = contains_ascii_icase(text, "graphics")
        || contains_ascii_icase(text, "radeon")
        || contains_ascii_icase(text, "arc")
        || contains_ascii_icase(text, "uhd")
        || contains_ascii_icase(text, "iris")
        || contains_ascii_icase(text, "gpu");
    if has_gpu_hint {
        return false;
    }
    contains_ascii_icase(text, "ryzen")
        || contains_ascii_icase(text, "epyc")
        || contains_ascii_icase(text, "threadripper")
        || contains_ascii_icase(text, "intel(r) core")
        || contains_ascii_icase(text, "intel core")
        || contains_ascii_icase(text, "xeon")
        || contains_ascii_icase(text, "pentium")
        || contains_ascii_icase(text, "celeron")
}

fn classify_hw_fields(hid: &str, img: &str, text: &str) -> Option<&'static str> {
    if contains_ascii_icase(hid, "cpu") || ends_with_ascii_icase(img, "cpu.png") {
        return Some("cpu");
    }
    if contains_ascii_icase(hid, "gpu")
        || ends_with_ascii_icase(img, "nvidia.png")
        || ends_with_ascii_icase(img, "ati.png")
        || ends_with_ascii_icase(img, "gpu.png")
        || (ends_with_ascii_icase(img, "amd.png") && !looks_like_cpu_text(text))
        || (ends_with_ascii_icase(img, "intel.png") && !looks_like_cpu_text(text))
    {
        return Some(if is_igpu_name(text) { "igpu" } else { "gpu" });
    }
    if (ends_with_ascii_icase(img, "intel.png") || ends_with_ascii_icase(img, "amd.png"))
        && looks_like_cpu_text(text)
    {
        return Some("cpu");
    }
    if contains_ascii_icase(hid, "motherboard")
        || contains_ascii_icase(hid, "lpc")
        || ends_with_ascii_icase(img, "mainboard.png")
        || ends_with_ascii_icase(img, "chip.png")
    {
        return Some("board");
    }
    if starts_with_ascii_icase(hid, "/ram")
        || starts_with_ascii_icase(hid, "/vram")
        || starts_with_ascii_icase(hid, "/memory")
        || ends_with_ascii_icase(img, "ram.png")
    {
        return Some("memory");
    }
    if starts_with_ascii_icase(hid, "/nvme")
        || starts_with_ascii_icase(hid, "/hdd")
        || starts_with_ascii_icase(hid, "/ssd")
        || starts_with_ascii_icase(hid, "/storage")
        || ends_with_ascii_icase(img, "hdd.png")
    {
        return Some("storage");
    }
    if starts_with_ascii_icase(hid, "/nic") || ends_with_ascii_icase(img, "nic.png") {
        return Some("network");
    }
    if contains_ascii_icase(hid, "cooler")
        || contains_ascii_icase(hid, "kraken")
        || contains_ascii_icase(hid, "nzxt")
        || contains_ascii_icase(hid, "corsair")
        || contains_ascii_icase(hid, "aqua")
        || ends_with_ascii_icase(img, "cooler.png")
    {
        return Some("cooler");
    }
    if !hid.is_empty() {
        return Some("other");
    }
    None
}

/// Zero-copy optional borrowed string (`Cow::Borrowed` when unescaped, `Cow::Owned` only when escaped).
struct BorrowedOptStr<'de>(Option<Cow<'de, str>>);

impl<'de> Deserialize<'de> for BorrowedOptStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrVisitor;
        impl<'de> Visitor<'de> for StrVisitor {
            type Value = BorrowedOptStr<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("optional string")
            }
            fn visit_borrowed_str<E: de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
                Ok(BorrowedOptStr(Some(Cow::Borrowed(v))))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(BorrowedOptStr(Some(Cow::Owned(v.to_owned()))))
            }
            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(BorrowedOptStr(Some(Cow::Owned(v))))
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(BorrowedOptStr(None))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(BorrowedOptStr(None))
            }
            fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
                d.deserialize_str(self)
            }
        }
        deserializer.deserialize_option(StrVisitor)
    }
}

#[derive(Clone, Copy)]
struct ParsedLhmValue {
    num: Option<f32>,
    throughput_mult: f32,
    is_fahrenheit: bool,
}

impl<'de> Deserialize<'de> for ParsedLhmValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ValVisitor;
        impl<'de> Visitor<'de> for ValVisitor {
            type Value = ParsedLhmValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("LHM string value or null")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(ParsedLhmValue {
                    num: parse_number(v),
                    throughput_mult: throughput_multiplier(v),
                    is_fahrenheit: value_is_fahrenheit(v),
                })
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ParsedLhmValue {
                    num: None,
                    throughput_mult: 1.0,
                    is_fahrenheit: false,
                })
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(ParsedLhmValue {
                    num: None,
                    throughput_mult: 1.0,
                    is_fahrenheit: false,
                })
            }
            fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
                d.deserialize_any(self)
            }
        }
        deserializer.deserialize_option(ValVisitor)
    }
}

struct CanonicalType(Option<Cow<'static, str>>);

#[inline]
fn canonical_sensor_type(raw: &str) -> Cow<'static, str> {
    let first = match raw.as_bytes().first() {
        Some(&b) => b.to_ascii_lowercase(),
        None => return Cow::Borrowed(""),
    };
    match first {
        b't' => {
            if raw.eq_ignore_ascii_case("temperature") {
                Cow::Borrowed("temperature")
            } else if raw.eq_ignore_ascii_case("temperatures") {
                Cow::Borrowed("temperatures")
            } else if raw.eq_ignore_ascii_case("throughput") {
                Cow::Borrowed("throughput")
            } else {
                Cow::Owned(raw.to_ascii_lowercase())
            }
        }
        b'l' => {
            if raw.eq_ignore_ascii_case("load") {
                Cow::Borrowed("load")
            } else if raw.eq_ignore_ascii_case("level") {
                Cow::Borrowed("level")
            } else {
                Cow::Owned(raw.to_ascii_lowercase())
            }
        }
        b'p' => {
            if raw.eq_ignore_ascii_case("power") {
                Cow::Borrowed("power")
            } else if raw.eq_ignore_ascii_case("powers") {
                Cow::Borrowed("powers")
            } else {
                Cow::Owned(raw.to_ascii_lowercase())
            }
        }
        b'c' => {
            if raw.eq_ignore_ascii_case("clock") {
                Cow::Borrowed("clock")
            } else if raw.eq_ignore_ascii_case("control") {
                Cow::Borrowed("control")
            } else if raw.eq_ignore_ascii_case("controls") {
                Cow::Borrowed("controls")
            } else if raw.eq_ignore_ascii_case("current") {
                Cow::Borrowed("current")
            } else {
                Cow::Owned(raw.to_ascii_lowercase())
            }
        }
        b'v' if raw.eq_ignore_ascii_case("voltage") => Cow::Borrowed("voltage"),
        b'f' => {
            if raw.eq_ignore_ascii_case("fan") {
                Cow::Borrowed("fan")
            } else if raw.eq_ignore_ascii_case("fans") {
                Cow::Borrowed("fans")
            } else if raw.eq_ignore_ascii_case("flow") {
                Cow::Borrowed("flow")
            } else if raw.eq_ignore_ascii_case("frequency") {
                Cow::Borrowed("frequency")
            } else if raw.eq_ignore_ascii_case("factor") {
                Cow::Borrowed("factor")
            } else {
                Cow::Owned(raw.to_ascii_lowercase())
            }
        }
        b'd' if raw.eq_ignore_ascii_case("data") => Cow::Borrowed("data"),
        b's' if raw.eq_ignore_ascii_case("smalldata") => Cow::Borrowed("smalldata"),
        _ => Cow::Owned(raw.to_ascii_lowercase()),
    }
}

impl<'de> Deserialize<'de> for CanonicalType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TypeVisitor;
        impl<'de> Visitor<'de> for TypeVisitor {
            type Value = CanonicalType;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("optional LHM sensor type string")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                if v.is_empty() {
                    Ok(CanonicalType(None))
                } else {
                    Ok(CanonicalType(Some(canonical_sensor_type(v))))
                }
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CanonicalType(None))
            }
            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(CanonicalType(None))
            }
            fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
                d.deserialize_any(self)
            }
        }
        deserializer.deserialize_option(TypeVisitor)
    }
}

fn empty_arc_str() -> &'static Arc<str> {
    static EMPTY: OnceLock<Arc<str>> = OnceLock::new();
    EMPTY.get_or_init(|| Arc::from(""))
}

/// Controllable fan/pump header whose current duty was reported as `"-"` / `"N/A"` by LHM
/// (e.g. SuperIO/EC headers in BIOS mode that support writing PWM but not reading it back).
struct UnreadableControl {
    id: String,
    name: String,
    hardware: Arc<str>,
    hw_kind: &'static str,
}

/// Fan tachometer sensor whose current RPM was reported as `"-"` / `"N/A"` (stopped or unreadable).
struct UnreadableFan {
    id: String,
    name: String,
}

struct LhmParseOutput {
    readings: Vec<SensorReading>,
    unreadable_controls: Vec<UnreadableControl>,
    unreadable_fans: Vec<UnreadableFan>,
}

/// Streaming serde visitor that flattens LibreHardwareMonitor's JSON tree directly into `out`
/// without allocating intermediate `LhmNode` structs or `Vec<LhmNode>` child vectors.
/// Shares a single `Arc<str>` per hardware subtree and `&'static str` `Cow`s for metadata.
struct LhmNodeSeed<'ctx> {
    hw_kind: &'static str,
    hw_name: &'ctx Arc<str>,
    group: &'ctx str,
    is_root: bool,
    out: &'ctx mut LhmParseOutput,
}

struct LhmChildrenSeed<'ctx> {
    hw_kind: &'static str,
    hw_name: &'ctx Arc<str>,
    group: &'ctx str,
    out: &'ctx mut LhmParseOutput,
}

impl<'de> DeserializeSeed<'de> for LhmChildrenSeed<'_> {
    type Value = usize;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct ChildrenVisitor<'ctx> {
            hw_kind: &'static str,
            hw_name: &'ctx Arc<str>,
            group: &'ctx str,
            out: &'ctx mut LhmParseOutput,
        }

        impl<'de> Visitor<'de> for ChildrenVisitor<'_> {
            type Value = usize;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("LHM Children array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut count = 0usize;
                while seq
                    .next_element_seed(LhmNodeSeed {
                        hw_kind: self.hw_kind,
                        hw_name: self.hw_name,
                        group: self.group,
                        is_root: false,
                        out: self.out,
                    })?
                    .is_some()
                {
                    count += 1;
                }
                Ok(count)
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(0)
            }
        }

        deserializer.deserialize_any(ChildrenVisitor {
            hw_kind: self.hw_kind,
            hw_name: self.hw_name,
            group: self.group,
            out: self.out,
        })
    }
}

impl<'de> DeserializeSeed<'de> for LhmNodeSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        enum Field {
            Text,
            HardwareId,
            ImageUrl,
            SensorId,
            SensorType,
            Value,
            Children,
            Ignore,
        }

        impl<'de> Deserialize<'de> for Field {
            fn deserialize<D2: Deserializer<'de>>(deserializer: D2) -> Result<Self, D2::Error> {
                struct FieldVisitor;
                impl<'de> Visitor<'de> for FieldVisitor {
                    type Value = Field;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("LHM node field")
                    }
                    fn visit_str<E: de::Error>(self, v: &str) -> Result<Field, E> {
                        Ok(match v {
                            "Text" => Field::Text,
                            "HardwareId" => Field::HardwareId,
                            "ImageURL" => Field::ImageUrl,
                            "SensorId" => Field::SensorId,
                            "Type" => Field::SensorType,
                            "Value" => Field::Value,
                            "Children" => Field::Children,
                            _ => Field::Ignore,
                        })
                    }
                }
                deserializer.deserialize_identifier(FieldVisitor)
            }
        }

        struct NodeVisitor<'ctx> {
            hw_kind: &'static str,
            hw_name: &'ctx Arc<str>,
            group: &'ctx str,
            is_root: bool,
            out: &'ctx mut LhmParseOutput,
        }

        impl<'de> Visitor<'de> for NodeVisitor<'_> {
            type Value = ();

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("LHM JSON node object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
                let mut text: Option<Cow<'de, str>> = None;
                let mut hardware_id: Option<Cow<'de, str>> = None;
                let mut image_url: Option<Cow<'de, str>> = None;
                let mut sensor_id: Option<Cow<'de, str>> = None;
                let mut sensor_type: Option<Cow<'static, str>> = None;
                let mut value: Option<ParsedLhmValue> = None;
                let mut child_count = 0usize;
                let mut children_range: Option<(usize, usize)> = None;
                let mut ctrl_children_range: Option<(usize, usize)> = None;
                let mut passed_kind: &'static str = self.hw_kind;
                let mut passed_used_self_hw = true;
                let mut late_hw_field = false;

                while let Some(key) = map.next_key::<Field>()? {
                    match key {
                        Field::Text => {
                            text = map.next_value::<BorrowedOptStr<'de>>()?.0;
                            if children_range.is_some() {
                                late_hw_field = true;
                            }
                        }
                        Field::HardwareId => {
                            hardware_id = map.next_value::<BorrowedOptStr<'de>>()?.0;
                            if children_range.is_some() {
                                late_hw_field = true;
                            }
                        }
                        Field::ImageUrl => {
                            image_url = map.next_value::<BorrowedOptStr<'de>>()?.0;
                            if children_range.is_some() {
                                late_hw_field = true;
                            }
                        }
                        Field::SensorId => {
                            sensor_id = map.next_value::<BorrowedOptStr<'de>>()?.0;
                        }
                        Field::SensorType => {
                            sensor_type = map.next_value::<CanonicalType>()?.0;
                        }
                        Field::Value => {
                            value = Some(map.next_value::<ParsedLhmValue>()?);
                        }
                        Field::Children => {
                            let cur_text = text.as_deref().unwrap_or("");
                            let hid = hardware_id.as_deref().unwrap_or("");
                            let img = image_url.as_deref().unwrap_or("");
                            let mut owned_hw_arc: Option<Arc<str>> = None;
                            let (cur_hw, cur_name): (&'static str, &Arc<str>) =
                                if let Some(kind) = classify_hw_fields(hid, img, cur_text) {
                                    passed_kind = kind;
                                    passed_used_self_hw = false;
                                    if cur_text == self.hw_name.as_ref() {
                                        (kind, self.hw_name)
                                    } else {
                                        (kind, owned_hw_arc.insert(Arc::from(cur_text)))
                                    }
                                } else {
                                    passed_kind = self.hw_kind;
                                    passed_used_self_hw = true;
                                    (self.hw_kind, self.hw_name)
                                };
                            let child_group = if !self.is_root && hardware_id.is_none() {
                                text.as_deref().unwrap_or(self.group)
                            } else {
                                self.group
                            };
                            let start = self.out.readings.len();
                            let ctrl_start = self.out.unreadable_controls.len();
                            let n = map.next_value_seed(LhmChildrenSeed {
                                hw_kind: cur_hw,
                                hw_name: cur_name,
                                group: child_group,
                                out: self.out,
                            })?;
                            child_count += n;
                            if n > 0 {
                                children_range = Some((start, self.out.readings.len()));
                                ctrl_children_range =
                                    Some((ctrl_start, self.out.unreadable_controls.len()));
                            }
                        }
                        Field::Ignore => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }

                if child_count > 0 {
                    // Rare fallback if HardwareId/ImageURL/Text appeared after Children in JSON.
                    if late_hw_field
                        && let Some((start, end)) = children_range
                    {
                        let cur_text = text.as_deref().unwrap_or("");
                        let hid = hardware_id.as_deref().unwrap_or("");
                        let img = image_url.as_deref().unwrap_or("");
                        let prev_name = if passed_used_self_hw {
                            self.hw_name.as_ref()
                        } else {
                            ""
                        };
                        if let Some(kind) = classify_hw_fields(hid, img, cur_text)
                            && (kind != passed_kind || cur_text != prev_name)
                        {
                            let new_hw: Arc<str> = Arc::from(cur_text);
                            for r in &mut self.out.readings[start..end] {
                                if r.hw_kind.as_ref() == passed_kind
                                    && (r.hardware.as_ref() == prev_name || r.hardware.is_empty())
                                {
                                    r.hw_kind = Cow::Borrowed(kind);
                                    r.hardware = Arc::clone(&new_hw);
                                }
                            }
                            if let Some((cstart, cend)) = ctrl_children_range {
                                for c in &mut self.out.unreadable_controls[cstart..cend] {
                                    if c.hw_kind == passed_kind
                                        && (c.hardware.as_ref() == prev_name
                                            || c.hardware.is_empty())
                                    {
                                        c.hw_kind = kind;
                                        c.hardware = Arc::clone(&new_hw);
                                    }
                                }
                            }
                        }
                    }
                    return Ok(());
                }

                let st = sensor_type.unwrap_or_else(|| canonical_sensor_type(self.group));
                let is_control_leaf = matches!(st.as_ref(), "control" | "controls");
                let is_fan_leaf = matches!(st.as_ref(), "fan" | "fans");

                let parsed = match value {
                    Some(p) => p,
                    None if (is_control_leaf || is_fan_leaf)
                        && sensor_id.as_deref().is_some_and(|s| !s.is_empty()) =>
                    {
                        ParsedLhmValue {
                            num: None,
                            throughput_mult: 1.0,
                            is_fahrenheit: false,
                        }
                    }
                    None => return Ok(()),
                };

                let id = match sensor_id {
                    Some(Cow::Owned(s)) if !s.is_empty() => s,
                    Some(Cow::Borrowed(s)) if !s.is_empty() => s.to_owned(),
                    _ => format!(
                        "{}/{}/{}",
                        self.hw_name,
                        self.group,
                        text.as_deref().unwrap_or("")
                    ),
                };
                let name = match text {
                    Some(Cow::Owned(s)) => s,
                    Some(Cow::Borrowed(s)) => s.to_owned(),
                    None => String::new(),
                };

                let Some(mut val) = parsed.num else {
                    // Keep controllable headers and stopped fans whose LHM Value is "-" / "N/A".
                    if is_control_leaf && id.starts_with('/') {
                        self.out.unreadable_controls.push(UnreadableControl {
                            id,
                            name,
                            hardware: Arc::clone(self.hw_name),
                            hw_kind: self.hw_kind,
                        });
                    } else if is_fan_leaf && id.starts_with('/') {
                        self.out.unreadable_fans.push(UnreadableFan { id, name });
                    }
                    return Ok(());
                };

                if matches!(st.as_ref(), "temperature" | "temperatures") && parsed.is_fahrenheit {
                    val = (val - 32.0) * (5.0 / 9.0);
                } else if st.as_ref() == "throughput" {
                    val *= parsed.throughput_mult;
                }
                let unit = Cow::Borrowed(sensor_unit(st.as_ref()));
                self.out.readings.push(SensorReading {
                    id,
                    name,
                    hardware: Arc::clone(self.hw_name),
                    hw_kind: Cow::Borrowed(self.hw_kind),
                    sensor_type: st,
                    unit,
                    value: val,
                });
                Ok(())
            }
        }

        deserializer.deserialize_map(NodeVisitor {
            hw_kind: self.hw_kind,
            hw_name: self.hw_name,
            group: self.group,
            is_root: self.is_root,
            out: self.out,
        })
    }
}

const SILICON_TEMP_SANITY_RANGE_C: std::ops::RangeInclusive<f32> = 1.0..=150.0;

#[derive(Clone, Copy)]
struct BestPick {
    rank: u8,
    val: f32,
    found: bool,
}

impl BestPick {
    const fn new() -> Self {
        Self {
            rank: u8::MAX,
            val: f32::NEG_INFINITY,
            found: false,
        }
    }

    #[inline]
    fn consider(&mut self, name: &str, value: f32, prefer: &[&str]) {
        if self.consider_strict(name, value, prefer) {
            return;
        }
        if self.rank == u8::MAX
            && (!self.found || value.total_cmp(&self.val) != std::cmp::Ordering::Less)
        {
            self.val = value;
            self.found = true;
        }
    }

    /// Matches only sensors whose name contains one of `prefer` (never falls back to unrelated
    /// sensors of the same type). Ties at the same rank resolve to the higher value so multi-CCD
    /// CPUs, multi-GPU workstations, and multi-NVMe systems always report the hottest active die.
    #[inline]
    fn consider_strict(&mut self, name: &str, value: f32, prefer: &[&str]) -> bool {
        for (idx, word) in prefer.iter().enumerate() {
            let idx_u8 = idx as u8;
            if idx_u8 > self.rank {
                break;
            }
            if contains_ascii_icase(name, word) {
                if idx_u8 < self.rank
                    || (idx_u8 == self.rank
                        && (!self.found
                            || value.total_cmp(&self.val) == std::cmp::Ordering::Greater))
                {
                    self.rank = idx_u8;
                    self.val = value;
                    self.found = true;
                }
                return true;
            }
        }
        false
    }

    #[inline]
    fn get(self) -> Option<f32> {
        self.found.then_some(self.val)
    }
}

#[derive(Clone, Copy)]
struct GpuPicks {
    load: BestPick,
    power: BestPick,
}

impl GpuPicks {
    const fn new() -> Self {
        Self {
            load: BestPick::new(),
            power: BestPick::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LhmRole {
    Cpu,
    Gpu,
    Hotspot,
    Coolant,
}

impl LhmRole {
    fn safety_limit(self) -> f32 {
        use crate::fans::{SAFETY_CORE_TEMP_C, SAFETY_HOTSPOT_TEMP_C, SAFETY_LIQUID_TEMP_C};
        match self {
            Self::Cpu | Self::Gpu => SAFETY_CORE_TEMP_C,
            Self::Hotspot => SAFETY_HOTSPOT_TEMP_C,
            Self::Coolant => SAFETY_LIQUID_TEMP_C,
        }
    }
}

/// Limits and remaining headroom have temperature units but are not
/// measurements of how hot the device is. Keep them out of fan control.
fn temperature_reference(name: &str) -> bool {
    ["tjmax", "tj max", "tj. max", "tj-max", "distance", "headroom", "margin", "limit"]
        .iter()
        .any(|word| contains_ascii_icase(name, word))
}

fn lhm_thermal_rank(r: &SensorReading) -> Option<(LhmRole, usize)> {
    if !r.sensor_type.contains("temperature") || temperature_reference(&r.name) {
        return None;
    }
    let matches = |words: &[&str]| words.iter().position(|word| contains_ascii_icase(&r.name, word));
    let silicon = SILICON_TEMP_SANITY_RANGE_C.contains(&r.value);
    match r.hw_kind.as_ref() {
        "cpu" if silicon => {
            let rank = matches(&["tctl/tdie", "tdie", "package", "core max", "core average"]);
            Some((LhmRole::Cpu, rank.unwrap_or(usize::MAX)))
        }
        "gpu" | "igpu" if silicon => {
            if matches(&["memory", "vram", "gddr", "vrm", "vr "]).is_some() {
                return None;
            }
            if let Some(rank) = matches(&["hot spot", "hotspot", "hot-spot", "hot_spot", "junction"]) {
                Some((LhmRole::Hotspot, rank))
            } else {
                let rank = matches(&["gpu core", "edge", "core"]);
                Some((LhmRole::Gpu, rank.unwrap_or(usize::MAX)))
            }
        }
        "cpu" | "gpu" | "igpu" | "storage" | "network" | "memory" => None,
        _ if (5.0..=85.0).contains(&r.value)
            && matches(&["liquid", "coolant", "water"]).is_some() => Some((LhmRole::Coolant, 0)),
        _ => None,
    }
}

/// LHM identifies physical devices by the path before /temperature/N.
/// Coolant inlets and outlets are independent probes on the same device.
fn lhm_device_path(id: &str) -> Option<&str> {
    let (parent, index) = id.rsplit_once('/')?;
    let (device, kind) = parent.rsplit_once('/')?;
    (id.len() <= 200
        && !id.chars().any(char::is_control)
        && device.starts_with('/') && device.len() > 1
        && kind.eq_ignore_ascii_case("temperature")
        && !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
        .then_some(device)
}

fn lhm_peer_id(r: &SensorReading, role: LhmRole) -> String {
    if let Some(device) = lhm_device_path(&r.id) {
        return if role == LhmRole::Coolant { r.id.as_str() } else { device }.to_ascii_lowercase();
    }
    // Legacy monitors can lack paths. Rank by hardware name for display
    // without treating the synthetic label as a durable identity.
    format!("legacy:{}", r.hardware)
}

/// A preferred label on one GPU or socket must not mask another device
/// whose driver calls its primary temperature by a different name.
fn lhm_temperatures(readings: &[SensorReading]) -> impl Iterator<Item = (LhmRole, &SensorReading, bool)> {
    let mut discrete = [false; 4];
    let mut peers = BTreeMap::new();
    for r in readings {
        let Some((role, rank)) = lhm_thermal_rank(r) else { continue };
        discrete[role as usize] |= r.hw_kind == "gpu";
        let best = peers.entry((role, lhm_peer_id(r, role))).or_insert((rank, r));
        if rank < best.0 || (rank == best.0 && r.value > best.1.value) {
            *best = (rank, r);
        }
    }
    // Load or power from a sleeping adapter is not a temperature. Decide
    // separately for core and hotspot, after ranking within each device.
    peers.into_iter().map(move |((role, _), (_, r))| {
        let preferred = r.hw_kind != "igpu" || !discrete[role as usize];
        (role, r, preferred)
    })
}

#[inline]
fn decode_hex_nibble(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some((b - b'0') as u32),
        b'a'..=b'f' => Some((b - b'a' + 10) as u32),
        b'A'..=b'F' => Some((b - b'A' + 10) as u32),
        _ => None,
    }
}

/// Decodes JSON backslash escapes (including `\uXXXX` BMP codepoints) into `scratch`.
/// Bails with `Err(())` on invalid escapes, surrogate pairs, or values exceeding `scratch.len()`,
/// allowing `parse_lhm_bytes` to fall back cleanly to `serde_json`.
#[inline]
fn decode_json_value_escapes<'b>(
    raw: &'b [u8],
    scratch: &'b mut [u8; 128],
) -> Result<&'b [u8], ()> {
    let mut out_len = 0usize;
    let mut i = 0usize;
    while i < raw.len() {
        let c = raw[i];
        if c != b'\\' {
            if out_len >= scratch.len() {
                return Err(());
            }
            scratch[out_len] = c;
            out_len += 1;
            i += 1;
            continue;
        }
        if i + 1 >= raw.len() {
            return Err(());
        }
        match raw[i + 1] {
            b'"' | b'\\' | b'/' => {
                if out_len >= scratch.len() {
                    return Err(());
                }
                scratch[out_len] = raw[i + 1];
                out_len += 1;
                i += 2;
            }
            b'b' => {
                if out_len >= scratch.len() {
                    return Err(());
                }
                scratch[out_len] = 0x08;
                out_len += 1;
                i += 2;
            }
            b'f' => {
                if out_len >= scratch.len() {
                    return Err(());
                }
                scratch[out_len] = 0x0C;
                out_len += 1;
                i += 2;
            }
            b'n' => {
                if out_len >= scratch.len() {
                    return Err(());
                }
                scratch[out_len] = b'\n';
                out_len += 1;
                i += 2;
            }
            b'r' => {
                if out_len >= scratch.len() {
                    return Err(());
                }
                scratch[out_len] = b'\r';
                out_len += 1;
                i += 2;
            }
            b't' => {
                if out_len >= scratch.len() {
                    return Err(());
                }
                scratch[out_len] = b'\t';
                out_len += 1;
                i += 2;
            }
            b'u' => {
                if i + 6 > raw.len() {
                    return Err(());
                }
                let h0 = decode_hex_nibble(raw[i + 2]).ok_or(())?;
                let h1 = decode_hex_nibble(raw[i + 3]).ok_or(())?;
                let h2 = decode_hex_nibble(raw[i + 4]).ok_or(())?;
                let h3 = decode_hex_nibble(raw[i + 5]).ok_or(())?;
                let code = (h0 << 12) | (h1 << 8) | (h2 << 4) | h3;
                let ch = char::from_u32(code).ok_or(())?;
                let needed = ch.len_utf8();
                if out_len + needed > scratch.len() {
                    return Err(());
                }
                ch.encode_utf8(&mut scratch[out_len..out_len + needed]);
                out_len += needed;
                i += 6;
            }
            _ => return Err(()),
        }
    }
    Ok(&scratch[..out_len])
}
/// Handles unescaped keys/fields and raw `"Value"` strings (including `\u00b0C`/`\u00b0F` escapes)
/// directly in place with zero intermediate serde state, falling back cleanly to `LhmNodeSeed`
/// whenever a non-`Value` string contains backslash escapes or unexpected structure.
struct FastLhmParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> FastLhmParser<'a> {
    #[inline(always)]
    fn skip_ws(&mut self) {
        let b = self.bytes;
        let mut p = self.pos;
        while p < b.len() && b[p] <= b' ' {
            match b[p] {
                b' ' | b'\n' | b'\r' | b'\t' => p += 1,
                _ => break,
            }
        }
        self.pos = p;
    }

    /// Scans a JSON string starting at `self.bytes[self.pos] == b'"'`.
    /// Returns `(raw_inner_bytes, had_backslash_escape)`.
    #[inline(always)]
    fn scan_string_raw(&mut self) -> Result<(&'a [u8], bool), ()> {
        let b = self.bytes;
        let mut p = self.pos;
        if p >= b.len() || b[p] != b'"' {
            return Err(());
        }
        p += 1;
        let start = p;
        let mut escaped = false;
        while p < b.len() {
            let c = b[p];
            if c == b'"' {
                self.pos = p + 1;
                return Ok((&b[start..p], escaped));
            }
            if c == b'\\' {
                escaped = true;
                p += 2;
                if p > b.len() {
                    return Err(());
                }
                continue;
            }
            if c < 0x20 {
                return Err(());
            }
            p += 1;
        }
        Err(())
    }

    /// Scans an optional string (`"..."` or `null`), bailing to serde fallback if escaped.
    #[inline(always)]
    fn parse_opt_unescaped_str(&mut self) -> Result<Option<&'a str>, ()> {
        self.skip_ws();
        let b = self.bytes;
        if self.pos >= b.len() {
            return Err(());
        }
        if b[self.pos] == b'"' {
            let (raw, escaped) = self.scan_string_raw()?;
            if escaped {
                return Err(());
            }
            // SAFETY: Whole input was validated UTF-8 and quotes `b'"'` are ASCII boundaries.
            Ok(Some(unsafe { std::str::from_utf8_unchecked(raw) }))
        } else if b[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(None)
        } else {
            Err(())
        }
    }

    #[inline(always)]
    fn parse_lhm_value(&mut self) -> Result<ParsedLhmValue, ()> {
        self.skip_ws();
        let b = self.bytes;
        if self.pos >= b.len() {
            return Err(());
        }
        if b[self.pos] == b'"' {
            let (raw, escaped) = self.scan_string_raw()?;
            let mut scratch = [0u8; 128];
            let decoded = if escaped {
                decode_json_value_escapes(raw, &mut scratch)?
            } else {
                raw
            };
            Ok(ParsedLhmValue {
                num: parse_number_bytes(decoded),
                throughput_mult: throughput_multiplier_bytes(decoded),
                is_fahrenheit: value_is_fahrenheit_bytes(decoded),
            })
        } else if b[self.pos..].starts_with(b"null") {
            self.pos += 4;
            Ok(ParsedLhmValue {
                num: None,
                throughput_mult: 1.0,
                is_fahrenheit: false,
            })
        } else {
            Err(())
        }
    }

    /// Fast raw byte skip for ignored JSON values (`Min`, `Max`, `id`, `RawMin`, `RawMax`, etc.).
    #[inline]
    fn skip_value(&mut self) -> Result<(), ()> {
        self.skip_ws();
        let b = self.bytes;
        if self.pos >= b.len() {
            return Err(());
        }
        match b[self.pos] {
            b'"' => {
                let _ = self.scan_string_raw()?;
                Ok(())
            }
            b'{' | b'[' => {
                let mut depth = 0u32;
                let mut p = self.pos;
                while p < b.len() {
                    match b[p] {
                        b'"' => {
                            p += 1;
                            while p < b.len() {
                                let c = b[p];
                                if c == b'"' {
                                    p += 1;
                                    break;
                                }
                                if c == b'\\' {
                                    p += 2;
                                    if p > b.len() {
                                        return Err(());
                                    }
                                    continue;
                                }
                                p += 1;
                            }
                        }
                        b'{' | b'[' => {
                            depth += 1;
                            p += 1;
                        }
                        b'}' | b']' => {
                            depth -= 1;
                            p += 1;
                            if depth == 0 {
                                self.pos = p;
                                return Ok(());
                            }
                        }
                        _ => p += 1,
                    }
                }
                Err(())
            }
            b't' => {
                if b[self.pos..].starts_with(b"true") {
                    self.pos += 4;
                    Ok(())
                } else {
                    Err(())
                }
            }
            b'f' => {
                if b[self.pos..].starts_with(b"false") {
                    self.pos += 5;
                    Ok(())
                } else {
                    Err(())
                }
            }
            b'n' => {
                if b[self.pos..].starts_with(b"null") {
                    self.pos += 4;
                    Ok(())
                } else {
                    Err(())
                }
            }
            b'-' | b'0'..=b'9' => {
                let mut p = self.pos + 1;
                while p < b.len() {
                    match b[p] {
                        b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-' => p += 1,
                        _ => break,
                    }
                }
                self.pos = p;
                Ok(())
            }
            _ => Err(()),
        }
    }

    fn parse_children(
        &mut self,
        hw_kind: &'static str,
        hw_name: &Arc<str>,
        group: &str,
        out: &mut LhmParseOutput,
        depth: usize,
    ) -> Result<usize, ()> {
        if depth > 48 {
            return Err(());
        }
        self.skip_ws();
        let b = self.bytes;
        if self.pos >= b.len() {
            return Err(());
        }
        if b[self.pos..].starts_with(b"null") {
            self.pos += 4;
            return Ok(0);
        }
        if b[self.pos] != b'[' {
            return Err(());
        }
        self.pos += 1;
        self.skip_ws();
        if self.pos < b.len() && b[self.pos] == b']' {
            self.pos += 1;
            return Ok(0);
        }
        let mut count = 0usize;
        loop {
            self.parse_node(hw_kind, hw_name, group, false, out, depth + 1)?;
            count += 1;
            self.skip_ws();
            if self.pos >= b.len() {
                return Err(());
            }
            match b[self.pos] {
                b',' => {
                    self.pos += 1;
                }
                b']' => {
                    self.pos += 1;
                    return Ok(count);
                }
                _ => return Err(()),
            }
        }
    }

    fn parse_node(
        &mut self,
        hw_kind: &'static str,
        hw_name: &Arc<str>,
        group: &str,
        is_root: bool,
        out: &mut LhmParseOutput,
        depth: usize,
    ) -> Result<(), ()> {
        self.skip_ws();
        let b = self.bytes;
        if self.pos >= b.len() || b[self.pos] != b'{' {
            return Err(());
        }
        self.pos += 1;
        self.skip_ws();

        let mut text: Option<&'a str> = None;
        let mut hardware_id: Option<&'a str> = None;
        let mut image_url: Option<&'a str> = None;
        let mut sensor_id: Option<&'a str> = None;
        let mut sensor_type: Option<Cow<'static, str>> = None;
        let mut value: Option<ParsedLhmValue> = None;
        let mut child_count = 0usize;
        let mut children_range: Option<(usize, usize)> = None;
        let mut ctrl_children_range: Option<(usize, usize)> = None;
        let mut passed_kind: &'static str = hw_kind;
        let mut passed_used_self_hw = true;
        let mut late_hw_field = false;

        if self.pos < b.len() && b[self.pos] == b'}' {
            self.pos += 1;
            return Ok(());
        }

        loop {
            self.skip_ws();
            let (key, escaped) = self.scan_string_raw()?;
            if escaped {
                return Err(());
            }
            self.skip_ws();
            if self.pos >= b.len() || b[self.pos] != b':' {
                return Err(());
            }
            self.pos += 1;

            // Match the 7 LHM keys by length + first byte (nearly branch-free).
            match (key.len(), key.first().copied().unwrap_or(0)) {
                (4, b'T') if key == b"Text" => {
                    text = self.parse_opt_unescaped_str()?;
                    if children_range.is_some() {
                        late_hw_field = true;
                    }
                }
                (4, b'T') if key == b"Type" => {
                    sensor_type = self
                        .parse_opt_unescaped_str()?
                        .filter(|s| !s.is_empty())
                        .map(canonical_sensor_type);
                }
                (5, b'V') if key == b"Value" => {
                    value = Some(self.parse_lhm_value()?);
                }
                (8, b'S') if key == b"SensorId" => {
                    sensor_id = self.parse_opt_unescaped_str()?;
                }
                (8, b'I') if key == b"ImageURL" => {
                    image_url = self.parse_opt_unescaped_str()?;
                    if children_range.is_some() {
                        late_hw_field = true;
                    }
                }
                (8, b'C') if key == b"Children" => {
                    let cur_text = text.unwrap_or("");
                    let hid = hardware_id.unwrap_or("");
                    let img = image_url.unwrap_or("");
                    let mut owned_hw_arc: Option<Arc<str>> = None;
                    let (cur_hw, cur_name): (&'static str, &Arc<str>) =
                        if let Some(kind) = classify_hw_fields(hid, img, cur_text) {
                            passed_kind = kind;
                            passed_used_self_hw = false;
                            if cur_text == hw_name.as_ref() {
                                (kind, hw_name)
                            } else {
                                (kind, owned_hw_arc.insert(Arc::from(cur_text)))
                            }
                        } else {
                            passed_kind = hw_kind;
                            passed_used_self_hw = true;
                            (hw_kind, hw_name)
                        };
                    let child_group = if !is_root && hardware_id.is_none() {
                        text.unwrap_or(group)
                    } else {
                        group
                    };
                    let start = out.readings.len();
                    let ctrl_start = out.unreadable_controls.len();
                    let n = self.parse_children(cur_hw, cur_name, child_group, out, depth)?;
                    child_count += n;
                    if n > 0 {
                        children_range = Some((start, out.readings.len()));
                        ctrl_children_range = Some((ctrl_start, out.unreadable_controls.len()));
                    }
                }
                (10, b'H') if key == b"HardwareId" => {
                    hardware_id = self.parse_opt_unescaped_str()?;
                    if children_range.is_some() {
                        late_hw_field = true;
                    }
                }
                _ => {
                    self.skip_value()?;
                }
            }

            self.skip_ws();
            if self.pos >= b.len() {
                return Err(());
            }
            match b[self.pos] {
                b',' => {
                    self.pos += 1;
                }
                b'}' => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(()),
            }
        }

        if child_count > 0 {
            if late_hw_field
                && let Some((start, end)) = children_range
            {
                let cur_text = text.unwrap_or("");
                let hid = hardware_id.unwrap_or("");
                let img = image_url.unwrap_or("");
                let prev_name = if passed_used_self_hw {
                    hw_name.as_ref()
                } else {
                    ""
                };
                if let Some(kind) = classify_hw_fields(hid, img, cur_text)
                    && (kind != passed_kind || cur_text != prev_name)
                {
                    let new_hw: Arc<str> = Arc::from(cur_text);
                    for r in &mut out.readings[start..end] {
                        if r.hw_kind.as_ref() == passed_kind
                            && (r.hardware.as_ref() == prev_name || r.hardware.is_empty())
                        {
                            r.hw_kind = Cow::Borrowed(kind);
                            r.hardware = Arc::clone(&new_hw);
                        }
                    }
                    if let Some((cstart, cend)) = ctrl_children_range {
                        for c in &mut out.unreadable_controls[cstart..cend] {
                            if c.hw_kind == passed_kind
                                && (c.hardware.as_ref() == prev_name || c.hardware.is_empty())
                            {
                                c.hw_kind = kind;
                                c.hardware = Arc::clone(&new_hw);
                            }
                        }
                    }
                }
            }
            return Ok(());
        }

        let st = sensor_type.unwrap_or_else(|| canonical_sensor_type(group));
        let is_control_leaf = matches!(st.as_ref(), "control" | "controls");
        let is_fan_leaf = matches!(st.as_ref(), "fan" | "fans");

        let parsed = match value {
            Some(p) => p,
            None if (is_control_leaf || is_fan_leaf)
                && sensor_id.is_some_and(|s| !s.is_empty()) =>
            {
                ParsedLhmValue {
                    num: None,
                    throughput_mult: 1.0,
                    is_fahrenheit: false,
                }
            }
            None => return Ok(()),
        };

        let id = match sensor_id {
            Some(s) if !s.is_empty() => s.to_owned(),
            _ => format!("{}/{}/{}", hw_name, group, text.unwrap_or("")),
        };
        let name = text.map(str::to_owned).unwrap_or_default();

        let Some(mut val) = parsed.num else {
            if is_control_leaf && id.starts_with('/') {
                out.unreadable_controls.push(UnreadableControl {
                    id,
                    name,
                    hardware: Arc::clone(hw_name),
                    hw_kind,
                });
            } else if is_fan_leaf && id.starts_with('/') {
                out.unreadable_fans.push(UnreadableFan { id, name });
            }
            return Ok(());
        };

        if matches!(st.as_ref(), "temperature" | "temperatures") && parsed.is_fahrenheit {
            val = (val - 32.0) * (5.0 / 9.0);
        } else if st.as_ref() == "throughput" {
            val *= parsed.throughput_mult;
        }
        let unit = Cow::Borrowed(sensor_unit(st.as_ref()));
        out.readings.push(SensorReading {
            id,
            name,
            hardware: Arc::clone(hw_name),
            hw_kind: Cow::Borrowed(hw_kind),
            sensor_type: st,
            unit,
            value: val,
        });
        Ok(())
    }
}

fn parse_lhm_fast(json_bytes: &[u8]) -> Result<LhmParseOutput, ()> {
    // One SIMD-accelerated UTF-8 check upfront guarantees all unescaped string slices are UTF-8.
    let _ = std::str::from_utf8(json_bytes).map_err(|_| ())?;
    let mut parsed = LhmParseOutput {
        readings: Vec::with_capacity(280),
        unreadable_controls: Vec::new(),
        unreadable_fans: Vec::new(),
    };
    let mut parser = FastLhmParser {
        bytes: json_bytes,
        pos: 0,
    };
    parser.parse_node("other", empty_arc_str(), "", true, &mut parsed, 0)?;
    parser.skip_ws();
    if parser.pos != json_bytes.len() {
        return Err(());
    }
    Ok(parsed)
}

/// Parses raw LibreHardwareMonitor `/data.json` bytes directly via a zero-copy byte scanner
/// (with streaming `serde_json` fallback for escaped hardware/sensor names), then extracts all
/// telemetry and fan channels in a single pass.
pub fn parse_lhm_bytes(json_bytes: &[u8]) -> Option<SensorSnapshot> {
    if let Ok(parsed) = parse_lhm_fast(json_bytes) {
        return Some(finalize_lhm_snapshot(parsed));
    }
    let mut parsed = LhmParseOutput {
        readings: Vec::with_capacity(280),
        unreadable_controls: Vec::new(),
        unreadable_fans: Vec::new(),
    };
    let mut de = serde_json::Deserializer::from_slice(json_bytes);
    LhmNodeSeed {
        hw_kind: "other",
        hw_name: empty_arc_str(),
        group: "",
        is_root: true,
        out: &mut parsed,
    }
    .deserialize(&mut de)
    .ok()?;
    Some(finalize_lhm_snapshot(parsed))
}

struct SmallIndexList {
    inline: [usize; 32],
    len: usize,
    overflow: Vec<usize>,
}

impl SmallIndexList {
    #[inline]
    const fn new() -> Self {
        Self {
            inline: [0; 32],
            len: 0,
            overflow: Vec::new(),
        }
    }

    #[inline]
    fn push(&mut self, idx: usize) {
        if self.len < self.inline.len() {
            self.inline[self.len] = idx;
            self.len += 1;
        } else {
            self.overflow.push(idx);
        }
    }

    #[inline]
    fn total_len(&self) -> usize {
        self.len + self.overflow.len()
    }

    #[inline]
    fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.inline[..self.len]
            .iter()
            .chain(self.overflow.iter())
            .copied()
    }
}

fn finalize_lhm_snapshot(parsed: LhmParseOutput) -> SensorSnapshot {
    let LhmParseOutput {
        readings: flat,
        unreadable_controls,
        unreadable_fans,
    } = parsed;

    let mut has_discrete_gpu = false;
    let mut cpu_name_idx: Option<usize> = None;
    let mut gpu_name_idx: Option<usize> = None;
    let mut igpu_name_idx: Option<usize> = None;

    let mut cpu_load = BestPick::new();
    let mut cpu_power = BestPick::new();
    let mut dgpu = GpuPicks::new();
    let mut igpu = GpuPicks::new();
    let mut ssd_temp = BestPick::new();
    let mut net_down_max: Option<f32> = None;
    let mut net_up_max: Option<f32> = None;

    let mut fan_indices = SmallIndexList::new();
    let mut control_indices = SmallIndexList::new();

    for (i, r) in flat.iter().enumerate() {
        let st = r.sensor_type.as_ref();
        let (is_temp, is_load, is_power, is_throughput, is_fan, is_control) = match st {
            "temperature" | "temperatures" => (true, false, false, false, false, false),
            "load" => (false, true, false, false, false, false),
            "power" | "powers" => (false, false, true, false, false, false),
            "throughput" => (false, false, false, true, false, false),
            "fan" | "fans" => (false, false, false, false, true, false),
            "control" | "controls" => (false, false, false, false, false, true),
            "clock" | "voltage" | "data" | "smalldata" | "level" | "flow" | "current"
            | "frequency" | "factor" => (false, false, false, false, false, false),
            _ => (
                st.contains("temperature"),
                st.contains("load"),
                st.contains("power"),
                st.contains("throughput"),
                false,
                false,
            ),
        };

        let hw_kind = r.hw_kind.as_ref();
        match hw_kind {
            "cpu" => {
                if cpu_name_idx.is_none() && !r.hardware.is_empty() {
                    cpu_name_idx = Some(i);
                }
                if is_load {
                    cpu_load.consider(&r.name, r.value, &["total"]);
                } else if is_power {
                    cpu_power.consider(&r.name, r.value, &["package"]);
                }
            }
            "gpu" => {
                has_discrete_gpu = true;
                if gpu_name_idx.is_none() && !r.hardware.is_empty() {
                    gpu_name_idx = Some(i);
                }
                if is_load {
                    dgpu.load
                        .consider(&r.name, r.value, &["gpu core", "core", "d3d 3d"]);
                } else if is_power {
                    dgpu.power.consider(
                        &r.name,
                        r.value,
                        &["gpu package", "gpu power", "board power", "package", "total"],
                    );
                }
            }
            "igpu" => {
                if igpu_name_idx.is_none() && !r.hardware.is_empty() {
                    igpu_name_idx = Some(i);
                }
                if is_load {
                    igpu.load
                        .consider(&r.name, r.value, &["gpu core", "core", "d3d 3d"]);
                } else if is_power {
                    igpu.power.consider(
                        &r.name,
                        r.value,
                        &["gpu package", "gpu power", "board power", "package", "total"],
                    );
                }
            }
            "storage" => {
                if is_temp {
                    ssd_temp.consider(&r.name, r.value, &["composite", "temperature"]);
                }
            }
            "network" if is_throughput && r.value.is_finite() => {
                // Pick the most active NIC, including when the first one is idle.
                if contains_ascii_icase(&r.name, "download") {
                    net_down_max = Some(net_down_max.map_or(r.value, |cur| cur.max(r.value)));
                } else if contains_ascii_icase(&r.name, "upload") {
                    net_up_max = Some(net_up_max.map_or(r.value, |cur| cur.max(r.value)));
                }
            }
            _ => {}
        }

        if is_fan {
            fan_indices.push(i);
        } else if is_control
            && !matches!(hw_kind, "gpu" | "igpu")
            && !contains_ascii_icase(&r.id, "/gpu")
        {
            control_indices.push(i);
        }
    }

    let mut hottest: [Option<&SensorReading>; 4] = [None; 4];
    for (role, reading, preferred) in lhm_temperatures(&flat) {
        if !preferred && reading.value < role.safety_limit() {
            continue;
        }
        let current = &mut hottest[role as usize];
        if current.is_none_or(|prev| reading.value > prev.value) {
            *current = Some(reading);
        }
    }
    let [cpu_temp, gpu_temp, hotspot, liquid] = hottest;
    let discrete = gpu_temp.or(hotspot).map_or(has_discrete_gpu, |r| r.hw_kind == "gpu");
    let (gpu, gpu_idx) = if discrete { (dgpu, gpu_name_idx) } else { (igpu, igpu_name_idx) };
    let mut snap = SensorSnapshot {
        cpu_name: cpu_temp.filter(|r| !r.hardware.is_empty())
            .or_else(|| cpu_name_idx.map(|i| &flat[i]))
            .map(|r| r.hardware.to_string())
            .unwrap_or_else(|| "Processor".to_string()),
        gpu_name: gpu_temp.filter(|r| !r.hardware.is_empty())
            .or_else(|| gpu_idx.map(|i| &flat[i]))
            .map(|r| r.hardware.to_string())
            .unwrap_or_else(|| "Graphics".to_string()),
        cpu_temp: cpu_temp.map(|r| r.value),
        cpu_load: cpu_load.get().unwrap_or(0.0),
        cpu_power_w: cpu_power.get(),
        gpu_temp: gpu_temp.map(|r| r.value),
        gpu_hotspot: hotspot.map(|r| r.value),
        gpu_load: gpu.load.get().unwrap_or(0.0),
        gpu_power_w: gpu.power.get(),
        liquid_temp: liquid.map(|r| r.value),
        ssd_temp: ssd_temp.get(),
        net_down_bps: net_down_max,
        net_up_bps: net_up_max,
        ..SensorSnapshot::default()
    };

    snap.total_power_w = match (snap.cpu_power_w, snap.gpu_power_w) {
        (Some(c), Some(g)) => Some(c + g + 30.0),
        (Some(c), None) => Some(c),
        (None, Some(g)) => Some(g),
        (None, None) => None,
    };

    // LHM controllable fan/pump channels (excluding GPU fans), including headers whose current
    // BIOS duty reads as "-" / "N/A", and pairing stopped fans whose RPM reads as "-" / "N/A".
    snap.lhm_fan_channels
        .reserve(control_indices.total_len() + unreadable_controls.len());

    let pair_fan = |ctrl_id: &str, ctrl_name: &str| {
        use crate::lhm_control::{control_is_pump, control_matches_fan_id};
        let pair = fan_indices
            .iter()
            .map(|fi| &flat[fi])
            .find(|f| control_matches_fan_id(ctrl_id, &f.id))
            .map(|f| (&f.id, &f.name, f.value.round().clamp(0.0, u16::MAX as f32) as u16))
            .or_else(|| {
                unreadable_fans.iter()
                    .find(|f| control_matches_fan_id(ctrl_id, &f.id))
                    .map(|f| (&f.id, &f.name, 0))
            });
        let is_pump = control_is_pump(ctrl_name, pair.map(|(_, name, _)| name.as_str()))?;
        Some((pair.map(|(id, _, _)| id.clone()), pair.map(|(_, _, rpm)| rpm), is_pump))
    };

    for ci in control_indices.iter() {
        let r = &flat[ci];
        let Some((fan_id, rpm, is_pump)) = pair_fan(&r.id, &r.name) else {
            continue;
        };
        snap.lhm_fan_channels.push(LhmFanReading {
            id: r.id.clone(),
            name: r.name.clone(),
            hardware: r.hardware.to_string(),
            fan_id,
            rpm,
            duty: Some(r.value),
            is_pump,
        });
    }
    for uc in unreadable_controls {
        if matches!(uc.hw_kind, "gpu" | "igpu") || contains_ascii_icase(&uc.id, "/gpu") {
            continue;
        }
        let Some((fan_id, rpm, is_pump)) = pair_fan(&uc.id, &uc.name) else {
            continue;
        };
        snap.lhm_fan_channels.push(LhmFanReading {
            id: uc.id,
            name: uc.name,
            hardware: uc.hardware.to_string(),
            fan_id,
            rpm,
            duty: None,
            is_pump,
        });
    }

    snap.readings = flat;
    snap
}

#[cfg(test)]
mod tests {

    #[test]
    fn lhm_channel_parsers_agree_on_pumps_lights_and_manual_headers() {
        use crate::lhm_control::{ChannelMode, can_auto_enroll, parse_lhm_fan_channels};
        use std::collections::BTreeMap;

        let mut children = Vec::new();
        let mut configured = BTreeMap::new();
        for (i, (name, value, tach)) in [
            ("AIO", "50 %", None),
            ("Fan #2", "50 %", Some(("Pompe à eau", "2200 RPM"))),
            ("AIO Fan 1", "40 %", Some(("Radiator Fan", "900 RPM"))),
            ("Header 3", "-", None),
            ("Fan 5", "-", Some(("Wasserpumpe", "-"))),
            ("CPU_FAN", "-", None),
            ("RGB LED", "66 %", None),
            ("Backlight", "-", None),
            ("Voltage", "12 %", Some(("Fan 8", "1100 RPM"))),
            ("LED brightness", "-", Some(("Fan 9", "-"))),
            ("Control 10", "15 %", Some(("Bomba de agua", "900 RPM"))),
        ].into_iter().enumerate() {
            let id = format!("/lpc/test/control/{i}");
            configured.insert(id.clone(), ChannelMode::Curve);
            children.push(serde_json::json!({
                "SensorId": id, "Text": name, "Type": "Control", "Value": value,
            }));
            if let Some((label, rpm)) = tach {
                children.push(serde_json::json!({
                    "SensorId": format!("/lpc/test/fan/{i}"), "Text": label, "Type": "Fan", "Value": rpm,
                }));
            }
        }
        let tree = serde_json::json!({
            "Text": "Computer",
            "Children": [{"Text": "AIO Cooler", "HardwareId": "/lpc/test", "Children": children}],
        });
        let channels = parse_lhm_fan_channels(&tree, &configured);
        let expected = [
            ("AIO", true, false), ("Fan #2", true, false), ("AIO Fan 1", false, true),
            ("Header 3", false, false), ("Fan 5", true, false), ("CPU_FAN", false, true),
            ("Control 10", true, false),
        ];
        assert_eq!(channels.len(), expected.len(), "{channels:?}");
        let json = tree.to_string();
        for body in [&json, &json.replace("Computer", "Compu\\u0074er")] {
            let snapshot = parse_lhm_bytes(body.as_bytes()).unwrap();
            assert_eq!(snapshot.lhm_fan_channels.len(), expected.len());
            for (name, pump, eligible) in expected {
                let plain = channels.iter().find(|c| c.name == name).unwrap();
                let live = snapshot.lhm_fan_channels.iter().find(|c| c.name == name).unwrap();
                assert_eq!(plain.mode, ChannelMode::Curve, "{name}");
                assert_eq!(plain.id, live.id);
                assert_eq!(plain.is_pump, pump, "{name}");
                assert_eq!(live.is_pump, pump, "{name}");
                assert_eq!(can_auto_enroll(&live.name, live.is_pump), eligible, "{name}");
            }
        }
    }

    #[test]
    fn bounded_read_rejects_oversized_and_dripping_responses() {
        use std::io::Write as _;
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            // First client: more bytes than the cap. Second: drips bytes and never closes.
            let (mut a, _) = listener.accept().unwrap();
            let _ = a.write_all(&[b'x'; 4096]);
            drop(a);
            let (mut b, _) = listener.accept().unwrap();
            for _ in 0..40 {
                if b.write_all(b"y").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let mut buf = Vec::new();
        let err = read_to_end_bounded(&mut s, &mut buf, 1024, Instant::now() + Duration::from_secs(2))
            .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let mut buf = Vec::new();
        let started = Instant::now();
        let err = read_to_end_bounded(
            &mut s,
            &mut buf,
            1 << 20,
            Instant::now() + Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(matches!(
            err.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(s);
        server.join().unwrap();
    }
    use super::*;

    #[test]
    fn parses_lhm_cpu_gpu_ssd_net_and_fan_channels() {
        let json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 7 7800X3D",
                    "HardwareId": "/amdcpu/0",
                    "Children": [
                        { "SensorId": "/amdcpu/0/temperature/2", "Text": "Core (Tctl/Tdie)", "Type": "Temperature", "Value": "62,5 °C" },
                        { "SensorId": "/amdcpu/0/power/0", "Text": "Package", "Type": "Power", "Value": "54.2 W" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 4080",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "51.0 °C" },
                        { "SensorId": "/gpu-nvidia/0/temperature/2", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "63.4 °C" },
                        { "SensorId": "/gpu-nvidia/0/power/0", "Text": "GPU Package", "Type": "Power", "Value": "145.0 W" }
                    ]
                },
                {
                    "Text": "Samsung 990 PRO",
                    "HardwareId": "/nvme/0",
                    "Children": [
                        { "SensorId": "/nvme/0/temperature/0", "Text": "Composite Temperature", "Type": "Temperature", "Value": "41.0 °C" }
                    ]
                },
                {
                    "Text": "Ethernet",
                    "HardwareId": "/nic/0",
                    "Children": [
                        { "SensorId": "/nic/0/throughput/7", "Text": "Download Speed", "Type": "Throughput", "Value": "2.5 MB/s" }
                    ]
                },
                {
                    "Text": "Nuvoton NCT6798D",
                    "HardwareId": "/lpc/nct6798d",
                    "Children": [
                        { "SensorId": "/lpc/nct6798d/fan/0", "Text": "Fan #1", "Type": "Fan", "Value": "1150 RPM" },
                        { "SensorId": "/lpc/nct6798d/control/0", "Text": "Fan #1", "Type": "Control", "Value": "45.0 %" },
                        { "SensorId": "/lpc/nct6798d/fan/1", "Text": "AIO Pump", "Type": "Fan", "Value": "2600 RPM" },
                        { "SensorId": "/lpc/nct6798d/control/1", "Text": "AIO Pump", "Type": "Control", "Value": "80.0 %" }
                    ]
                }
            ]
        });
        let bytes = serde_json::to_vec(&json).expect("serialize LHM fixture");
        let snap = parse_lhm_bytes(&bytes).expect("parse LHM bytes");
        assert_eq!(snap.cpu_temp, Some(62.5));
        assert_eq!(snap.gpu_temp, Some(51.0));
        assert_eq!(snap.gpu_hotspot, Some(63.4));
        assert_eq!(snap.ssd_temp, Some(41.0));
        assert_eq!(snap.net_down_bps, Some(2.5 * 1024.0 * 1024.0));
        assert_eq!(snap.lhm_fan_channels.len(), 2);
        assert_eq!(snap.lhm_fan_channels[0].rpm, Some(1150));
        assert!(!snap.lhm_fan_channels[0].is_pump);
        assert!(snap.lhm_fan_channels[1].is_pump);
        assert!(snap.readings.len() >= 10);
    }

    #[test]
    fn prefers_discrete_gpu_over_integrated_gpu() {
        let json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "NVIDIA GeForce RTX 5080",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "Text": "GPU Core", "Type": "Temperature", "Value": "48.0 °C" },
                        { "Text": "GPU Core", "Type": "Load", "Value": "14 %" }
                    ]
                },
                {
                    "Text": "AMD Radeon(TM) Graphics",
                    "HardwareId": "/gpu-amd/0",
                    "Children": [
                        { "Text": "GPU Core", "Type": "Temperature", "Value": "39.0 °C" },
                        { "Text": "GPU Core", "Type": "Load", "Value": "99 %" }
                    ]
                }
            ]
        });
        let bytes = serde_json::to_vec(&json).expect("serialize GPU fixture");
        let snap = parse_lhm_bytes(&bytes).expect("parse LHM bytes");
        assert_eq!(snap.gpu_name, "NVIDIA GeForce RTX 5080");
        assert_eq!(snap.gpu_temp, Some(48.0));
        assert_eq!(snap.gpu_load, 14.0);
    }

    #[test]
    fn formats_temp_and_throughput() {
        assert_eq!(format_temp(Some(60.0), TempUnit::C), "60°C");
        assert_eq!(format_temp(Some(60.0), TempUnit::F), "140°F");
        assert_eq!(format_temp(None, TempUnit::C), "—");
        assert_eq!(format_throughput(Some(1536.0)), "1.5 KB/s");
        assert_eq!(format_throughput(Some(5.0 * 1024.0 * 1024.0)), "5.0 MB/s");
    }

    #[test]
    fn lhm_live_never_reverts_to_synthetic_demo_telemetry() {
        let mut poller = SensorPoller::new();
        // Simulate having already connected to real LHM with a known real reading
        poller.ever_connected_lhm = true;
        poller.last_lhm_snap = Some(Arc::new(SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(54.0),
            gpu_temp: Some(41.0),
            cpu_power_w: Some(68.0),
            gpu_power_w: Some(42.0),
            total_power_w: Some(140.0),
            gpu_name: "RTX 5080".to_string(),
            ..SensorSnapshot::default()
        }));

        // Unreachable URL: first 2 transient misses hold last real LHM reading (never Demo GPU)
        let s1 = poller.poll_arc("http://127.0.0.1:1", None, true, 5.0);
        assert!(s1.lhm_connected);
        assert_eq!(s1.gpu_name, "RTX 5080");
        assert_eq!(s1.cpu_power_w, Some(68.0));

        let s2 = poller.poll_arc("http://127.0.0.1:1", None, true, 7.0);
        assert!(s2.lhm_connected);
        assert_eq!(s2.gpu_power_w, Some(42.0));

        // 3rd consecutive miss reports offline cleanly — NEVER synthetic "Demo GPU" sine waves
        let s3 = poller.poll_arc("http://127.0.0.1:1", None, true, 9.0);
        assert!(!s3.lhm_connected);
        assert!(!s3.online);
        assert_ne!(s3.gpu_name, "Demo GPU");
        assert_eq!(s3.cpu_power_w, None);
        assert_eq!(s3.gpu_power_w, None);
        assert!(s3.app_cpu_pct.is_finite() && s3.app_cpu_pct >= 0.0 && s3.app_cpu_pct <= 100.0);
        assert!(s3.app_mem_mb.is_finite() && s3.app_mem_mb > 0.0);
    }

    #[test]
    fn parse_lhm_bytes_handles_escaped_strings_and_fan_channels() {
        // Includes escaped unicode (\u00b0) and escaped quotes to verify Cow<'a, str> handles both
        // zero-copy borrowed strings and escaped owned strings cleanly.
        let raw = br#"{
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 7 \"9800X3D\"",
                    "HardwareId": "/amdcpu/0",
                    "Children": [
                        { "SensorId": "/amdcpu/0/temperature/2", "Text": "Core (Tctl/Tdie)", "Type": "Temperature", "Value": "58,5 \u00b0C" },
                        { "SensorId": "/amdcpu/0/power/0", "Text": "Package", "Type": "Power", "Value": "48.3 W" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 5080",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "44.0 \u00b0C" },
                        { "SensorId": "/gpu-nvidia/0/temperature/2", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "52.5 \u00b0C" },
                        { "SensorId": "/gpu-nvidia/0/power/0", "Text": "GPU Package", "Type": "Power", "Value": "32.0 W" }
                    ]
                },
                {
                    "Text": "Nuvoton NCT6701D",
                    "HardwareId": "/lpc/nct6701d/0",
                    "Children": [
                        { "SensorId": "/lpc/nct6701d/0/fan/0", "Text": "Fan #1", "Type": "Fan", "Value": "920 RPM" },
                        { "SensorId": "/lpc/nct6701d/0/control/0", "Text": "Fan #1", "Type": "Control", "Value": "35.0 %" }
                    ]
                }
            ]
        }"#;
        let parsed = parse_lhm_bytes(raw).expect("borrowed parse succeeds");
        assert_eq!(parsed.cpu_name, "AMD Ryzen 7 \"9800X3D\"");
        assert_eq!(parsed.cpu_temp, Some(58.5));
        assert_eq!(parsed.cpu_power_w, Some(48.3));
        assert_eq!(parsed.gpu_name, "NVIDIA GeForce RTX 5080");
        assert_eq!(parsed.gpu_temp, Some(44.0));
        assert_eq!(parsed.gpu_hotspot, Some(52.5));
        assert_eq!(parsed.gpu_power_w, Some(32.0));
        assert_eq!(parsed.total_power_w, Some(48.3 + 32.0 + 30.0));
        assert_eq!(parsed.lhm_fan_channels.len(), 1);
        assert_eq!(parsed.lhm_fan_channels[0].rpm, Some(920));
        assert_eq!(parsed.lhm_fan_channels[0].duty, Some(35.0));
        assert!(!parsed.lhm_fan_channels[0].is_pump);
    }

    #[test]
    fn keep_alive_client_reuses_single_tcp_connection_and_recovers_on_close() {
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);

        let server = thread::spawn(move || {
            let body1 = br#"{"Text":"Computer","Children":[{"Text":"AMD Ryzen 7 9800X3D","HardwareId":"/amdcpu/0","Children":[{"SensorId":"/amdcpu/0/temperature/2","Text":"Core (Tctl/Tdie)","Type":"Temperature","Value":"51.0 C"}]}]}"#;
            let body2 = br#"{"Text":"Computer","Children":[{"Text":"AMD Ryzen 7 9800X3D","HardwareId":"/amdcpu/0","Children":[{"SensorId":"/amdcpu/0/temperature/2","Text":"Core (Tctl/Tdie)","Type":"Temperature","Value":"53.5 C"}]}]}"#;

            // Connection #1 serves two Content-Length responses then closes the socket cleanly.
            if let Ok((mut s, _)) = listener.accept() {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req_buf = [0u8; 512];
                for body in [body1.as_slice(), body2.as_slice()] {
                    let _ = s.read(&mut req_buf);
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(resp.as_bytes());
                    let _ = s.write_all(body);
                    let _ = s.flush();
                }
            }

            // Connection #2 serves a chunked keep-alive response after the first socket closed.
            if let Ok((mut s, _)) = listener.accept() {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req_buf = [0u8; 512];
                let _ = s.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:X}\r\n",
                    body1.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(body1);
                let _ = s.write_all(b"\r\n0\r\n\r\n");
                let _ = s.flush();
            }
        });

        let url = format!("http://{addr}");
        let mut client = LhmKeepAliveClient::new();

        let b1 = client.fetch_bytes(&url, None).expect("1st fetch");
        assert_eq!(parse_lhm_bytes(b1).unwrap().cpu_temp, Some(51.0));
        assert_eq!(accepts.load(Ordering::SeqCst), 1);

        // 2nd fetch must reuse the exact same TCP connection (still 1 accept!)
        let b2 = client.fetch_bytes(&url, None).expect("2nd keep-alive fetch");
        assert_eq!(parse_lhm_bytes(b2).unwrap().cpu_temp, Some(53.5));
        assert_eq!(accepts.load(Ordering::SeqCst), 1);

        // Server closed conn #1 after 2nd response; 3rd fetch must auto-reconnect transparently
        let b3 = client.fetch_bytes(&url, None).expect("3rd reconnect chunked fetch");
        assert_eq!(parse_lhm_bytes(b3).unwrap().cpu_temp, Some(51.0));
        assert_eq!(accepts.load(Ordering::SeqCst), 2);

        let _ = server.join();
    }

    #[test]
    fn parse_lhm_bytes_interns_metadata_and_fast_number_parser_matches_edge_cases() {
        assert_eq!(parse_number("61,4 °C"), Some(61.4));
        assert_eq!(parse_number("-12.5 °C"), Some(-12.5));
        assert_eq!(parse_number("1.180 V"), Some(1.18));
        assert_eq!(parse_number("0.0 %"), Some(0.0));
        assert_eq!(parse_number("1320 RPM"), Some(1320.0));
        assert_eq!(parse_number("N/A"), None);
        assert_eq!(parse_number("-"), None);
        assert_eq!(parse_number("1234567890123456.5 Hz"), Some(1234567890123456.5_f32));

        let raw = br#"{
            "Text": "Computer",
            "Children": [{
                "Text": "AMD Ryzen 7 9800X3D",
                "HardwareId": "/amdcpu/0",
                "Children": [
                    { "SensorId": "/amdcpu/0/temperature/2", "Text": "Core (Tctl/Tdie)", "Type": "Temperature", "Value": "61,4 \u00b0C" },
                    { "SensorId": "/amdcpu/0/power/0", "Text": "Package", "Type": "Power", "Value": "72.6 W" }
                ]
            }]
        }"#;
        let snap = parse_lhm_bytes(raw).expect("parse succeeds");
        assert_eq!(snap.readings.len(), 2);
        // Hardware Arc<str> is shared across sibling readings on the same hardware node.
        assert!(Arc::ptr_eq(&snap.readings[0].hardware, &snap.readings[1].hardware));
        assert!(matches!(snap.readings[0].hw_kind, Cow::Borrowed("cpu")));
        assert!(matches!(snap.readings[0].sensor_type, Cow::Borrowed("temperature")));
        assert!(matches!(snap.readings[0].unit, Cow::Borrowed("°C")));
        assert!(matches!(snap.readings[1].unit, Cow::Borrowed("W")));

        // JSON serde roundtrip preserves identical values.
        let encoded = serde_json::to_string(&snap.readings[0]).unwrap();
        let decoded: SensorReading = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, snap.readings[0]);
    }

    #[test]
    fn converts_fahrenheit_lhm_temperatures_to_celsius() {
        let raw = br#"{
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 7 9800X3D",
                    "HardwareId": "/amdcpu/0",
                    "Children": [
                        { "SensorId": "/amdcpu/0/temperature/2", "Text": "Core (Tctl/Tdie)", "Type": "Temperature", "Value": "95.0 \u00b0F" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 5080",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "104,0 \u00b0F" }
                    ]
                },
                {
                    "Text": "NZXT Kraken",
                    "HardwareId": "/nzxt/kraken/0",
                    "Children": [
                        { "SensorId": "/nzxt/kraken/0/temperature/0", "Text": "Liquid", "Type": "Temperature", "Value": "86.0 F" }
                    ]
                }
            ]
        }"#;
        let snap = parse_lhm_bytes(raw).expect("parse Fahrenheit payload");
        assert!((snap.cpu_temp.unwrap() - 35.0).abs() < 0.05, "got {:?}", snap.cpu_temp);
        assert!((snap.gpu_temp.unwrap() - 40.0).abs() < 0.05, "got {:?}", snap.gpu_temp);
        assert!((snap.liquid_temp.unwrap() - 30.0).abs() < 0.05, "got {:?}", snap.liquid_temp);
    }

    #[test]
    fn never_fabricates_gpu_hotspot_or_picks_distance_to_tjmax() {
        let json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "Intel Core i5-12400",
                    "HardwareId": "/intelcpu/0",
                    "Children": [
                        { "SensorId": "/intelcpu/0/temperature/0", "Text": "CPU Core #1", "Type": "Temperature", "Value": "42.0 °C" },
                        { "SensorId": "/intelcpu/0/temperature/1", "Text": "CPU Core #1 Distance to TjMax", "Type": "Temperature", "Value": "58.0 °C" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 5080",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "55.0 °C" },
                        { "SensorId": "/gpu-nvidia/0/temperature/1", "Text": "GPU Memory Junction", "Type": "Temperature", "Value": "94.0 °C" }
                    ]
                }
            ]
        });
        let snap = parse_lhm_bytes(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(snap.cpu_temp, Some(42.0));
        assert_eq!(snap.gpu_temp, Some(55.0));
        assert_eq!(snap.gpu_hotspot, None, "must not fabricate hotspot from GPU Core or Memory Junction");
    }

    #[test]
    fn lhm_headroom_limits_and_hot_spots_cannot_trip_the_core_override() {
        let mut sample = parse_lhm_bytes(br#"{"Children":[
            {"Text":"Intel", "HardwareId":"/intelcpu/0", "Children":[
                {"SensorId":"/intelcpu/0/temperature/1","Text":"CPU Core Headroom","Type":"Temperature","Value":"95 C"},
                {"SensorId":"/intelcpu/0/temperature/2","Text":"CPU Package Tj Max","Type":"Temperature","Value":"100 C"}
            ]},
            {"Text":"AMD", "HardwareId":"/gpu-amd/0", "Children":[
                {"SensorId":"/gpu-amd/0/temperature/1","Text":"GPU Core Thermal Limit","Type":"Temperature","Value":"100 C"},
                {"SensorId":"/gpu-amd/0/temperature/2","Text":"GPU Hot-Spot","Type":"Temperature","Value":"99 C"},
                {"SensorId":"/gpu-amd/0/temperature/3","Text":"GPU Distance to TjMax","Type":"Temperature","Value":"96 C"}
            ]}
        ]}"#).unwrap();
        let mut history = LhmThermalHistory::default();
        history.observe("http://a", &mut sample);
        assert_eq!((sample.cpu_temp, sample.gpu_temp, sample.gpu_hotspot), (None, None, Some(99.0)));
        assert!(!crate::fans::safety_override_triggered(&sample));
        assert!(history.known[0].is_empty() && history.known[1].is_empty());
        assert_eq!(history.known[2].len(), 1);
    }

    #[test]
    fn preserves_na_control_channels_and_stopped_fans() {
        let json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "ITE IT8688E",
                    "HardwareId": "/lpc/it8688e/0",
                    "Children": [
                        { "SensorId": "/lpc/it8688e/0/fan/0", "Text": "Fan #1", "Type": "Fan", "Value": "1100 RPM" },
                        { "SensorId": "/lpc/it8688e/0/control/0", "Text": "Fan #1", "Type": "Control", "Value": "-" },
                        { "SensorId": "/lpc/it8688e/0/fan/1", "Text": "Fan #2", "Type": "Fan", "Value": "N/A" },
                        { "SensorId": "/lpc/it8688e/0/control/1", "Text": "Fan #2", "Type": "Control", "Value": "25.0 %" }
                    ]
                }
            ]
        });
        let snap = parse_lhm_bytes(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(snap.lhm_fan_channels.len(), 2);
        let ch0 = snap
            .lhm_fan_channels
            .iter()
            .find(|c| c.id == "/lpc/it8688e/0/control/0")
            .expect("unreadable control preserved");
        assert_eq!(ch0.rpm, Some(1100));
        assert_eq!(ch0.duty, None);
        let ch1 = snap
            .lhm_fan_channels
            .iter()
            .find(|c| c.id == "/lpc/it8688e/0/control/1")
            .expect("stopped fan channel preserved");
        assert_eq!(ch1.rpm, Some(0));
        assert_eq!(ch1.duty, Some(25.0));
    }

    #[test]
    fn classifies_intel_gpu_without_hardware_id_and_modern_laptop_igpus() {
        // LHM <= 0.9.4 Intel Arc without HardwareId (only ImageURL: intel.png) + GPU fan control must not leak.
        let legacy_intel = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "Intel(R) Arc(TM) B580 Graphics",
                    "ImageURL": "images_icon/intel.png",
                    "Children": [
                        { "SensorId": "/gpu-intel/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "49.0 °C" },
                        { "SensorId": "/gpu-intel/0/control/0", "Text": "GPU Fan", "Type": "Control", "Value": "35.0 %" }
                    ]
                }
            ]
        });
        let snap = parse_lhm_bytes(&serde_json::to_vec(&legacy_intel).unwrap()).unwrap();
        assert_eq!(snap.gpu_name, "Intel(R) Arc(TM) B580 Graphics");
        assert_eq!(snap.gpu_temp, Some(49.0));
        assert!(snap.lhm_fan_channels.is_empty(), "GPU fan must not leak into case fan channels");

        // Hybrid laptop with AMD Radeon 780M iGPU listed BEFORE discrete RTX 4070.
        let hybrid = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Radeon 780M Graphics",
                    "HardwareId": "/gpu-amd/0",
                    "Children": [
                        { "SensorId": "/gpu-amd/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "38.0 °C" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 4070 Laptop GPU",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "76.0 °C" }
                    ]
                }
            ]
        });
        let snap = parse_lhm_bytes(&serde_json::to_vec(&hybrid).unwrap()).unwrap();
        assert_eq!(snap.gpu_name, "NVIDIA GeForce RTX 4070 Laptop GPU");
        assert_eq!(snap.gpu_temp, Some(76.0));
        assert!(is_igpu_name("Intel(R) Arc(TM) 140V GPU"));
        assert!(is_igpu_name("AMD Radeon Vega 8 Graphics"));
        assert!(!is_igpu_name("AMD Radeon RX Vega 64"));
    }

    #[test]
    fn picks_active_nic_and_single_sensor_total_power() {
        let json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 7 8840U",
                    "HardwareId": "/amdcpu/0",
                    "Children": [
                        { "SensorId": "/amdcpu/0/power/0", "Text": "Package", "Type": "Power", "Value": "28.5 W" }
                    ]
                },
                {
                    "Text": "Ethernet (Disconnected)",
                    "HardwareId": "/nic/0",
                    "Children": [
                        { "SensorId": "/nic/0/throughput/7", "Text": "Download Speed", "Type": "Throughput", "Value": "0.0 B/s" },
                        { "SensorId": "/nic/0/throughput/8", "Text": "Upload Speed", "Type": "Throughput", "Value": "0.0 B/s" }
                    ]
                },
                {
                    "Text": "Wi-Fi 6E",
                    "HardwareId": "/nic/1",
                    "Children": [
                        { "SensorId": "/nic/1/throughput/7", "Text": "Download Speed", "Type": "Throughput", "Value": "12.0 MB/s" },
                        { "SensorId": "/nic/1/throughput/8", "Text": "Upload Speed", "Type": "Throughput", "Value": "1.5 MB/s" }
                    ]
                }
            ]
        });
        let snap = parse_lhm_bytes(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(snap.total_power_w, Some(28.5));
        assert_eq!(snap.net_down_bps, Some(12.0 * 1024.0 * 1024.0));
        assert_eq!(snap.net_up_bps, Some(1.5 * 1024.0 * 1024.0));
    }

    #[test]
    fn address_validation_accepts_client_syntax_without_resolving_hosts() {
        for address in [
            "http://localhost",
            " HTTP://LOCALHOST:8085/data.json ",
            "http://[::1]:8085/lhm/data.json",
            "http://::1",
            "http://127.0.0.1:8085/sub/data.json?x=1/2#top",
            "http://no-such-host.invalid/monitor/",
        ] {
            assert_eq!(super::validate_lhm_url_syntax(address), Ok(()), "{address}");
        }
        for address in [
            "",
            "https://localhost",
            "http://",
            "http://:8085",
            "http://localhost:0",
            "http://localhost:65536",
            "http://[::1",
            "http://[broken]:8085",
            "http://localhost/bad path",
            "http://local\r\nhost",
            "http://user:secret@example.com:8085/?private",
            "http://localhost:secret",
        ] {
            let error = super::validate_lhm_url_syntax(address).expect_err("invalid address");
            assert!(!error.contains("secret") && !error.contains("private"));
        }
    }

    #[test]
    fn url_parser_accepts_localhost_data_json_and_ipv6() {
        let (addr, host, path) = parse_lhm_url("HTTP://LOCALHOST:8085/data.json").unwrap();
        assert_eq!(addr.to_string(), "127.0.0.1:8085");
        assert_eq!(host, "LOCALHOST:8085");
        assert_eq!(path, "/data.json");

        let (addr2, host2, path2) = parse_lhm_url("http://[::1]/").unwrap();
        assert_eq!(addr2.to_string(), "[::1]:8085");
        assert_eq!(host2, "[::1]");
        assert_eq!(path2, "/data.json");

        let (_, _, path3) = parse_lhm_url("http://127.0.0.1:8085/lhm/data.json").unwrap();
        assert_eq!(path3, "/lhm/data.json");
    }

    #[test]
    fn slow_lhm_over_700ms_succeeds_and_401_surfaces_error() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = br#"{"Text":"Computer","Children":[{"Text":"AMD Ryzen 7 9800X3D","HardwareId":"/amdcpu/0","Children":[{"SensorId":"/amdcpu/0/temperature/2","Text":"Core (Tctl/Tdie)","Type":"Temperature","Value":"50.0 C"}]}]}"#;

        let server = thread::spawn(move || {
            // Request 1: slow 900 ms response (used to fail under the old 700 ms SO_RCVTIMEO).
            if let Ok((mut s, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = s.read(&mut req);
                thread::sleep(Duration::from_millis(900));
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(body);
            }
            // Request 2: HTTP 401 Unauthorized.
            if let Ok((mut s, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = s.read(&mut req);
                let _ = s.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        });

        let url = format!("http://{addr}");
        let mut poller = SensorPoller::new();
        let snap1 = poller.poll_arc(&url, None, false, 1.0);
        assert!(snap1.lhm_connected, "900 ms response must succeed within 3 s deadline");
        assert_eq!(snap1.cpu_temp, Some(50.0));
        assert!(poller.last_lhm_error().is_none());

        let _snap2 = poller.poll_arc(&url, None, false, 3.0);
        let err = poller.last_lhm_error().expect("401 error surfaced");
        assert!(err.contains("401"), "unexpected error: {err}");
        let _ = server.join();
    }

    #[test]
    fn parse_number_handles_thousands_separators_locales_and_scientific_notation() {
        assert_eq!(parse_number("1,450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1,234.5 MHz"), Some(1234.5));
        assert_eq!(parse_number("1.234,5 MHz"), Some(1234.5));
        assert_eq!(parse_number("1,234,567 B/s"), Some(1234567.0));
        assert_eq!(parse_number("1.2e3 RPM"), Some(1200.0));
        assert_eq!(parse_number("1.5E-2 V"), Some(0.015));
        assert_eq!(parse_number("1,180 V"), Some(1.18));
        assert_eq!(parse_number("0,500 A"), Some(0.5));
    }

    #[test]
    fn keep_alive_client_drains_chunked_trailers_before_reusing_socket() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = br#"{"Text":"Computer","Children":[{"Text":"AMD Ryzen 7","HardwareId":"/amdcpu/0","Children":[{"SensorId":"/amdcpu/0/temperature/2","Text":"Core (Tctl/Tdie)","Type":"Temperature","Value":"55.0 \u00b0C"}]}]}"#;
        let server = thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req = [0u8; 512];
                // Response 1: chunked with trailing header before final CRLF.
                let _ = s.read(&mut req);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:X}\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body);
                let _ = s.write_all(b"\r\n0\r\nX-Trailer: ok\r\n\r\n");
                let _ = s.flush();
                // Response 2 on the SAME keep-alive TCP connection must parse cleanly.
                let _ = s.read(&mut req);
                let resp2 = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(resp2.as_bytes());
                let _ = s.write_all(body);
                let _ = s.flush();
            }
        });

        let url = format!("http://{addr}");
        let mut client = LhmKeepAliveClient::new();
        let b1 = client.fetch_bytes(&url, None).expect("chunked with trailer");
        assert_eq!(parse_lhm_bytes(b1).unwrap().cpu_temp, Some(55.0));
        let b2 = client.fetch_bytes(&url, None).expect("reused socket after trailer");
        assert_eq!(parse_lhm_bytes(b2).unwrap().cpu_temp, Some(55.0));
        let _ = server.join();
    }

    #[test]
    fn lhm_partial_poll_tracks_device_ids_not_order_labels_or_other_hosts() {
        let mut history = LhmThermalHistory::default();
        let sample = |prefix: &str, value: &str, second: bool| {
            let mut devices = Vec::new();
            for i in 0..=u8::from(second) {
                let id = format!("/{prefix}/{i}");
                let v = if i == 0 { "34 °C" } else { value };
                devices.push(serde_json::json!({
                    "Text": "Two identical GPUs", "HardwareId": id, "Children": [
                        {"SensorId": format!("{id}/temperature/0"), "Text": "GPU Core", "Type": "Temperature", "Value": v},
                        {"SensorId": format!("{id}/temperature/1"), "Text": "Hot Spot", "Type": "Temperature", "Value": v},
                        {"SensorId": format!("{id}/temperature/2"), "Text": "Memory Junction", "Type": "Temperature", "Value": "142 °C"}
                    ]
                }));
            }
            let tree = serde_json::json!({"Text": "Computer", "Children": devices});
            parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap()
        };
        let mut both = sample("GPU-AMD", "112 °C", true);
        history.observe("http://a", &mut both);
        assert!(!both.thermal_incomplete());
        let mut partial = sample("gpu-amd", "-", false);
        history.observe("http://a", &mut partial);
        assert_eq!(partial.gpu_temp, Some(34.0));
        assert!(partial.thermal_status().gpu_missing);
        assert!(partial.thermal_status().hotspot_missing);
        assert!(partial.thermal_incomplete());
        let mut invalid = sample("gpu-amd", "255 °C", true);
        history.observe("http://a", &mut invalid);
        assert!(invalid.thermal_incomplete());
        let mut recovered = sample("gpu-amd", "49,2 °C", true);
        history.observe("http://a", &mut recovered);
        assert!(!recovered.thermal_incomplete());
        history.observe("http://b", &mut partial);
        assert!(!partial.thermal_incomplete());
        assert_eq!(history.source, "http://b");
        assert_eq!(history.known[1].len(), 1);
    }

    #[test]
    fn hybrid_lhm_cannot_hide_a_hot_integrated_gpu_or_hotspot() {
        let mut history = LhmThermalHistory::default();
        let mut poll = |core: &str, hotspot: &str| {
            let tree = serde_json::json!({"Children": [
                {"Text":"NVIDIA", "HardwareId":"/gpu-nvidia/0", "Children":[
                    {"SensorId":"/gpu-nvidia/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"46 C"},
                    {"SensorId":"/gpu-nvidia/0/temperature/1","Text":"Hot Spot","Type":"Temperature","Value":"58 C"},
                    {"Text":"GPU Core","Type":"Load","Value":"5 %"}
                ]},
                {"Text":"AMD Radeon 780M Graphics", "HardwareId":"/gpu-amd/0", "Children":[
                    {"SensorId":"/gpu-amd/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":core},
                    {"SensorId":"/gpu-amd/0/temperature/1","Text":"Hot Spot","Type":"Temperature","Value":hotspot},
                    {"SensorId":"/gpu-amd/0/temperature/2","Text":"Memory Junction","Type":"Temperature","Value":"119 C"},
                    {"Text":"GPU Core","Type":"Load","Value":"96 %"}
                ]}
            ]});
            let mut s = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
            history.observe("http://a", &mut s);
            let checks = crate::fans::thermal_checks(&s);
            ((checks[1].1, checks[2].1), s)
        };
        let cool = (Some(false), Some(false));
        let (checks, s) = poll("72 C", "93 C");
        assert_eq!(checks, cool);
        assert_eq!((s.gpu_name.as_str(), s.gpu_temp, s.gpu_load), ("NVIDIA", Some(46.0), 5.0));
        let (checks, s) = poll("95 C", "108 C");
        assert_eq!(checks, (Some(true), Some(true)));
        assert_eq!(s.gpu_name, "AMD Radeon 780M Graphics");
        assert_eq!((s.gpu_temp, s.gpu_hotspot, s.gpu_load), (Some(95.0), Some(108.0), 96.0));
        assert_eq!(poll("0 C", "255 C").0, (None, None));
        assert_eq!(poll("-", "88 C").0, (None, Some(false)));
        assert_eq!(poll("44 C", "-").0, cool);
        // A temporary alarm must not make an otherwise sleeping iGPU mandatory.
        assert_eq!(poll("-", "-").0, cool);
    }

    #[test]
    fn hybrid_lhm_discrete_load_alone_cannot_mask_the_only_live_gpu_temperature() {
        let mut devices = vec![
            serde_json::json!({"Text":"NVIDIA", "HardwareId":"/gpu-nvidia/0", "Children":[
                {"SensorId":"/gpu-nvidia/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"0 C"},
                {"Text":"GPU Core","Type":"Load","Value":"0 %"}
            ]}),
            serde_json::json!({"Text":"Intel(R) Graphics", "HardwareId":"/gpu-intel/0", "Children":[
                {"SensorId":"/gpu-intel/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"76 C"},
                {"Text":"GPU Core","Type":"Load","Value":"55 %"}
            ]}),
        ];
        for _ in 0..2 {
            let tree = serde_json::json!({"Children": devices});
            let s = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
            assert_eq!(s.gpu_temp, Some(76.0));
            assert_eq!(s.gpu_name, "Intel(R) Graphics");
            assert_eq!(s.gpu_load, 55.0);
            devices.reverse();
        }
    }

    #[test]
    fn waking_discrete_gpu_recovers_even_if_an_integrated_gpu_was_temporarily_selected() {
        let mut history = LhmThermalHistory::default();
        let mut both = parse_lhm_bytes(br#"{"Children":[
            {"Text":"NVIDIA", "HardwareId":"/gpu-nvidia/0", "Children":[
                {"SensorId":"/gpu-nvidia/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"98 C"}
            ]},
            {"Text":"Intel(R) Graphics", "HardwareId":"/gpu-intel/0", "Children":[
                {"SensorId":"/gpu-intel/0/temperature/0","Text":"GPU Core","Type":"Temperature","Value":"42 C"}
            ]}
        ]}"#).unwrap();
        history.observe("http://a", &mut both);
        let mut integrated = both.clone();
        integrated.readings.retain(|r| r.hw_kind == "igpu");
        history.observe("http://a", &mut integrated);
        assert!(integrated.thermal_status().gpu_missing);
        history.observe("http://a", &mut both);
        assert!(!both.thermal_incomplete());
    }

    #[test]
    fn missing_cpu_package_cannot_be_replaced_by_a_cooler_fallback_on_the_same_socket() {
        let mut history = LhmThermalHistory::default();
        let mut sample = parse_lhm_bytes(br#"{
            "Text": "Xeon", "HardwareId": "/intelcpu/0", "Children": [
                {"SensorId":"/intelcpu/0/temperature/0","Text":"CPU Package","Type":"Temperature","Value":"98 C"},
                {"SensorId":"/intelcpu/0/temperature/1","Text":"Core Average","Type":"Temperature","Value":"54 C"}
            ]
        }"#).unwrap();
        history.observe("http://a", &mut sample);
        let mut fallback = sample.clone();
        fallback.readings.retain(|r| r.name == "Core Average");
        history.observe("http://a", &mut fallback);
        assert!(fallback.thermal_status().cpu_missing);
        history.observe("http://a", &mut sample);
        assert!(!sample.thermal_incomplete());
    }

    #[test]
    fn alternating_thermal_lhm_coolant_requires_a_cool_reading_from_the_hot_outlet() {
        let mut history = LhmThermalHistory::default();
        let mut poll = |inlet: &str, outlet: &str| {
            let tree = serde_json::json!({
                "Text": "AIO", "HardwareId": "/cooler/0", "Children": [
                    {"SensorId": "/cooler/0/temperature/0", "Text": "Water In", "Type": "Temperature", "Value": inlet},
                    {"SensorId": "/cooler/0/temperature/1", "Text": "Water Out", "Type": "Temperature", "Value": outlet}
                ]
            });
            let mut s = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
            history.observe("http://a", &mut s);
            (s.liquid_temp, s.thermal_status().liquid_missing, crate::fans::thermal_checks(&s)[3].1)
        };
        assert_eq!(poll("30 C", "-"), (Some(30.0), false, Some(false)));
        assert_eq!(poll("-", "60 C"), (Some(60.0), true, Some(true)));
        for invalid in ["-", "255 C", "-"] {
            assert_eq!(poll("32 C", invalid), (Some(32.0), true, None));
        }
        assert_eq!(poll("32 C", "36 C"), (Some(36.0), false, Some(false)));
    }

    #[test]
    fn alternating_thermal_lhm_excess_unverified_hot_ids_cannot_be_forgotten() {
        let mut history = LhmThermalHistory::default();
        let mut inlet = parse_lhm_bytes(br#"{
            "Text": "AIO", "HardwareId": "/cooler/0", "Children": [
                {"SensorId": "/cooler/0/temperature/0", "Text": "Water In", "Type": "Temperature", "Value": "33 C"}
            ]
        }"#).unwrap();
        history.observe("http://a", &mut inlet);
        let mut outlet = inlet.clone();
        outlet.readings[0].value = 60.0;
        outlet.liquid_temp = Some(60.0);
        for id in 1..=65 {
            outlet.readings[0].id = format!("/cooler/0/temperature/{id}");
            history.observe("http://a", &mut outlet);
        }
        // All the tracked probes have cooled, but one more exceeded the history bound.
        for id in 1..=64 {
            outlet.readings[0].id = format!("/cooler/0/temperature/{id}");
            outlet.readings[0].value = 33.0;
            outlet.liquid_temp = Some(33.0);
            history.observe("http://a", &mut outlet);
        }
        history.observe("http://a", &mut inlet);
        assert_eq!(crate::fans::thermal_checks(&inlet)[3].1, None);
        history.observe("http://b", &mut inlet);
        assert_eq!(crate::fans::thermal_checks(&inlet)[3].1, Some(false));
    }

    #[test]
    fn alternating_thermal_lhm_hot_fallback_holds_until_cool_then_retires() {
        let mut history = LhmThermalHistory::default();
        let mut poll = |package: &str, core: &str| {
            let tree = serde_json::json!({
                "Text": "Xeon", "HardwareId": "/intelcpu/0", "Children": [
                    {"SensorId": "/intelcpu/0/temperature/0", "Text": "CPU Package", "Type": "Temperature", "Value": package},
                    {"SensorId": "/intelcpu/0/temperature/1", "Text": "Core Average", "Type": "Temperature", "Value": core}
                ]
            });
            let mut s = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
            history.observe("http://a", &mut s);
            crate::fans::thermal_checks(&s)[0].1
        };
        assert_eq!(poll("44 C", "-"), Some(false));
        assert_eq!(poll("-", "48 C"), None);
        assert_eq!(poll("44 C", "-"), Some(false));
        assert_eq!(poll("-", "99 C"), Some(true));
        assert_eq!(poll("44 C", "-"), None);
        assert_ne!(poll("44 C", "98 C"), Some(false));
        assert_eq!(poll("44 C", "43 C"), Some(false));
        assert_eq!(poll("44 C", "-"), Some(false));
    }

    #[test]
    fn alternating_thermal_lhm_hot_gpu_and_hotspot_recover_separately() {
        let mut history = LhmThermalHistory::default();
        let mut poll = |source: &str, gpu: u8, core: &str, hotspot: &str| {
            let device = format!("/gpu-amd/{gpu}");
            let tree = serde_json::json!({
                "Text": "GPU", "HardwareId": device, "Children": [
                    {"SensorId": format!("{device}/temperature/0"), "Text": "GPU Core", "Type": "Temperature", "Value": core},
                    {"SensorId": format!("{device}/temperature/1"), "Text": "GPU Hot Spot", "Type": "Temperature", "Value": hotspot}
                ]
            });
            let mut s = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
            history.observe(source, &mut s);
            let checks = crate::fans::thermal_checks(&s);
            (checks[1].1, checks[2].1)
        };
        let cool = (Some(false), Some(false));
        assert_eq!(poll("http://a", 0, "40 C", "48 C"), cool);
        assert_eq!(poll("http://a", 1, "95 C", "108 C"), (Some(true), Some(true)));
        assert_eq!(poll("http://a", 0, "40 C", "48 C"), (None, None));
        assert_eq!(poll("http://a", 1, "46 C", "-"), (None, None));
        assert_eq!(poll("http://a", 0, "40 C", "48 C"), (Some(false), None));
        assert_eq!(poll("http://b", 0, "40 C", "48 C"), cool);
    }

    #[test]
    fn lhm_validates_each_coolant_probe_but_ignores_empty_or_implausible_sensors() {
        let mut history = LhmThermalHistory::default();
        let mut sample = parse_lhm_bytes(br#"{
            "Text": "AIO", "HardwareId": "/cooler/0", "Children": [
                {"SensorId": "/cooler/0/temperature/0", "Text": "Water In", "Type": "Temperature", "Value": "29 C"},
                {"SensorId": "/cooler/0/temperature/1", "Text": "Water Out", "Type": "Temperature", "Value": "61 C"},
                {"SensorId": "/cooler/0/temperature/2", "Text": "Coolant", "Type": "Temperature", "Value": "255 C"},
                {"Text": "Coolant", "Type": "Temperature", "Value": "-"}
            ]
        }"#).unwrap();
        history.observe("http://a", &mut sample);
        assert_eq!(history.known[3].len(), 2);
        sample.readings.retain(|r| r.name == "Water In");
        history.observe("http://a", &mut sample);
        assert!(sample.thermal_status().liquid_missing);
    }

    #[test]
    fn hottest_lhm_peer_wins_across_vendors_after_ranking_within_each_device() {
        let mut devices = vec![
            serde_json::json!({
                "Text": "Xeon", "HardwareId": "/intelcpu/0", "Children": [
                    {"SensorId": "/intelcpu/0/temperature/0", "Text": "CPU Package", "Type": "Temperature", "Value": "46 °C"},
                    {"SensorId": "/intelcpu/0/temperature/1", "Text": "Core Average", "Type": "Temperature", "Value": "53 °C"}
                ]
            }),
            serde_json::json!({
                "Text": "Xeon", "HardwareId": "/intelcpu/1", "Children": [
                    {"SensorId": "/intelcpu/1/temperature/0", "Text": "Core Max", "Type": "Temperature", "Value": "97,5 °C"},
                    {"SensorId": "/intelcpu/1/temperature/1", "Text": "Distance to TjMax", "Type": "Temperature", "Value": "99 °C"}
                ]
            }),
            serde_json::json!({
                "Text": "GeForce", "HardwareId": "/gpu-nvidia/0", "Children": [
                    {"SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "35 °C"},
                    {"SensorId": "/gpu-nvidia/0/temperature/1", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "42 °C"}
                ]
            }),
            serde_json::json!({
                "Text": "Radeon RX", "HardwareId": "/gpu-amd/0", "Children": [
                    {"SensorId": "/gpu-amd/0/temperature/0", "Text": "GPU Edge", "Type": "Temperature", "Value": "99,0 °C"},
                    {"SensorId": "/gpu-amd/0/temperature/1", "Text": "GPU Junction", "Type": "Temperature", "Value": "112 °C"},
                    {"SensorId": "/gpu-amd/0/temperature/2", "Text": "GPU Memory Junction", "Type": "Temperature", "Value": "125 °C"},
                    {"SensorId": "/gpu-amd/0/temperature/3", "Text": "VRM", "Type": "Temperature", "Value": "133 °C"}
                ]
            }),
            serde_json::json!({
                "Text": "Cooler", "HardwareId": "/cooler/0", "Children": [
                    {"SensorId": "/cooler/0/temperature/0", "Text": "Water In", "Type": "Temperature", "Value": "28 °C"},
                    {"SensorId": "/cooler/0/temperature/1", "Text": "Water Out", "Type": "Temperature", "Value": "136,4 °F"},
                    {"SensorId": "/cooler/0/temperature/2", "Text": "Coolant", "Type": "Temperature", "Value": "255 °C"}
                ]
            }),
        ];
        for _ in 0..2 {
            let tree = serde_json::json!({"Text": "Computer", "Children": devices});
            let sample = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
            assert_eq!(sample.cpu_temp, Some(97.5));
            assert_eq!(sample.gpu_temp, Some(99.0));
            assert_eq!(sample.gpu_hotspot, Some(112.0));
            assert!((sample.liquid_temp.unwrap() - 58.0).abs() < 0.01);
            assert_eq!(sample.gpu_name, "Radeon RX");
            devices.reverse();
        }
    }

    #[test]
    fn gpu_rail_and_vram_sensors_cannot_impersonate_die_temperatures() {
        let tree = serde_json::json!({
            "Text": "GPU", "HardwareId": "/gpu-amd/0", "Children": [
                {"SensorId": "/gpu-amd/0/temperature/0", "Text": "VRAM Junction", "Type": "Temperature", "Value": "110 °C"},
                {"SensorId": "/gpu-amd/0/temperature/1", "Text": "GPU VRM", "Type": "Temperature", "Value": "101 °C"},
                {"SensorId": "/gpu-amd/0/temperature/2", "Text": "GDDR6", "Type": "Temperature", "Value": "97 °C"}
            ]
        });
        let sample = parse_lhm_bytes(&serde_json::to_vec(&tree).unwrap()).unwrap();
        assert_eq!((sample.gpu_temp, sample.gpu_hotspot), (None, None));
    }

    #[test]
    fn best_pick_breaks_rank_ties_for_multi_gpu_dual_ccd_multi_nvme_and_rejects_glitches() {
        let json = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "AMD Ryzen 9 9950X",
                    "HardwareId": "/amdcpu/0",
                    "Children": [
                        { "SensorId": "/amdcpu/0/temperature/0", "Text": "CCD1 (Tdie)", "Type": "Temperature", "Value": "58.0 °C" },
                        { "SensorId": "/amdcpu/0/temperature/1", "Text": "CCD2 (Tdie)", "Type": "Temperature", "Value": "96.0 °C" },
                        { "SensorId": "/amdcpu/0/temperature/9", "Text": "Package", "Type": "Temperature", "Value": "215.0 °C" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 4060",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "0.0 °C" },
                        { "SensorId": "/gpu-nvidia/0/temperature/1", "Text": "GPU Core", "Type": "Temperature", "Value": "35.0 °C" },
                        { "SensorId": "/gpu-nvidia/0/temperature/2", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "42.0 °C" },
                        { "SensorId": "/gpu-nvidia/0/load/0", "Text": "GPU Core", "Type": "Load", "Value": "2.0 %" },
                        { "SensorId": "/gpu-nvidia/0/power/0", "Text": "GPU Package", "Type": "Power", "Value": "11.0 W" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 4090",
                    "HardwareId": "/gpu-nvidia/1",
                    "Children": [
                        { "SensorId": "/gpu-nvidia/1/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "99.0 °C" },
                        { "SensorId": "/gpu-nvidia/1/temperature/2", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "112.0 °C" },
                        { "SensorId": "/gpu-nvidia/1/temperature/3", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "255.0 °C" },
                        { "SensorId": "/gpu-nvidia/1/load/0", "Text": "GPU Core", "Type": "Load", "Value": "98.0 %" },
                        { "SensorId": "/gpu-nvidia/1/power/0", "Text": "GPU Package", "Type": "Power", "Value": "425.0 W" }
                    ]
                },
                {
                    "Text": "Samsung 980 PRO",
                    "HardwareId": "/nvme/0",
                    "Children": [
                        { "SensorId": "/nvme/0/temperature/0", "Text": "Composite Temperature", "Type": "Temperature", "Value": "39.0 °C" }
                    ]
                },
                {
                    "Text": "WD Black SN850X",
                    "HardwareId": "/nvme/1",
                    "Children": [
                        { "SensorId": "/nvme/1/temperature/0", "Text": "Composite Temperature", "Type": "Temperature", "Value": "71.0 °C" }
                    ]
                }
            ]
        });
        let snap = parse_lhm_bytes(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert_eq!(snap.cpu_temp, Some(96.0));
        assert_eq!(snap.gpu_temp, Some(99.0));
        assert_eq!(snap.gpu_hotspot, Some(112.0));
        assert_eq!(snap.gpu_load, 98.0);
        assert_eq!(snap.gpu_power_w, Some(425.0));
        assert_eq!(snap.ssd_temp, Some(71.0));

        // Sole Optimus dGPU asleep in D3cold at 0.0 °C + SMBus 215 °C glitch must both be rejected.
        let sleeping_dgpu = serde_json::json!({
            "Text": "Computer",
            "Children": [{
                "Text": "NVIDIA GeForce RTX 4070 Laptop GPU",
                "HardwareId": "/gpu-nvidia/0",
                "Children": [
                    { "SensorId": "/gpu-nvidia/0/temperature/0", "Text": "GPU Core", "Type": "Temperature", "Value": "0.0 °C" },
                    { "SensorId": "/gpu-nvidia/0/temperature/1", "Text": "GPU Hot Spot", "Type": "Temperature", "Value": "215.0 °C" }
                ]
            }]
        });
        let snap_sleep = parse_lhm_bytes(&serde_json::to_vec(&sleeping_dgpu).unwrap()).unwrap();
        assert_eq!(snap_sleep.gpu_temp, None);
        assert_eq!(snap_sleep.gpu_hotspot, None);
    }

    #[test]
    fn fast_lhm_parser_decodes_unicode_escapes_identically_to_serde_seed_and_handles_locales() {
        // Raw JSON containing \u2014 (em-dash), "NaN \u00b0C", and "\u22125.0 \u00b0C" (Unicode minus).
        let raw_fast = br#"{
            "Text": "Computer",
            "Children": [{
                "Text": "Test Board",
                "HardwareId": "/lpc/test/0",
                "Children": [
                    { "SensorId": "/lpc/test/0/temperature/0", "Text": "Temp Dash", "Type": "Temperature", "Value": "\u2014" },
                    { "SensorId": "/lpc/test/0/temperature/1", "Text": "Temp NaN", "Type": "Temperature", "Value": "NaN \u00b0C" },
                    { "SensorId": "/lpc/test/0/temperature/2", "Text": "Subzero", "Type": "Temperature", "Value": "\u22125.0 \u00b0C" },
                    { "SensorId": "/lpc/test/0/fan/0", "Text": "Fan #1", "Type": "Fan", "Value": "1\u00a0450 RPM" },
                    { "SensorId": "/lpc/test/0/control/0", "Text": "Fan #1", "Type": "Control", "Value": "\u2014" }
                ]
            }]
        }"#;
        // Same tree with an escaped Hardware Text to force the serde_json LhmNodeSeed fallback.
        let raw_serde = br#"{
            "Text": "Computer",
            "Children": [{
                "Text": "Test \"Board\"",
                "HardwareId": "/lpc/test/0",
                "Children": [
                    { "SensorId": "/lpc/test/0/temperature/0", "Text": "Temp Dash", "Type": "Temperature", "Value": "\u2014" },
                    { "SensorId": "/lpc/test/0/temperature/1", "Text": "Temp NaN", "Type": "Temperature", "Value": "NaN \u00b0C" },
                    { "SensorId": "/lpc/test/0/temperature/2", "Text": "Subzero", "Type": "Temperature", "Value": "\u22125.0 \u00b0C" },
                    { "SensorId": "/lpc/test/0/fan/0", "Text": "Fan #1", "Type": "Fan", "Value": "1\u00a0450 RPM" },
                    { "SensorId": "/lpc/test/0/control/0", "Text": "Fan #1", "Type": "Control", "Value": "\u2014" }
                ]
            }]
        }"#;
        assert!(parse_lhm_fast(raw_fast).is_ok(), "fast parser must handle Value escapes");
        assert!(parse_lhm_fast(raw_serde).is_err(), "escaped Text forces serde fallback");

        let snap_fast = parse_lhm_bytes(raw_fast).unwrap();
        let snap_serde = parse_lhm_bytes(raw_serde).unwrap();
        assert_eq!(snap_fast.readings.len(), 2);
        assert_eq!(snap_serde.readings.len(), 2);
        assert_eq!(snap_fast.readings[0].id, "/lpc/test/0/temperature/2");
        assert_eq!(snap_fast.readings[0].value, -5.0);
        assert_eq!(snap_serde.readings[0].value, -5.0);
        assert_eq!(snap_fast.lhm_fan_channels[0].rpm, Some(1450));
        assert_eq!(snap_serde.lhm_fan_channels[0].rpm, Some(1450));
        assert_eq!(snap_fast.lhm_fan_channels[0].duty, None);
        assert_eq!(snap_serde.lhm_fan_channels[0].duty, None);

        // Locale number parsing cases across RPM grouping & 3-decimal European commas.
        assert_eq!(parse_number("\u{2212}5.0 °C"), Some(-5.0));
        assert_eq!(parse_number("1.450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1,450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1 450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1\u{00a0}450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1\u{202f}450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1'450 RPM"), Some(1450.0));
        assert_eq!(parse_number("1,250 A"), Some(1.25));
        assert_eq!(parse_number("1,250 GB"), Some(1.25));
        assert_eq!(parse_number("1,500 MB/s"), Some(1.5));
        assert_eq!(parse_number("0,850 W"), Some(0.85));
        assert_eq!(parse_number("1,050"), Some(1.05));
        assert_eq!(parse_number("1,180 V"), Some(1.18));
        assert_eq!(parse_number("NaN °C"), None);
        assert_eq!(parse_number("—"), None);
    }

    #[test]
    fn poller_flags_cached_fallback_and_recovered_from_miss_and_hardens_urls() {
        use std::net::TcpListener;
        use std::thread;

        assert_eq!(
            normalize_lhm_base_path("/lhm/data.json?token=abc#frag").unwrap(),
            "/lhm"
        );
        assert!(normalize_lhm_base_path("/lhm/bad path").is_err());
        assert!(normalize_lhm_base_path("/lhm\r\nX-Inject: 1").is_err());
        let (_, _, path_q) =
            parse_lhm_url("http://127.0.0.1:8085/sub/data.json?x=1/2#top").unwrap();
        assert_eq!(path_q, "/sub/data.json");

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = br#"{"Text":"Computer","Children":[{"Text":"AMD Ryzen","HardwareId":"/amdcpu/0","Children":[{"SensorId":"/amdcpu/0/temperature/2","Text":"Core (Tctl/Tdie)","Type":"Temperature","Value":"52.0 C"}]}]}"#;

        let server = thread::spawn(move || {
            // Poll 1: valid 200 OK
            if let Ok((mut s, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = s.read(&mut req);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(body);
            }
            // Poll 2: transient failure (drop immediately)
            if let Ok((s, _)) = listener.accept() {
                drop(s);
            }
            // Poll 3: LHM quick-restarted (< 4 s) and answers 200 OK again
            if let Ok((mut s, _)) = listener.accept() {
                let mut req = [0u8; 512];
                let _ = s.read(&mut req);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes());
                let _ = s.write_all(body);
            }
        });

        let url = format!("http://{addr}");
        let mut poller = SensorPoller::new();
        let s1 = poller.poll_arc(&url, None, false, 1.0);
        assert!(s1.lhm_connected);
        assert!(!s1.is_cached_fallback);
        assert!(!s1.recovered_from_miss);

        let s2 = poller.poll_arc(&url, None, false, 3.0);
        assert!(s2.lhm_connected);
        assert!(s2.is_cached_fallback);
        assert!(!s2.recovered_from_miss);

        let s3 = poller.poll_arc(&url, None, false, 5.0);
        assert!(s3.lhm_connected);
        assert!(!s3.is_cached_fallback);
        assert!(s3.recovered_from_miss);

        let _ = server.join();
    }
}
