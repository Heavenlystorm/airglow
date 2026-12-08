//! Sensor polling: LibreHardwareMonitor JSON tree (with Basic Auth) + native Windows sysinfo + demo fallback.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use sysinfo::{Networks, Pid, ProcessRefreshKind, ProcessesToUpdate, System, get_current_pid};

use crate::config::TempUnit;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorReading {
    pub id: String,
    pub name: String,
    pub hardware: String,
    pub hw_kind: String,
    pub sensor_type: String,
    pub unit: String,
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

impl Default for SensorSnapshot {
    fn default() -> Self {
        Self {
            online: false,
            lhm_connected: false,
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

/// Persistent HTTP/1.1 keep-alive client for LibreHardwareMonitor (`http://127.0.0.1:8085/data.json`).
/// Reuses one loopback TCP socket across 2s polls (eliminating ephemeral `TIME_WAIT` churn)
/// and transparently reconnects once if LHM closes an idle socket.
struct LhmKeepAliveClient {
    conn: Option<(SocketAddr, TcpStream)>,
    raw_buf: Vec<u8>,
    body_buf: Vec<u8>,
}

impl LhmKeepAliveClient {
    fn new() -> Self {
        Self {
            conn: None,
            raw_buf: Vec::with_capacity(80 * 1024),
            body_buf: Vec::with_capacity(80 * 1024),
        }
    }

    fn disconnect(&mut self) {
        self.conn = None;
    }

    fn fetch_bytes<'a>(&'a mut self, base_url: &str, auth_header: Option<&str>) -> Option<&'a [u8]> {
        let (addr, host, path) = parse_lhm_url(base_url)?;
        let mut req = String::with_capacity(128);
        req.push_str("GET ");
        req.push_str(&path);
        req.push_str(" HTTP/1.1\r\nHost: ");
        req.push_str(&host);
        req.push_str("\r\nConnection: keep-alive\r\n");
        if let Some(auth) = auth_header
            && !auth.is_empty()
            && !auth.contains('\r')
            && !auth.contains('\n')
        {
            req.push_str("Authorization: ");
            req.push_str(auth);
            req.push_str("\r\n");
        }
        req.push_str("\r\n");

        // Try reusing an existing keep-alive socket first; if stale/reset, retry once on a fresh socket.
        let had_existing = self
            .conn
            .as_ref()
            .is_some_and(|(cached_addr, _)| *cached_addr == addr);
        if !had_existing {
            self.conn = None;
        }

        let max_attempts = if had_existing { 2 } else { 1 };
        for attempt in 0..max_attempts {
            if self.conn.is_none() {
                let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(350)).ok()?;
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(Duration::from_millis(700)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(350)));
                self.conn = Some((addr, stream));
            }

            let ok = self.exchange_once(req.as_bytes());
            if ok {
                return Some(&self.body_buf);
            }
            self.disconnect();
            if attempt + 1 >= max_attempts {
                return None;
            }
        }
        None
    }

    fn exchange_once(&mut self, req_bytes: &[u8]) -> bool {
        let Some((_, mut stream)) = self.conn.take() else {
            return false;
        };
        let addr = stream.peer_addr().ok();

        if stream.write_all(req_bytes).is_err() {
            return false;
        }

        self.raw_buf.clear();
        let mut tmp = [0u8; 8192];
        let split = loop {
            if let Some(pos) = self.raw_buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if self.raw_buf.len() >= LHM_MAX_HEADER_BYTES {
                return false;
            }
            match stream.read(&mut tmp) {
                Ok(0) | Err(_) => return false,
                Ok(n) => self.raw_buf.extend_from_slice(&tmp[..n]),
            }
        };

        let Ok(head_str) = std::str::from_utf8(&self.raw_buf[..split]) else {
            return false;
        };
        let mut lines = head_str.lines();
        let status_line = lines.next().unwrap_or("");
        let status_ok = status_line
            .split_whitespace()
            .nth(1)
            .is_some_and(|code| code == "200");
        if !status_ok {
            return false;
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

        if is_chunked {
            self.body_buf.clear();
            let mut cursor = body_start;
            loop {
                let line_end = loop {
                    if let Some(rel) = self.raw_buf[cursor..].windows(2).position(|w| w == b"\r\n")
                    {
                        break cursor + rel;
                    }
                    if self.raw_buf.len() >= LHM_MAX_BODY_BYTES {
                        return false;
                    }
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => return false,
                        Ok(n) => self.raw_buf.extend_from_slice(&tmp[..n]),
                    }
                };
                let Ok(size_str) = std::str::from_utf8(&self.raw_buf[cursor..line_end]) else {
                    return false;
                };
                let size_hex = size_str.split(';').next().unwrap_or("").trim();
                let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
                    return false;
                };
                cursor = line_end + 2;
                if chunk_len == 0 {
                    // Consume trailing CRLF after terminating zero-length chunk
                    while self.raw_buf.len() < cursor + 2 {
                        match stream.read(&mut tmp) {
                            Ok(0) | Err(_) => {
                                keep_socket = false;
                                break;
                            }
                            Ok(n) => self.raw_buf.extend_from_slice(&tmp[..n]),
                        }
                    }
                    break;
                }
                if self.body_buf.len().saturating_add(chunk_len) > LHM_MAX_BODY_BYTES {
                    return false;
                }
                let needed = cursor + chunk_len + 2;
                while self.raw_buf.len() < needed {
                    match stream.read(&mut tmp) {
                        Ok(0) | Err(_) => return false,
                        Ok(n) => self.raw_buf.extend_from_slice(&tmp[..n]),
                    }
                }
                self.body_buf
                    .extend_from_slice(&self.raw_buf[cursor..cursor + chunk_len]);
                cursor += chunk_len + 2;
            }
        } else if let Some(cl) = content_length {
            if cl > LHM_MAX_BODY_BYTES {
                return false;
            }
            let have = self.raw_buf.len().saturating_sub(body_start);
            self.body_buf.clear();
            self.body_buf.reserve(cl);
            let copy_now = have.min(cl);
            self.body_buf
                .extend_from_slice(&self.raw_buf[body_start..body_start + copy_now]);
            if copy_now < cl {
                let start = self.body_buf.len();
                self.body_buf.resize(cl, 0);
                if stream.read_exact(&mut self.body_buf[start..]).is_err() {
                    return false;
                }
            }
        } else {
            // Unknown framing: read until EOF and do not reuse the socket.
            keep_socket = false;
            self.body_buf.clear();
            self.body_buf.extend_from_slice(&self.raw_buf[body_start..]);
            if read_to_end_bounded(
                &mut stream,
                &mut self.body_buf,
                LHM_MAX_BODY_BYTES,
                std::time::Instant::now() + LHM_READ_DEADLINE,
            )
            .is_err()
            {
                return false;
            }
        }

        if keep_socket && let Some(peer) = addr {
            self.conn = Some((peer, stream));
        }
        true
    }
}

fn parse_lhm_url(base_url: &str) -> Option<(SocketAddr, String, String)> {
    let trimmed = base_url.trim().trim_end_matches('/');
    let host_port = trimmed.strip_prefix("http://")?;
    let (host, path) = match host_port.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}/data.json")),
        None => (host_port, "/data.json".to_string()),
    };
    let normalized_host = if let Some(rest) = host.strip_prefix("localhost")
        && (rest.is_empty() || rest.starts_with(':'))
    {
        format!("127.0.0.1{rest}")
    } else {
        host.to_string()
    };
    let addr_str = if normalized_host.contains(':') {
        normalized_host
    } else {
        format!("{normalized_host}:8085")
    };
    let addr: SocketAddr = addr_str.parse().ok()?;
    Some((addr, host.to_string(), path))
}

pub struct SensorPoller {
    sys: System,
    networks: Networks,
    last_net_poll: Instant,
    current_pid: Option<Pid>,
    cached_cpu_name: String,
    ever_connected_lhm: bool,
    missed_lhm_polls: u8,
    last_lhm_snap: Option<Arc<SensorSnapshot>>,
    lhm_client: LhmKeepAliveClient,
}

impl SensorPoller {
    pub fn new() -> Self {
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
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Processor".to_string());
        let networks = Networks::new_with_refreshed_list();
        Self {
            sys,
            networks,
            last_net_poll: Instant::now(),
            current_pid,
            cached_cpu_name,
            ever_connected_lhm: false,
            missed_lhm_polls: 0,
            last_lhm_snap: None,
            lhm_client: LhmKeepAliveClient::new(),
        }
    }

    fn sample_self_process(&mut self) -> (f32, f32) {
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

    /// Polls LHM over a persistent HTTP/1.1 keep-alive connection using zero-DOM borrowed JSON
    /// deserialization and returns a shared `Arc<SensorSnapshot>` to avoid deep-cloning 200+
    /// sensor readings into `last_lhm_snap` and `airglow-engine`.
    pub fn poll_arc(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        demo_mode: bool,
        elapsed_s: f32,
    ) -> Arc<SensorSnapshot> {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let (app_cpu_pct, app_mem_mb) = self.sample_self_process();
        let cpu_load = self.sys.global_cpu_usage();
        let total_mem = self.sys.total_memory();
        let used_mem = self.sys.used_memory();
        let ram_load = if total_mem > 0 {
            (used_mem as f32 / total_mem as f32) * 100.0
        } else {
            0.0
        };
        let ram_total_gb = (total_mem > 0).then(|| total_mem as f32 / (1024.0 * 1024.0 * 1024.0));
        let ram_used_gb = (total_mem > 0).then(|| used_mem as f32 / (1024.0 * 1024.0 * 1024.0));

        let now = Instant::now();
        let net_dt = now.duration_since(self.last_net_poll).as_secs_f32().max(0.1);
        self.last_net_poll = now;
        self.networks.refresh(false);
        let mut rx_bytes = 0u64;
        let mut tx_bytes = 0u64;
        for data in self.networks.values() {
            rx_bytes = rx_bytes.saturating_add(data.received());
            tx_bytes = tx_bytes.saturating_add(data.transmitted());
        }
        let sys_net_down = rx_bytes as f32 / net_dt;
        let sys_net_up = tx_bytes as f32 / net_dt;

        if self.cached_cpu_name == "Processor"
            && let Some(brand) = self
                .sys
                .cpus()
                .first()
                .map(|c| c.brand().trim())
                .filter(|s| !s.is_empty())
        {
            self.cached_cpu_name = brand.to_string();
        }

        if let Some(json_bytes) = self.lhm_client.fetch_bytes(lhm_url, auth_header)
            && let Some(mut snap) = parse_lhm_bytes(json_bytes)
        {
            snap.online = true;
            snap.lhm_connected = true;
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
            if snap.net_down_bps.is_none() {
                snap.net_down_bps = Some(sys_net_down);
            }
            if snap.net_up_bps.is_none() {
                snap.net_up_bps = Some(sys_net_up);
            }
            if snap.cpu_name == "Processor" {
                snap.cpu_name = self.cached_cpu_name.clone();
            }
            snap.app_cpu_pct = app_cpu_pct;
            snap.app_mem_mb = app_mem_mb;
            self.ever_connected_lhm = true;
            self.missed_lhm_polls = 0;
            let arc = Arc::new(snap);
            self.last_lhm_snap = Some(Arc::clone(&arc));
            return arc;
        }

        // Once real LHM telemetry has been observed, never fall back to synthetic demo sine waves:
        // hold the last real LHM reading across up to 2 transient HTTP misses, then report offline.
        if self.ever_connected_lhm {
            self.missed_lhm_polls = self.missed_lhm_polls.saturating_add(1);
            if self.missed_lhm_polls <= 2
                && let Some(prev_arc) = self.last_lhm_snap.as_ref()
            {
                let mut prev = (**prev_arc).clone();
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
            return Arc::new(SensorSnapshot {
                online: false,
                lhm_connected: false,
                cpu_load,
                ram_load,
                ram_used_gb,
                ram_total_gb,
                net_down_bps: Some(sys_net_down),
                net_up_bps: Some(sys_net_up),
                cpu_name: self.cached_cpu_name.clone(),
                app_cpu_pct,
                app_mem_mb,
                ..SensorSnapshot::default()
            });
        }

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
                cpu_name: self.cached_cpu_name.clone(),
                gpu_name: "Demo GPU".to_string(),
                lhm_fan_channels: Vec::new(),
                readings: Vec::new(),
                app_cpu_pct,
                app_mem_mb,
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
            cpu_name: self.cached_cpu_name.clone(),
            app_cpu_pct,
            app_mem_mb,
            ..SensorSnapshot::default()
        })
    }

    /// Refreshes the persistent process table once (only when `collect_exes` or
    /// `check_conflicts` is true) and returns optional running exe names and conflicts.
    pub fn poll_processes(
        &mut self,
        collect_exes: bool,
        check_conflicts: bool,
    ) -> (Option<HashSet<String>>, Option<Vec<crate::system::ConflictingApp>>) {
        if !collect_exes && !check_conflicts {
            return (None, None);
        }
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

impl Default for SensorPoller {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn contains_ascii_icase(haystack: &str, needle_lower: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_lower.as_bytes();
    if nb.is_empty() {
        return true;
    }
    if hb.len() < nb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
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

fn parse_number(s: &str) -> Option<f32> {
    let mut buf = [0u8; 32];
    let mut len = 0usize;
    let mut started = false;
    for ch in s.chars() {
        if ch.is_ascii_digit() || (ch == '-' && !started) {
            started = true;
            if len < buf.len() {
                buf[len] = ch as u8;
                len += 1;
            }
        } else if (ch == '.' || ch == ',') && started {
            if len < buf.len() {
                buf[len] = b'.';
                len += 1;
            }
        } else if started {
            break;
        }
    }
    if len == 0 {
        return None;
    }
    std::str::from_utf8(&buf[..len]).ok()?.parse::<f32>().ok()
}

fn throughput_multiplier(val_str: &str) -> f32 {
    if contains_ascii_icase(val_str, "gb/s") {
        1024.0 * 1024.0 * 1024.0
    } else if contains_ascii_icase(val_str, "mb/s") {
        1024.0 * 1024.0
    } else if contains_ascii_icase(val_str, "kb/s") {
        1024.0
    } else {
        1.0
    }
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
        "current" => "A",
        "frequency" => "Hz",
        _ => "",
    }
}

fn is_igpu_name(name: &str) -> bool {
    contains_ascii_icase(name, "radeon(tm) graphics")
        || contains_ascii_icase(name, "intel(r) graphics")
        || contains_ascii_icase(name, "intel(r) uhd")
        || contains_ascii_icase(name, "intel(r) iris")
        || contains_ascii_icase(name, "arc(tm) graphics")
}

fn classify_hw_fields(hid: &str, img: &str, text: &str) -> Option<&'static str> {
    if contains_ascii_icase(hid, "cpu") || ends_with_ascii_icase(img, "cpu.png") {
        return Some("cpu");
    }
    if contains_ascii_icase(hid, "gpu")
        || ends_with_ascii_icase(img, "nvidia.png")
        || ends_with_ascii_icase(img, "ati.png")
        || ends_with_ascii_icase(img, "amd.png")
    {
        return Some(if is_igpu_name(text) { "igpu" } else { "gpu" });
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
    {
        return Some("cooler");
    }
    if !hid.is_empty() {
        return Some("other");
    }
    None
}

#[derive(Deserialize)]
struct LhmNode<'a> {
    #[serde(rename = "Text", default, borrow)]
    text: Option<Cow<'a, str>>,
    #[serde(rename = "HardwareId", default, borrow)]
    hardware_id: Option<Cow<'a, str>>,
    #[serde(rename = "ImageURL", default, borrow)]
    image_url: Option<Cow<'a, str>>,
    #[serde(rename = "SensorId", default, borrow)]
    sensor_id: Option<Cow<'a, str>>,
    #[serde(rename = "Type", default, borrow)]
    sensor_type: Option<Cow<'a, str>>,
    #[serde(rename = "Value", default, borrow)]
    value: Option<Cow<'a, str>>,
    #[serde(rename = "Children", default, borrow)]
    children: Vec<LhmNode<'a>>,
}

fn flatten_lhm_node(
    node: &LhmNode<'_>,
    hw_kind: &str,
    hw_name: &str,
    group: &str,
    out: &mut Vec<SensorReading>,
) {
    let text = node.text.as_deref().unwrap_or("");
    if !node.children.is_empty() {
        let mut cur_hw = hw_kind;
        let mut cur_name = hw_name;
        let hid = node.hardware_id.as_deref().unwrap_or("");
        let img = node.image_url.as_deref().unwrap_or("");
        if let Some(kind) = classify_hw_fields(hid, img, text) {
            cur_hw = kind;
            cur_name = text;
        }
        for child in &node.children {
            let next_group = if !child.children.is_empty() && child.hardware_id.is_none() {
                child.text.as_deref().unwrap_or(group)
            } else {
                group
            };
            flatten_lhm_node(child, cur_hw, cur_name, next_group, out);
        }
        return;
    }

    let Some(val_str) = node.value.as_deref() else {
        return;
    };
    let Some(mut val) = parse_number(val_str) else {
        return;
    };
    let sensor_type = node
        .sensor_type
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(group)
        .to_ascii_lowercase();
    if sensor_type == "throughput" {
        val *= throughput_multiplier(val_str);
    }
    let id = node
        .sensor_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{hw_name}/{group}/{text}"));

    let unit = sensor_unit(&sensor_type).to_string();
    out.push(SensorReading {
        id,
        name: text.to_string(),
        hardware: hw_name.to_string(),
        hw_kind: hw_kind.to_string(),
        sensor_type,
        unit,
        value: val,
    });
}

fn pick_sensor<'a>(
    readings: &'a [SensorReading],
    hw_kind: &str,
    type_word: &str,
    prefer: &[&str],
) -> Option<&'a SensorReading> {
    for word in prefer {
        if let Some(found) = readings.iter().find(|r| {
            r.hw_kind == hw_kind
                && r.sensor_type.contains(type_word)
                && contains_ascii_icase(&r.name, word)
        }) {
            return Some(found);
        }
    }
    readings
        .iter()
        .filter(|r| r.hw_kind == hw_kind && r.sensor_type.contains(type_word))
        .max_by(|a, b| a.value.total_cmp(&b.value))
}

/// Parses raw LibreHardwareMonitor `/data.json` bytes directly via zero-copy borrowed `LhmNode<'a>`
/// without allocating an intermediate `serde_json::Value` DOM.
pub fn parse_lhm_bytes(json_bytes: &[u8]) -> Option<SensorSnapshot> {
    let root: LhmNode<'_> = serde_json::from_slice(json_bytes).ok()?;
    let mut flat = Vec::with_capacity(256);
    flatten_lhm_node(&root, "other", "", "", &mut flat);
    Some(finalize_lhm_snapshot(flat))
}

fn finalize_lhm_snapshot(flat: Vec<SensorReading>) -> SensorSnapshot {
    let mut snap = SensorSnapshot::default();
    let has_discrete_gpu = flat.iter().any(|r| r.hw_kind == "gpu");
    let gpu_kind = if has_discrete_gpu { "gpu" } else { "igpu" };

    if let Some(cpu_r) = flat.iter().find(|r| r.hw_kind == "cpu" && !r.hardware.is_empty()) {
        snap.cpu_name = cpu_r.hardware.clone();
    }
    if let Some(gpu_r) = flat
        .iter()
        .find(|r| r.hw_kind == gpu_kind && !r.hardware.is_empty())
    {
        snap.gpu_name = gpu_r.hardware.clone();
    }

    snap.cpu_temp = pick_sensor(
        &flat,
        "cpu",
        "temperature",
        &["tctl/tdie", "tdie", "package", "core max"],
    )
    .map(|r| r.value);
    snap.cpu_load = pick_sensor(&flat, "cpu", "load", &["total"])
        .map(|r| r.value)
        .unwrap_or(0.0);
    snap.cpu_power_w = pick_sensor(&flat, "cpu", "power", &["package"]).map(|r| r.value);

    snap.gpu_temp =
        pick_sensor(&flat, gpu_kind, "temperature", &["gpu core", "edge", "core"]).map(|r| r.value);
    snap.gpu_hotspot = pick_sensor(
        &flat,
        gpu_kind,
        "temperature",
        &["hot spot", "hotspot", "junction"],
    )
    .map(|r| r.value);
    snap.gpu_load = pick_sensor(&flat, gpu_kind, "load", &["gpu core", "core", "d3d 3d"])
        .map(|r| r.value)
        .unwrap_or(0.0);
    snap.gpu_power_w = pick_sensor(
        &flat,
        gpu_kind,
        "power",
        &["gpu package", "gpu power", "board power", "package", "total"],
    )
    .map(|r| r.value);

    // Liquid coolant: never CPU/GPU/storage/memory/network, must be in 5..=85 C
    snap.liquid_temp = flat
        .iter()
        .find(|r| {
            r.sensor_type.contains("temperature")
                && !matches!(
                    r.hw_kind.as_str(),
                    "cpu" | "gpu" | "igpu" | "storage" | "memory" | "network"
                )
                && (contains_ascii_icase(&r.name, "liquid")
                    || contains_ascii_icase(&r.name, "coolant")
                    || contains_ascii_icase(&r.name, "water"))
                && (5.0..=85.0).contains(&r.value)
        })
        .map(|r| r.value);

    // Drive temperature (SSD/NVMe)
    snap.ssd_temp = pick_sensor(
        &flat,
        "storage",
        "temperature",
        &["composite", "temperature"],
    )
    .map(|r| r.value);

    // Network download/upload throughput from LHM (if present)
    snap.net_down_bps = pick_sensor(&flat, "network", "throughput", &["download"]).map(|r| r.value);
    snap.net_up_bps = pick_sensor(&flat, "network", "throughput", &["upload"]).map(|r| r.value);

    if let (Some(c), Some(g)) = (snap.cpu_power_w, snap.gpu_power_w) {
        snap.total_power_w = Some(c + g + 30.0);
    }

    // LHM controllable fan/pump channels (excluding GPU fans)
    let by_id: HashMap<&str, &SensorReading> =
        flat.iter().map(|r| (r.id.as_str(), r)).collect();
    for r in &flat {
        if !matches!(r.sensor_type.as_str(), "control" | "controls")
            || matches!(r.hw_kind.as_str(), "gpu" | "igpu")
        {
            continue;
        }
        let fan_candidate = if r.id.contains("/control/") {
            Some(r.id.replace("/control/", "/fan/"))
        } else {
            None
        };
        let paired_fan = fan_candidate
            .as_deref()
            .and_then(|fid| by_id.get(fid).copied());
        let is_pump = contains_ascii_icase(&r.name, "pump")
            || paired_fan.is_some_and(|f| contains_ascii_icase(&f.name, "pump"));
        snap.lhm_fan_channels.push(LhmFanReading {
            id: r.id.clone(),
            name: r.name.clone(),
            hardware: r.hardware.clone(),
            fan_id: paired_fan.map(|f| f.id.clone()),
            rpm: paired_fan.map(|f| f.value.round().clamp(0.0, u16::MAX as f32) as u16),
            duty: Some(r.value),
            is_pump,
        });
    }

    snap.readings = flat;
    snap
}

#[cfg(test)]
mod tests {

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
}
