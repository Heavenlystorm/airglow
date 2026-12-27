//! LibreHardwareMonitor motherboard & AIO fan control client matching `lhmfans.py`.
//!
//! Controls motherboard Super I/O fan headers and LHM-supported cooler/hub pumps & fans
//! via LHM's local web server (`POST /Sensor?action=Set&id=...&value=...`), and cleanly
//! hands channels back to BIOS/hardware control (`value=null`) when deselected or on exit.

use crate::config::MIN_FAN_DUTY;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub const MAX_LHM_CHANNELS: usize = 32;
pub const RESEND_INTERVAL: Duration = Duration::from_secs(30);
pub const RETRY_BACKOFF: Duration = Duration::from_secs(15);
pub const SENDS_PER_TICK: usize = 6;
pub const HTTP_TIMEOUT: Duration = Duration::from_millis(600);
pub const DEFAULT_DROP_FAILSAFE_DUTY: u8 = 60;
const RELEASE_AFTER_STREAM_CLOSE_CAP: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum ChannelMode {
    /// Leave the channel under BIOS / cooler firmware control.
    #[default]
    Auto,
    /// Follow Airglow's active fan curve.
    Curve,
    /// Hold a constant duty cycle (20..=100%), suited for AIO pumps.
    Steady(u8),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LhmFanChannel {
    pub id: String,
    pub name: String,
    pub hardware: String,
    pub rpm: Option<u32>,
    pub duty: Option<f32>,
    pub is_pump: bool,
    pub mode: ChannelMode,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeaderKind {
    Fan,
    Pump,
    NonFan,
    Unknown,
}

/// Inspect the channel label, never the cooler's hardware name. A single
/// AIO device can expose both a pump and several ordinary radiator fans.
fn header_kind(label: &str) -> HeaderKind {
    let lower = label.to_lowercase();
    let mut pump = false;
    let mut aio = false;
    let mut fan = false;
    let mut previous = "";
    for word in lower.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()) {
        match word {
            "led" | "leds" | "rgb" | "argb" | "rgbw" | "lighting" | "light" | "lights"
            | "backlight" | "brightness" | "dimmer" | "illumination" | "beleuchtung"
            | "helligkeit" | "éclairage" | "voltage" | "spannung" | "vcore" | "clock"
            | "frequency" | "temperature" | "limit" | "powerlimit" => return HeaderKind::NonFan,
            "aio" => aio = true,
            "fan" | "fans" | "cpufan" | "sysfan" | "chafan" | "chassisfan" | "casefan"
            | "aiofan" | "pwrfan" | "cpuopt" | "ventilator" | "ventilateur" | "ventilador"
            | "ventola" | "вентилятор" | "wiatrak" => fan = true,
            "opt" if previous == "cpu" => fan = true,
            _ => {
                pump |= word.contains("pump") || word.contains("pomp") || word.contains("bomba")
                    || word.contains("помпа") || word.contains("насос") || word.contains('泵')
                    || word.contains("ポンプ") || word.contains("펌프");
                fan |= word.ends_with("lüfter") || word.ends_with("luefter")
                    || word.ends_with("lufter") || word.contains("风扇")
                    || word.contains("風扇") || word.contains("ファン") || word.ends_with('팬');
            }
        }
        previous = word;
    }
    if pump || (aio && !fan) {
        HeaderKind::Pump
    } else if fan {
        HeaderKind::Fan
    } else {
        HeaderKind::Unknown
    }
}

/// A matching numeric index alone does not make an LED control a fan.
/// An ambiguous header remains available for an explicit individual choice.
pub(crate) fn control_is_pump(control: &str, tachometer: Option<&str>) -> Option<bool> {
    use HeaderKind::{NonFan, Pump};
    match (header_kind(control), tachometer.map(header_kind)) {
        (NonFan, _) | (_, Some(NonFan)) => None,
        (Pump, _) | (_, Some(Pump)) => Some(true),
        _ => Some(false),
    }
}

/// Shared by bulk enrollment and both phases of Auto-Tune. The pump flag
/// also covers a pump identified solely by the paired tachometer's label.
pub fn can_auto_enroll(name: &str, is_pump: bool) -> bool {
    !is_pump && header_kind(name) == HeaderKind::Fan
}

/// Validates an LHM control sensor ID (must start with `/`, 1..=200 chars, no control chars).
pub fn validate_sensor_id(sensor_id: &str) -> Result<()> {
    if sensor_id.is_empty()
        || sensor_id.len() > 200
        || !sensor_id.starts_with('/')
        || sensor_id.bytes().any(|b| b < 32)
    {
        bail!("invalid LibreHardwareMonitor sensor id");
    }
    Ok(())
}

/// Percent-encodes a query parameter component per RFC 3986.
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0F) as usize] as char);
            }
        }
    }
    out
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
pub(crate) fn control_matches_fan_id(control_id: &str, fan_id: &str) -> bool {
    let Some((prefix, suffix)) = control_id.split_once("/control/") else {
        return false;
    };
    fan_id
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix("/fan/"))
        .is_some_and(|rest| rest == suffix)
}

/// Extracts all controllable non-GPU fan and pump channels from an LHM `data.json` tree.
pub fn parse_lhm_fan_channels(
    root: &Value,
    configured: &BTreeMap<String, ChannelMode>,
) -> Vec<LhmFanChannel> {
    struct FlatSensor<'a> {
        id: &'a str,
        name: &'a str,
        hardware: &'a str,
        value: Option<f32>,
    }

    fn parse_val(s: &str) -> Option<f32> {
        crate::sensors::parse_lhm_number(s)
    }

    fn walk<'a>(
        node: &'a Value,
        hw_name: &'a str,
        is_gpu: bool,
        fans: &mut Vec<FlatSensor<'a>>,
        controls: &mut Vec<FlatSensor<'a>>,
    ) {
        let text = node.get("Text").and_then(Value::as_str).unwrap_or("");
        let hid = node.get("HardwareId").and_then(Value::as_str).unwrap_or("");
        let img = node.get("ImageURL").and_then(Value::as_str).unwrap_or("");

        let looks_like_cpu = contains_ascii_icase(text, "ryzen")
            || contains_ascii_icase(text, "core ")
            || contains_ascii_icase(text, "xeon")
            || contains_ascii_icase(text, "pentium")
            || contains_ascii_icase(text, "celeron")
            || contains_ascii_icase(text, "athlon")
            || contains_ascii_icase(text, "threadripper")
            || contains_ascii_icase(text, "epyc")
            || contains_ascii_icase(img, "cpu");

        let img_is_gpu = contains_ascii_icase(img, "nvidia")
            || contains_ascii_icase(img, "ati")
            || contains_ascii_icase(img, "gpu")
            || (contains_ascii_icase(img, "intel") && !looks_like_cpu);

        let (next_hw, next_gpu) = if !hid.is_empty() {
            let gpu = contains_ascii_icase(hid, "gpu") || img_is_gpu;
            (if text.is_empty() { hw_name } else { text }, gpu)
        } else if img_is_gpu {
            (if text.is_empty() { hw_name } else { text }, true)
        } else {
            (hw_name, is_gpu)
        };

        if let Some(children) = node.get("Children").and_then(Value::as_array)
            && !children.is_empty()
        {
            for child in children {
                walk(child, next_hw, next_gpu, fans, controls);
            }
            return;
        }

        let Some(id) = node.get("SensorId").and_then(Value::as_str) else {
            return;
        };
        let sensor_type = node.get("Type").and_then(Value::as_str).unwrap_or("");
        let is_fan =
            sensor_type.eq_ignore_ascii_case("fan") || sensor_type.eq_ignore_ascii_case("fans");
        let is_control = sensor_type.eq_ignore_ascii_case("control")
            || sensor_type.eq_ignore_ascii_case("controls");
        if !is_fan && !is_control {
            return;
        }
        let value = node
            .get("Value")
            .and_then(Value::as_str)
            .and_then(parse_val);
        let sensor = FlatSensor {
            id,
            name: text,
            hardware: next_hw,
            value,
        };
        if is_fan {
            fans.push(sensor);
        } else if !next_gpu && !contains_ascii_icase(id, "/gpu") {
            controls.push(sensor);
        }
    }

    let mut fans = Vec::with_capacity(16);
    let mut controls = Vec::with_capacity(16);
    walk(root, "", false, &mut fans, &mut controls);

    let mut channels = Vec::with_capacity(controls.len());
    for s in &controls {
        let paired_fan = fans.iter().find(|f| control_matches_fan_id(s.id, f.id));
        let rpm = paired_fan
            .and_then(|f| f.value)
            .filter(|v| *v >= 0.0)
            .map(|v| v.round() as u32);
        let Some(is_pump) = control_is_pump(s.name, paired_fan.map(|f| f.name)) else {
            continue;
        };
        let mode = configured.get(s.id).copied().unwrap_or(ChannelMode::Auto);

        channels.push(LhmFanChannel {
            id: s.id.to_string(),
            name: s.name.to_string(),
            hardware: s.hardware.to_string(),
            rpm,
            duty: s.value,
            is_pump,
            mode,
        });
    }

    channels
}

/// Sends a duty percentage (`min_duty..=100`, where `min_duty <= 20`) to a single
/// LibreHardwareMonitor control sensor.
pub fn set_channel_duty_with_floor(
    lhm_url: &str,
    auth_header: Option<&str>,
    sensor_id: &str,
    duty: u8,
    min_duty: u8,
) -> Result<()> {
    validate_sensor_id(sensor_id)?;
    let clamped = duty.clamp(min_duty.min(MIN_FAN_DUTY), 100);
    post_lhm_sensor_set(lhm_url, auth_header, sensor_id, &clamped.to_string())
}

/// Sends a duty percentage (`20..=100`) to a single LibreHardwareMonitor control sensor.
pub fn set_channel_duty(
    lhm_url: &str,
    auth_header: Option<&str>,
    sensor_id: &str,
    duty: u8,
) -> Result<()> {
    set_channel_duty_with_floor(lhm_url, auth_header, sensor_id, duty, MIN_FAN_DUTY)
}

/// Hands a LibreHardwareMonitor control sensor back to its own BIOS/firmware control (`value=null`).
pub fn restore_auto(lhm_url: &str, auth_header: Option<&str>, sensor_id: &str) -> Result<()> {
    validate_sensor_id(sensor_id)?;
    post_lhm_sensor_set(lhm_url, auth_header, sensor_id, "null")
}

#[derive(Deserialize)]
struct LhmSetReply<'a> {
    #[serde(default, borrow)]
    result: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    message: Option<Cow<'a, str>>,
}

#[derive(Clone)]
struct ParsedLhmEndpoint {
    addr: SocketAddr,
    host_header: String,
    base_path: String,
}

fn validate_lhm_auth_header(auth_header: Option<&str>) -> Result<Option<&str>> {
    let Some(raw) = auth_header else {
        return Ok(None);
    };
    if raw.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
        bail!("LHM Authorization header must not contain CR/LF or NUL characters");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed
        .bytes()
        .any(|b| (b < b' ' && b != b'\t') || b == 0x7F)
    {
        bail!("LHM Authorization header contains invalid control characters");
    }
    Ok(Some(trimmed))
}

fn parse_lhm_endpoint(lhm_url: &str) -> Result<ParsedLhmEndpoint> {
    let trimmed = lhm_url.trim();
    if trimmed.bytes().any(|b| b < b' ' || b == 0x7F) {
        bail!("Invalid LHM URL (contains control characters)");
    }
    let after_scheme = trimmed
        .get(..7)
        .filter(|p| p.eq_ignore_ascii_case("http://"))
        .map(|_| &trimmed[7..])
        .context("LHM URL must use http://")?;
    let without_qf = after_scheme
        .split_once(['?', '#'])
        .map_or(after_scheme, |(before, _)| before)
        .trim_end_matches('/');
    let (host_port, raw_path) = match without_qf.split_once('/') {
        Some((hp, p)) => (hp, p),
        None => (without_qf, ""),
    };

    let (addr, host_header) = crate::sensors::resolve_lhm_host_port(host_port)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let base_path = crate::sensors::normalize_lhm_base_path(raw_path)
        .map_err(|e| anyhow::anyhow!("{e}"))?;

    Ok(ParsedLhmEndpoint {
        addr,
        host_header,
        base_path,
    })
}

fn build_sensor_set_request(
    lhm_url: &str,
    auth_header: Option<&str>,
    sensor_id: &str,
    value_param: &str,
) -> Result<(SocketAddr, String)> {
    let ep = parse_lhm_endpoint(lhm_url)?;
    sensor_set_request_at(&ep, auth_header, sensor_id, value_param)
}

fn sensor_set_request_at(
    ep: &ParsedLhmEndpoint,
    auth_header: Option<&str>,
    sensor_id: &str,
    value_param: &str,
) -> Result<(SocketAddr, String)> {
    let valid_auth = validate_lhm_auth_header(auth_header)?;
    let query = format!(
        "action=Set&id={}&value={}",
        url_encode(sensor_id),
        url_encode(value_param)
    );
    let target = format!("{}/Sensor?{query}", ep.base_path);

    let mut req = format!(
        "POST {target} HTTP/1.1\r\nHost: {}\r\nContent-Length: 0\r\nConnection: close\r\n",
        ep.host_header
    );
    if let Some(auth) = valid_auth {
        req.push_str("Authorization: ");
        req.push_str(auth);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");

    Ok((ep.addr, req))
}

fn parse_lhm_json_reply(body_bytes: &[u8]) -> Result<()> {
    let reply: LhmSetReply<'_> = serde_json::from_slice(body_bytes)
        .context("LibreHardwareMonitor returned invalid JSON")?;
    if reply.result.as_deref() != Some("ok") {
        let msg = reply
            .message
            .as_deref()
            .unwrap_or("LibreHardwareMonitor refused")
            .lines()
            .next()
            .unwrap_or("LibreHardwareMonitor refused");
        let short: String = msg.chars().take(200).collect();
        bail!("{short}");
    }
    Ok(())
}

fn parse_lhm_http_response(raw: &[u8]) -> Result<()> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("malformed HTTP response from LibreHardwareMonitor")?;
    let header_text = String::from_utf8_lossy(&raw[..split]);
    let status_line = header_text.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    if status_code != 200 {
        bail!("LibreHardwareMonitor answered HTTP {status_code}");
    }

    let is_chunked = header_text.lines().skip(1).any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.trim().eq_ignore_ascii_case("transfer-encoding")
                && contains_ascii_icase(v, "chunked")
        })
    });

    if is_chunked {
        let decoded = decode_chunked(&raw[split + 4..]);
        parse_lhm_json_reply(&decoded)
    } else {
        parse_lhm_json_reply(&raw[split + 4..])
    }
}

fn post_lhm_sensor_set(
    lhm_url: &str,
    auth_header: Option<&str>,
    sensor_id: &str,
    value_param: &str,
) -> Result<()> {
    let (addr, req) = build_sensor_set_request(lhm_url, auth_header, sensor_id, value_param)?;
    send_sensor_request(addr, &req, None)
}

fn send_sensor_request(addr: SocketAddr, req: &str, deadline: Option<Instant>) -> Result<()> {
    let timeout = || {
        let left = deadline.map_or(HTTP_TIMEOUT, |d| d.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            bail!("LibreHardwareMonitor handover deadline reached");
        }
        Ok(left.min(HTTP_TIMEOUT))
    };
    let mut stream = TcpStream::connect_timeout(&addr, timeout()?)
        .context("LibreHardwareMonitor didn't answer (connect)")?;
    let _ = stream.set_nodelay(true);
    stream.set_read_timeout(Some(crate::sensors::LHM_READ_DEADLINE))?;
    stream.set_write_timeout(Some(timeout()?))?;
    stream
        .write_all(req.as_bytes())
        .context("LibreHardwareMonitor didn't answer (write)")?;

    let mut raw = Vec::with_capacity(512);
    crate::sensors::read_to_end_bounded(
        &mut stream,
        &mut raw,
        crate::sensors::LHM_MAX_BODY_BYTES,
        deadline.unwrap_or_else(|| Instant::now() + crate::sensors::LHM_READ_DEADLINE),
    )
    .context("LibreHardwareMonitor didn't answer (read)")?;

    parse_lhm_http_response(&raw)
}

/// Persistent HTTP/1.1 keep-alive POST client for LHM fan control writes.
/// Reuses one loopback TCP socket (`TCP_NODELAY`), caches parsed endpoint & percent-encoded
/// sensor IDs, enforces strict `HTTP_TIMEOUT` (600ms) overall deadline, and avoids `Value` DOMs.
struct LhmPostClient {
    conn: Option<(SocketAddr, TcpStream)>,
    cached_url: String,
    cached_endpoint: Option<ParsedLhmEndpoint>,
    encoded_ids: HashMap<String, String>,
    req_buf: Vec<u8>,
    resp_buf: Vec<u8>,
    chunk_buf: Vec<u8>,
}

enum PostOutcome {
    Ok,
    /// LHM answered with HTTP non-200 or JSON refusal (host is reachable).
    Rejected(anyhow::Error),
    /// Peer accepted TCP and closed/reset the stream mid-reply (single-request drop;
    /// host may still answer subsequent channels on a fresh socket).
    StreamClosed(anyhow::Error),
    /// Host unreachable (invalid endpoint, connect refused/timed out, or read/write timed out).
    Transport(anyhow::Error),
}

fn read_more_http_bytes(
    stream: &mut TcpStream,
    resp_buf: &mut Vec<u8>,
    tmp: &mut [u8],
    deadline: Instant,
) -> std::result::Result<(), PostOutcome> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(PostOutcome::Transport(anyhow::anyhow!(
            "LibreHardwareMonitor didn't answer (read)"
        )));
    }
    let _ = stream.set_read_timeout(Some(left.max(Duration::from_millis(1))));
    loop {
        match stream.read(tmp) {
            Ok(0) => {
                return Err(PostOutcome::StreamClosed(anyhow::anyhow!(
                    "LibreHardwareMonitor didn't answer (read)"
                )));
            }
            Ok(n) => {
                resp_buf.extend_from_slice(&tmp[..n]);
                return Ok(());
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                if Instant::now() >= deadline {
                    return Err(PostOutcome::Transport(anyhow::anyhow!(
                        "LibreHardwareMonitor didn't answer (read)"
                    )));
                }
            }
            Err(e) => {
                let kind = e.kind();
                let err =
                    anyhow::Error::new(e).context("LibreHardwareMonitor didn't answer (read)");
                if matches!(
                    kind,
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) {
                    return Err(PostOutcome::StreamClosed(err));
                }
                return Err(PostOutcome::Transport(err));
            }
        }
    }
}

impl LhmPostClient {
    fn new() -> Self {
        Self {
            conn: None,
            cached_url: String::new(),
            cached_endpoint: None,
            encoded_ids: HashMap::new(),
            req_buf: Vec::new(),
            resp_buf: Vec::new(),
            chunk_buf: Vec::new(),
        }
    }

    fn post_sensor_set(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        sensor_id: &str,
        value_param: &str,
    ) -> PostOutcome {
        if let Err(e) = validate_sensor_id(sensor_id) {
            return PostOutcome::Rejected(e);
        }
        let valid_auth = match validate_lhm_auth_header(auth_header) {
            Ok(a) => a,
            Err(e) => return PostOutcome::Rejected(e),
        };
        if self.cached_url != lhm_url || self.cached_endpoint.is_none() {
            self.cached_url.clear();
            self.cached_url.push_str(lhm_url);
            self.conn = None;
            match parse_lhm_endpoint(lhm_url) {
                Ok(ep) => self.cached_endpoint = Some(ep),
                Err(e) => {
                    self.cached_endpoint = None;
                    return PostOutcome::Transport(e);
                }
            }
        }
        let Some(ref ep) = self.cached_endpoint else {
            return PostOutcome::Transport(anyhow::anyhow!("LHM endpoint unavailable"));
        };
        let addr = ep.addr;

        if !self.encoded_ids.contains_key(sensor_id) {
            self.encoded_ids
                .insert(sensor_id.to_string(), url_encode(sensor_id));
        }
        let encoded_id = self.encoded_ids[sensor_id].as_str();

        self.req_buf.clear();
        self.req_buf.extend_from_slice(b"POST ");
        self.req_buf.extend_from_slice(ep.base_path.as_bytes());
        self.req_buf.extend_from_slice(b"/Sensor?action=Set&id=");
        self.req_buf.extend_from_slice(encoded_id.as_bytes());
        self.req_buf.extend_from_slice(b"&value=");
        self.req_buf.extend_from_slice(value_param.as_bytes());
        self.req_buf.extend_from_slice(b" HTTP/1.1\r\nHost: ");
        self.req_buf.extend_from_slice(ep.host_header.as_bytes());
        self.req_buf
            .extend_from_slice(b"\r\nContent-Length: 0\r\nConnection: keep-alive\r\n");
        if let Some(auth) = valid_auth {
            self.req_buf.extend_from_slice(b"Authorization: ");
            self.req_buf.extend_from_slice(auth.as_bytes());
            self.req_buf.extend_from_slice(b"\r\n");
        }
        self.req_buf.extend_from_slice(b"\r\n");

        let had_existing = self
            .conn
            .as_ref()
            .is_some_and(|(cached, _)| *cached == addr);
        if !had_existing {
            self.conn = None;
        }

        let max_attempts = if had_existing { 2 } else { 1 };
        for attempt in 0..max_attempts {
            if self.conn.is_none() {
                let stream = match TcpStream::connect_timeout(&addr, HTTP_TIMEOUT) {
                    Ok(s) => s,
                    Err(e) => {
                        return PostOutcome::Transport(
                            anyhow::Error::new(e)
                                .context("LibreHardwareMonitor didn't answer (connect)"),
                        );
                    }
                };
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(HTTP_TIMEOUT));
                let _ = stream.set_write_timeout(Some(HTTP_TIMEOUT));
                self.conn = Some((addr, stream));
            }

            match self.exchange_once() {
                PostOutcome::Ok => return PostOutcome::Ok,
                PostOutcome::Rejected(e) => return PostOutcome::Rejected(e),
                PostOutcome::StreamClosed(e) => {
                    self.conn = None;
                    if attempt + 1 >= max_attempts {
                        return PostOutcome::StreamClosed(e);
                    }
                }
                PostOutcome::Transport(e) => {
                    // Host timed out or failed at the transport layer: don't pay another
                    // full read deadline retrying immediately.
                    self.conn = None;
                    return PostOutcome::Transport(e);
                }
            }
        }
        PostOutcome::Transport(anyhow::anyhow!("LibreHardwareMonitor didn't answer"))
    }

    fn exchange_once(&mut self) -> PostOutcome {
        let Some((peer, mut stream)) = self.conn.take() else {
            return PostOutcome::Transport(anyhow::anyhow!("no connection"));
        };

        if let Err(e) = stream.write_all(&self.req_buf) {
            let kind = e.kind();
            let err = anyhow::Error::new(e).context("LibreHardwareMonitor didn't answer (write)");
            if matches!(
                kind,
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::BrokenPipe
            ) {
                return PostOutcome::StreamClosed(err);
            }
            return PostOutcome::Transport(err);
        }

        // Same reply budget as the sensor poll: a busy LHM can take a few seconds to answer.
        let deadline = Instant::now() + crate::sensors::LHM_READ_DEADLINE;
        self.resp_buf.clear();
        let mut tmp = [0u8; 2048];
        let mut scan_from = 0usize;
        let split = loop {
            if let Some(rel) = self.resp_buf[scan_from..]
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
            {
                break scan_from + rel;
            }
            scan_from = self.resp_buf.len().saturating_sub(3);
            if self.resp_buf.len() >= 16 * 1024 {
                return PostOutcome::Rejected(anyhow::anyhow!(
                    "malformed HTTP response from LibreHardwareMonitor"
                ));
            }
            if let Err(outcome) =
                read_more_http_bytes(&mut stream, &mut self.resp_buf, &mut tmp, deadline)
            {
                return outcome;
            }
        };

        let header_text = String::from_utf8_lossy(&self.resp_buf[..split]);
        let mut lines = header_text.lines();
        let status_line = lines.next().unwrap_or("");
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);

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
        drop(header_text);

        let body_start = split + 4;
        let mut keep_socket = !server_close;

        let body_result: std::result::Result<bool, anyhow::Error> = if is_chunked {
            self.chunk_buf.clear();
            let mut cursor = body_start;
            loop {
                let mut line_scan = cursor;
                let line_end = loop {
                    if let Some(rel) = self.resp_buf[line_scan..]
                        .windows(2)
                        .position(|w| w == b"\r\n")
                    {
                        break line_scan + rel;
                    }
                    line_scan = self.resp_buf.len().saturating_sub(1).max(cursor);
                    if self.resp_buf.len() >= crate::sensors::LHM_MAX_BODY_BYTES {
                        return PostOutcome::Transport(anyhow::anyhow!(
                            "LibreHardwareMonitor response too large"
                        ));
                    }
                    if let Err(outcome) =
                        read_more_http_bytes(&mut stream, &mut self.resp_buf, &mut tmp, deadline)
                    {
                        return outcome;
                    }
                };
                let size_str = String::from_utf8_lossy(&self.resp_buf[cursor..line_end]);
                let size_hex = size_str.split(';').next().unwrap_or("").trim();
                let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
                    return PostOutcome::Transport(anyhow::anyhow!(
                        "LibreHardwareMonitor didn't answer (read)"
                    ));
                };
                cursor = line_end + 2;
                if chunk_len == 0 {
                    // Consume any optional HTTP trailers plus the final empty CRLF line before
                    // returning this socket to the keep-alive pool.
                    let trailer_limit = cursor.saturating_add(16 * 1024);
                    loop {
                        let mut tscan = cursor;
                        let t_end = loop {
                            if let Some(rel) = self.resp_buf[tscan..]
                                .windows(2)
                                .position(|w| w == b"\r\n")
                            {
                                break tscan + rel;
                            }
                            tscan = self.resp_buf.len().saturating_sub(1).max(cursor);
                            if self.resp_buf.len() >= trailer_limit {
                                keep_socket = false;
                                break 0;
                            }
                            if read_more_http_bytes(
                                &mut stream,
                                &mut self.resp_buf,
                                &mut tmp,
                                deadline,
                            )
                            .is_err()
                            {
                                keep_socket = false;
                                break 0;
                            }
                        };
                        if !keep_socket {
                            break;
                        }
                        let is_empty_line = t_end == cursor;
                        cursor = t_end + 2;
                        if is_empty_line {
                            break;
                        }
                    }
                    break;
                }
                let Some(needed) = cursor.checked_add(chunk_len).and_then(|v| v.checked_add(2))
                else {
                    return PostOutcome::Transport(anyhow::anyhow!(
                        "LibreHardwareMonitor didn't answer (read)"
                    ));
                };
                if needed > crate::sensors::LHM_MAX_BODY_BYTES {
                    return PostOutcome::Rejected(anyhow::anyhow!("response too large"));
                }
                while self.resp_buf.len() < needed {
                    if let Err(outcome) =
                        read_more_http_bytes(&mut stream, &mut self.resp_buf, &mut tmp, deadline)
                    {
                        return outcome;
                    }
                }
                self.chunk_buf
                    .extend_from_slice(&self.resp_buf[cursor..cursor + chunk_len]);
                cursor += chunk_len + 2;
            }
            if self.resp_buf.len() > cursor {
                keep_socket = false;
            }
            Ok(true)
        } else if let Some(cl) = content_length {
            if cl > crate::sensors::LHM_MAX_BODY_BYTES {
                return PostOutcome::Rejected(anyhow::anyhow!("response too large"));
            }
            let target_len = body_start + cl;
            while self.resp_buf.len() < target_len {
                let want = (target_len - self.resp_buf.len()).min(tmp.len());
                if let Err(outcome) = read_more_http_bytes(
                    &mut stream,
                    &mut self.resp_buf,
                    &mut tmp[..want],
                    deadline,
                ) {
                    return outcome;
                }
            }
            if self.resp_buf.len() > target_len {
                keep_socket = false;
            }
            Ok(false)
        } else {
            keep_socket = false;
            let cap = body_start.saturating_add(crate::sensors::LHM_MAX_BODY_BYTES);
            match crate::sensors::read_to_end_bounded(&mut stream, &mut self.resp_buf, cap, deadline)
            {
                Ok(()) => Ok(false),
                Err(e) => Err(
                    anyhow::Error::new(e).context("LibreHardwareMonitor didn't answer (read)")
                ),
            }
        };

        let used_chunk_buf = match body_result {
            Ok(v) => v,
            Err(e) => return PostOutcome::Transport(e),
        };

        if keep_socket {
            self.conn = Some((peer, stream));
        }

        if status_code != 200 {
            return PostOutcome::Rejected(anyhow::anyhow!(
                "LibreHardwareMonitor answered HTTP {status_code}"
            ));
        }

        let body_bytes = if used_chunk_buf {
            self.chunk_buf.as_slice()
        } else if let Some(cl) = content_length {
            &self.resp_buf[body_start..body_start + cl]
        } else {
            &self.resp_buf[body_start..]
        };

        match parse_lhm_json_reply(body_bytes) {
            Ok(()) => PostOutcome::Ok,
            Err(e) => PostOutcome::Rejected(e),
        }
    }
}

fn decode_chunked(mut data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(pos) = data.windows(2).position(|w| w == b"\r\n") {
        let size_str = String::from_utf8_lossy(&data[..pos]);
        let size_hex = size_str.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_hex, 16) else {
            break;
        };
        if size == 0 {
            break;
        }
        let start = pos + 2;
        let Some(end) = start.checked_add(size) else {
            out.extend_from_slice(&data[start..]);
            break;
        };
        if end > data.len() {
            out.extend_from_slice(&data[start..]);
            break;
        }
        out.extend_from_slice(&data[start..end]);
        data = data[end..]
            .strip_prefix(b"\r\n")
            .unwrap_or(&data[end..]);
    }
    out
}

/// Stateful controller that sends duties only on change (or every 30 s) over a persistent
/// HTTP/1.1 keep-alive connection, backs off dead channels, short-circuits on host transport
/// failure, and hands every driven channel back to BIOS/firmware control on shutdown.
pub struct LhmFanController {
    sent: HashMap<String, (Option<u8>, Option<Instant>)>,
    errors: HashMap<String, String>,
    retry_at: HashMap<String, Instant>,
    release_retry_at: HashMap<String, Instant>,
    // Failed Auto acknowledgements outlive a disconnected controller. Retain
    // only the server fingerprint and header, never an address or credentials.
    unconfirmed_auto: HashSet<(String, String)>,
    last_lhm_url: Option<String>,
    last_auth_header: Option<String>,
    min_duty: u8,
    failsafe_duty: u8,
    http: LhmPostClient,
    #[cfg(test)]
    attempt_counter: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
}

/// The endpoint belongs to the channel handover. A pending settings edit may
/// already point elsewhere by the time the shutdown or panic handler runs.
#[derive(Clone, Default)]
pub(crate) struct DrivenLhmChannels {
    pub url: String,
    pub auth: Option<String>,
    pub ids: Vec<String>,
    endpoint: Option<ParsedLhmEndpoint>,
}

impl DrivenLhmChannels {
    /// Only contact the endpoint that received the manual command. In
    /// particular, never block a panic hook on a second DNS lookup.
    pub(crate) fn emergency_release(&self, id: &str, deadline: Instant) {
        let Some(endpoint) = &self.endpoint else { return };
        if validate_sensor_id(id).is_err() || !self.ids.iter().any(|known| known == id) {
            return;
        }
        let post = |value, until| {
            let (addr, req) = sensor_set_request_at(endpoint, self.auth.as_deref(), id, value)?;
            send_sensor_request(addr, &req, Some(until))
        };
        // Reserve half the remaining time for a dropped Auto reply. The
        // original manual duty could already be 100% in a thermal emergency.
        let now = Instant::now();
        let auto_deadline = now + deadline.saturating_duration_since(now) / 2;
        if post("null", auto_deadline).is_err() && Instant::now() < deadline {
            let _ = post("100", deadline);
        }
    }
}

impl Default for LhmFanController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LhmFanController {
    fn drop(&mut self) {
        if self.sent.is_empty() {
            return;
        }
        if let Some(url) = self.last_lhm_url.clone()
            && !url.trim().is_empty()
        {
            let auth = self.last_auth_header.clone();
            let duty = self.failsafe_duty.clamp(DEFAULT_DROP_FAILSAFE_DUTY, 100);
            let _ = self.failsafe(&url, auth.as_deref(), duty);
        }
    }
}

impl LhmFanController {
    pub fn new() -> Self {
        Self {
            sent: HashMap::new(),
            errors: HashMap::new(),
            retry_at: HashMap::new(),
            release_retry_at: HashMap::new(),
            unconfirmed_auto: HashSet::new(),
            last_lhm_url: None,
            last_auth_header: None,
            min_duty: MIN_FAN_DUTY,
            failsafe_duty: DEFAULT_DROP_FAILSAFE_DUTY,
            http: LhmPostClient::new(),
            #[cfg(test)]
            attempt_counter: None,
        }
    }

    #[cfg(test)]
    fn set_test_attempt_counter(&mut self, counter: std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        self.attempt_counter = Some(counter);
    }

    /// Configures the minimum normal fan duty (`0..=MIN_FAN_DUTY`, default `20%`) allowed during
    /// active control. Emergency `failsafe()` and `Drop` still enforce `>= 20%` / `>= 60%`.
    pub fn set_min_duty(&mut self, min_duty: u8) {
        self.min_duty = min_duty.min(MIN_FAN_DUTY);
    }

    /// Configures the minimum emergency duty pushed on abnormal drop if driven channels remain
    /// unreleased. Clamped to `DEFAULT_DROP_FAILSAFE_DUTY..=100` (60..=100%) so a low sensor-loss
    /// failsafe setting can never weaken crash protection.
    pub fn set_failsafe_duty(&mut self, duty: u8) {
        self.failsafe_duty = duty.clamp(DEFAULT_DROP_FAILSAFE_DUTY, 100);
    }

    pub fn errors(&self) -> &HashMap<String, String> {
        &self.errors
    }

    pub fn driven_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.sent.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Protect one already-driven fan when telemetry fails but POST may still
    /// work. A lost acknowledgement leaves the actual setting uncertain.
    pub(crate) fn raise_driven_to(&mut self, sid: &str, floor: u8, deadline: Instant) -> bool {
        let Some((last, timestamp)) = self.sent.get_mut(sid) else {
            return false;
        };
        let target = match (*last, *timestamp) {
            (Some(duty), Some(_)) if duty >= floor => return true,
            (Some(_), Some(_)) => floor.clamp(MIN_FAN_DUTY, 100),
            _ => 100,
        };
        // A failed GET must not send a rescue command to a newly resolved
        // address. Each driven channel has its own share of the recovery time.
        let Some(endpoint) = self.http.cached_endpoint.as_ref() else {
            return false;
        };
        if self.last_lhm_url.as_deref() != Some(self.http.cached_url.as_str())
            || Instant::now() >= deadline
        {
            return false;
        }
        let result = validate_sensor_id(sid)
            .and_then(|_| {
                sensor_set_request_at(endpoint, self.last_auth_header.as_deref(), sid, &target.to_string())
            })
            .and_then(|(addr, req)| send_sensor_request(addr, &req, Some(deadline)));
        match result {
            Ok(()) => {
                *last = Some(target);
                *timestamp = Some(Instant::now());
                self.errors.remove(sid);
                self.retry_at.remove(sid);
                self.release_retry_at.remove(sid);
                true
            }
            Err(error) => {
                *timestamp = None;
                self.errors.insert(sid.to_string(), error.to_string());
                false
            }
        }
    }

    pub(crate) fn driven_channels(&self) -> DrivenLhmChannels {
        if self.sent.is_empty() {
            return DrivenLhmChannels::default();
        }
        DrivenLhmChannels {
            url: self.last_lhm_url.clone().unwrap_or_default(),
            auth: self.last_auth_header.clone(),
            ids: self.driven_ids(),
            endpoint: self.http.cached_endpoint.clone(),
        }
    }

    /// Return false if the previous server did not acknowledge every handover,
    /// even if a transport error made us forget the dead connection.
    pub(crate) fn release_driven_channels(&mut self) -> bool {
        self.release_remembered(true)
    }

    pub(crate) fn switch_source(&mut self) -> bool {
        let released = self.release_driven_channels();
        let pending = std::mem::take(&mut self.unconfirmed_auto);
        // Drop still provides a last-resort duty to a server that refused Auto.
        *self = Self::new();
        self.unconfirmed_auto = pending;
        released
    }

    pub(crate) fn has_unconfirmed_auto(&self) -> bool {
        !self.unconfirmed_auto.is_empty()
    }

    pub(crate) fn confirmed_duty(&self, sid: &str) -> Option<u8> {
        self.sent.get(sid).and_then(|&(last, _)| last)
    }

    /// Setup can be retried after a network failure. Keep the unconfirmed
    /// channels so a second attempt cannot report a spurious successful handoff.
    pub(crate) fn release_for_maintenance(&mut self) -> bool {
        self.release_remembered(false)
    }

    fn release_remembered(&mut self, forget_unreachable: bool) -> bool {
        if !self.sent.is_empty()
            && let Some(url) = self.last_lhm_url.clone()
        {
            let auth = self.last_auth_header.clone();
            return self.release_all_inner(&url, auth.as_deref(), forget_unreachable);
        }
        self.sent.is_empty()
    }

    /// Marks all currently driven channels as stale so they will be resent on the next `apply`,
    /// clearing any pending backoff windows.
    pub fn resend_all(&mut self) {
        for (_, ts) in self.sent.values_mut() {
            *ts = None;
        }
        self.retry_at.clear();
        self.release_retry_at.clear();
    }

    /// Applies `{sensor_id -> target_duty}`. Any previously driven channel missing from `targets`
    /// is handed back to Auto (`value=null`).
    pub fn apply(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        targets: &BTreeMap<String, u8>,
    ) {
        self.apply_inner(lhm_url, auth_header, targets, false);
    }

    /// Applies `{sensor_id -> target_duty}` without per-tick [`SENDS_PER_TICK`] throttling
    /// (used during active Fan Auto-Tune so channels 7+ receive step duties promptly) while
    /// still preserving dedup and rejection backoff.
    pub fn apply_unthrottled(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        targets: &BTreeMap<String, u8>,
    ) {
        self.apply_inner(lhm_url, auth_header, targets, true);
    }

    fn apply_inner(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        targets: &BTreeMap<String, u8>,
        bypass_budget: bool,
    ) {
        if !lhm_url.trim().is_empty() {
            if self.last_lhm_url.as_deref() != Some(lhm_url) {
                self.last_lhm_url = Some(lhm_url.to_string());
            }
            if self.last_auth_header.as_deref() != auth_header {
                self.last_auth_header = auth_header.map(str::to_string);
            }
        }
        let min_duty = self.min_duty;
        let mut http = std::mem::replace(&mut self.http, LhmPostClient::new());
        let mut host_down_err: Option<String> = None;
        #[cfg(test)]
        let counter = self.attempt_counter.clone();
        self.apply_with_classified(targets, false, bypass_budget, |sid, val| {
            if let Some(ref msg) = host_down_err {
                return Err((anyhow::anyhow!("{msg}"), false));
            }
            #[cfg(test)]
            if let Some(ref c) = counter {
                c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            let val_buf;
            let val_str = match val {
                Some(duty) => {
                    val_buf = duty.clamp(min_duty, 100).to_string();
                    val_buf.as_str()
                }
                None => "null",
            };
            match http.post_sensor_set(lhm_url, auth_header, sid, val_str) {
                PostOutcome::Ok => Ok(()),
                PostOutcome::Rejected(e) => Err((e, true)),
                PostOutcome::StreamClosed(e) | PostOutcome::Transport(e) => {
                    host_down_err = Some(e.to_string());
                    Err((e, false))
                }
            }
        });
        self.http = http;
    }

    /// Immediately pushes every currently driven channel to at least `duty` (e.g. shutdown failsafe).
    ///
    /// Keeps trying remaining channels if LHM rejects or drops an individual reply, but
    /// short-circuits on the first host-level transport error (refused/timeout/unreachable) so
    /// abnormal drop or shutdown cannot block sequentially across all `N` channels on a dead host.
    pub fn failsafe(&mut self, lhm_url: &str, auth_header: Option<&str>, duty: u8) -> usize {
        if self.sent.is_empty() {
            return 0;
        }
        let mut http = std::mem::replace(&mut self.http, LhmPostClient::new());
        let mut host_down_err: Option<String> = None;
        #[cfg(test)]
        let counter = self.attempt_counter.clone();
        let updated = self.failsafe_with(duty, |sid, val| {
            if let Some(ref msg) = host_down_err {
                bail!("{msg}");
            }
            #[cfg(test)]
            if let Some(ref c) = counter {
                c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            let val_buf;
            let val_str = match val {
                Some(d) => {
                    val_buf = d.clamp(MIN_FAN_DUTY, 100).to_string();
                    val_buf.as_str()
                }
                None => "null",
            };
            match http.post_sensor_set(lhm_url, auth_header, sid, val_str) {
                PostOutcome::Ok => Ok(()),
                PostOutcome::Rejected(e) | PostOutcome::StreamClosed(e) => Err(e),
                PostOutcome::Transport(e) => {
                    host_down_err = Some(e.to_string());
                    Err(e)
                }
            }
        });
        self.http = http;
        updated
    }

    /// Hands every channel Airglow drove back to its own control (`value=null`), short-circuiting
    /// immediately on the first transport error so a closed or hung LHM server never stalls across
    /// all `N` channels sequentially.
    pub fn release_all(&mut self, lhm_url: &str, auth_header: Option<&str>) {
        self.release_all_inner(lhm_url, auth_header, false);
    }

    /// Hands every channel Airglow drove back to BIOS/firmware control (`value=null`) during
    /// application exit or Windows shutdown, short-circuiting on the first transport error.
    ///
    /// If LHM is unreachable or unresponsive during shutdown, clears the tracked driven-channel
    /// set so a subsequent shutdown pass or [`Drop`] will not re-attempt `failsafe()` against the
    /// same dead socket. Channels rejected by a *live* LHM server remain tracked so `Drop` can
    /// still push emergency failsafe duty to them.
    pub fn release_all_for_shutdown(&mut self, lhm_url: &str, auth_header: Option<&str>) {
        self.release_all_inner(lhm_url, auth_header, true);
    }

    fn release_all_inner(
        &mut self,
        lhm_url: &str,
        auth_header: Option<&str>,
        clear_on_transport_error: bool,
    ) -> bool {
        if self.sent.is_empty() {
            return true;
        }
        if lhm_url.trim().is_empty() {
            if clear_on_transport_error {
                self.sent.clear();
                self.retry_at.clear();
                self.release_retry_at.clear();
            }
            return false;
        }
        let mut http = std::mem::replace(&mut self.http, LhmPostClient::new());
        let mut host_down_err: Option<String> = None;
        let mut stream_closed_deadline: Option<Instant> = None;
        #[cfg(test)]
        let counter = self.attempt_counter.clone();
        self.release_all_with(|sid| {
            if let Some(ref msg) = host_down_err {
                bail!("{msg}");
            }
            if let Some(dl) = stream_closed_deadline
                && Instant::now() >= dl
            {
                bail!("LibreHardwareMonitor release deadline reached after stream close");
            }
            #[cfg(test)]
            if let Some(ref c) = counter {
                c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            match http.post_sensor_set(lhm_url, auth_header, sid, "null") {
                PostOutcome::Ok => Ok(()),
                PostOutcome::Rejected(e) => Err(e),
                PostOutcome::StreamClosed(e) => {
                    stream_closed_deadline
                        .get_or_insert_with(|| Instant::now() + RELEASE_AFTER_STREAM_CLOSE_CAP);
                    Err(e)
                }
                PostOutcome::Transport(e) => {
                    host_down_err = Some(e.to_string());
                    Err(e)
                }
            }
        });
        self.http = http;
        let all_released = self.sent.is_empty();
        if clear_on_transport_error && host_down_err.is_some() {
            self.sent.clear();
            self.retry_at.clear();
            self.release_retry_at.clear();
        }
        all_released
    }

    /// Hands one specific channel back to Auto (`value=null`).
    pub fn release(&mut self, lhm_url: &str, auth_header: Option<&str>, sid: &str) {
        let mut http = std::mem::replace(&mut self.http, LhmPostClient::new());
        self.release_one_with(sid, |s| {
            match http.post_sensor_set(lhm_url, auth_header, s, "null") {
                PostOutcome::Ok => Ok(()),
                PostOutcome::Rejected(e)
                | PostOutcome::StreamClosed(e)
                | PostOutcome::Transport(e) => Err(e),
            }
        });
        self.http = http;
    }

    fn failsafe_with<F>(&mut self, duty: u8, mut send: F) -> usize
    where
        F: FnMut(&str, Option<u8>) -> Result<()>,
    {
        let safe_duty = duty.clamp(MIN_FAN_DUTY, 100);
        let prev_min = self.min_duty;
        self.min_duty = MIN_FAN_DUTY;
        let targets: BTreeMap<String, u8> = self
            .sent
            .iter()
            .map(|(sid, (last_duty, _))| {
                let target = match last_duty {
                    Some(d) => (*d).max(safe_duty),
                    None => safe_duty,
                };
                (sid.clone(), target)
            })
            .collect();
        self.resend_all();
        self.apply_with(&targets, true, &mut send);
        self.min_duty = prev_min;
        targets
            .iter()
            .filter(|(sid, target)| {
                self.sent
                    .get(*sid)
                    .is_some_and(|(d, ts)| *d == Some(**target) && ts.is_some())
            })
            .count()
    }

    fn release_all_with<F>(&mut self, mut release_fn: F)
    where
        F: FnMut(&str) -> Result<()>,
    {
        let sids: Vec<String> = self.sent.keys().cloned().collect();
        for sid in sids {
            self.release_one_with(&sid, &mut release_fn);
        }
    }

    fn apply_with<F>(&mut self, targets: &BTreeMap<String, u8>, force: bool, mut send: F)
    where
        F: FnMut(&str, Option<u8>) -> Result<()>,
    {
        self.apply_with_classified(targets, force, false, |sid, val| {
            send(sid, val).map_err(|e| (e, true))
        });
    }

    fn apply_with_classified<F>(
        &mut self,
        targets: &BTreeMap<String, u8>,
        force: bool,
        bypass_budget: bool,
        mut send: F,
    ) where
        F: FnMut(&str, Option<u8>) -> std::result::Result<(), (anyhow::Error, bool)>,
    {
        let now = Instant::now();

        // Zero-allocation fast-path: pre-filter to only channels that actually need sending
        // or releasing right now (95%+ of steady-state 2s polls do nothing).
        let mut needs_work = false;
        if !self.release_retry_at.is_empty() {
            for sid in targets.keys() {
                self.release_retry_at.remove(sid);
            }
        }
        for sid in self.sent.keys() {
            if !targets.contains_key(sid)
                && self
                    .release_retry_at
                    .get(sid)
                    .is_none_or(|&at| now >= at)
            {
                needs_work = true;
                break;
            }
        }
        if !needs_work {
            for (sid, &raw_duty) in targets {
                let duty = raw_duty.clamp(self.min_duty, 100);
                let urgent = force || duty >= 100;
                if let Some((Some(last_duty), Some(last_ts))) = self.sent.get(sid)
                    && *last_duty == duty
                    && now.duration_since(*last_ts) < RESEND_INTERVAL
                {
                    continue;
                }
                if !urgent && self.retry_at.get(sid).is_some_and(|&at| now < at) {
                    continue;
                }
                needs_work = true;
                break;
            }
        }
        if !needs_work {
            return;
        }

        let mut budget = if bypass_budget {
            usize::MAX
        } else {
            SENDS_PER_TICK
        };
        let mut pending: Vec<(String, Option<u8>, bool, Option<Instant>)> = Vec::new();
        for (sid, &(_, last_ts)) in &self.sent {
            if !targets.contains_key(sid)
                && self
                    .release_retry_at
                    .get(sid)
                    .is_none_or(|&at| now >= at)
            {
                pending.push((sid.clone(), None, false, last_ts));
            }
        }
        for (sid, &raw_duty) in targets {
            let duty = raw_duty.clamp(self.min_duty, 100);
            let urgent = force || duty >= 100;
            let last_ts = match self.sent.get(sid) {
                Some((Some(last_duty), Some(ts)))
                    if *last_duty == duty && now.duration_since(*ts) < RESEND_INTERVAL =>
                {
                    continue;
                }
                Some((_, ts)) => *ts,
                None => None,
            };
            if !urgent && self.retry_at.get(sid).is_some_and(|&at| now < at) {
                continue;
            }
            pending.push((sid.clone(), Some(duty), urgent, last_ts));
        }

        // Urgent (100% thermal safety or forced failsafe) first, then oldest-sent first.
        pending.sort_by_key(|(_, _, urgent, last_ts)| (!*urgent, *last_ts));

        for (sid, maybe_duty, urgent, _) in pending {
            let Some(duty) = maybe_duty else {
                if budget > 0 {
                    budget -= 1;
                    self.release_one_with_classified(&sid, |s| send(s, None));
                }
                continue;
            };

            if !urgent {
                if budget == 0 {
                    continue;
                }
                budget -= 1;
            }

            match send(&sid, Some(duty)) {
                Ok(()) => {
                    self.sent.insert(sid.clone(), (Some(duty), Some(now)));
                    self.errors.remove(&sid);
                    self.retry_at.remove(&sid);
                }
                Err((e, backoff_channel)) => {
                    self.errors.insert(sid.clone(), e.to_string());
                    if backoff_channel {
                        // Explicit rejection on a channel Airglow never drove must not track it
                        // in `self.sent`, avoiding spurious `value=null` retries and Drop failsafe.
                        if let Some((_, ts)) = self.sent.get_mut(&sid) {
                            *ts = None;
                        }
                        self.retry_at.insert(sid, now + RETRY_BACKOFF);
                    } else {
                        self.sent
                            .entry(sid)
                            .and_modify(|(_, ts)| *ts = None)
                            .or_insert((None, None));
                    }
                }
            }
        }
    }

    fn release_one_with<F>(&mut self, sid: &str, mut release_fn: F)
    where
        F: FnMut(&str) -> Result<()>,
    {
        self.release_one_with_classified(sid, |s| release_fn(s).map_err(|e| (e, true)));
    }

    fn release_one_with_classified<F>(&mut self, sid: &str, mut release_fn: F)
    where
        F: FnMut(&str) -> std::result::Result<(), (anyhow::Error, bool)>,
    {
        self.retry_at.remove(sid);
        let result = release_fn(sid);
        if (result.is_err() || !self.unconfirmed_auto.is_empty())
            && let Some(server) = self.last_lhm_url.as_deref().and_then(crate::sensors::fan_server_key)
        {
            let key = (server, sid.to_owned());
            if result.is_ok() {
                self.unconfirmed_auto.remove(&key);
            } else if self.sent.contains_key(sid) {
                self.unconfirmed_auto.insert(key);
            }
        }
        match result {
            Ok(()) => {
                self.sent.remove(sid);
                self.errors.remove(sid);
                self.release_retry_at.remove(sid);
            }
            Err((e, backoff_channel)) => {
                let now = Instant::now();
                self.errors
                    .insert(sid.to_string(), format!("couldn't hand it back: {e}"));
                // Keep the last confirmed duty as a lower bound for Drop.
                // Invalidate dedup in case the Auto reply was simply lost.
                self.sent
                    .entry(sid.to_string())
                    .and_modify(|(_, ts)| *ts = None)
                    .or_insert((None, None));
                if backoff_channel {
                    self.release_retry_at
                        .insert(sid.to_string(), now + RETRY_BACKOFF);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use super::*;

    #[test]
    fn percent_encodes_sensor_ids() {
        assert_eq!(
            url_encode("/lpc/nct6701d/0/control/1"),
            "%2Flpc%2Fnct6701d%2F0%2Fcontrol%2F1"
        );
        assert_eq!(url_encode("Fan #1"), "Fan%20%231");
    }

    #[test]
    fn parses_non_gpu_control_channels_and_pairs_rpm_and_pump() {
        let tree = serde_json::json!({
            "Text": "Computer",
            "Children": [
                {
                    "Text": "ASUS ROG STRIX B850",
                    "HardwareId": "/lpc/nct6701d/0",
                    "Children": [
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6701d/0/fan/0", "Type": "Fan", "Value": "1142 RPM" },
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6701d/0/control/0", "Type": "Control", "Value": "42.5 %" },
                        { "Text": "AIO Pump", "SensorId": "/lpc/nct6701d/0/fan/1", "Type": "Fan", "Value": "2400 RPM" },
                        { "Text": "AIO Pump", "SensorId": "/lpc/nct6701d/0/control/1", "Type": "Control", "Value": "80.0 %" }
                    ]
                },
                {
                    "Text": "NVIDIA GeForce RTX 5080",
                    "HardwareId": "/gpu-nvidia/0",
                    "Children": [
                        { "Text": "GPU Fan", "SensorId": "/gpu-nvidia/0/control/0", "Type": "Control", "Value": "35.0 %" }
                    ]
                }
            ]
        });

        let mut cfg = BTreeMap::new();
        cfg.insert("/lpc/nct6701d/0/control/0".to_string(), ChannelMode::Curve);
        cfg.insert(
            "/lpc/nct6701d/0/control/1".to_string(),
            ChannelMode::Steady(80),
        );

        let channels = parse_lhm_fan_channels(&tree, &cfg);
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].id, "/lpc/nct6701d/0/control/0");
        assert_eq!(channels[0].rpm, Some(1142));
        assert_eq!(channels[0].duty, Some(42.5));
        assert!(!channels[0].is_pump);
        assert_eq!(channels[0].mode, ChannelMode::Curve);

        assert_eq!(channels[1].id, "/lpc/nct6701d/0/control/1");
        assert_eq!(channels[1].rpm, Some(2400));
        assert!(channels[1].is_pump);
        assert_eq!(channels[1].mode, ChannelMode::Steady(80));
    }

    #[test]
    fn builds_http_post_requests_and_parses_lhm_responses() {
        let (addr, req_set) = build_sensor_set_request(
            "http://localhost:8085/",
            Some("Basic dGVzdDp0ZXN0"),
            "/lpc/nct6701d/0/control/1",
            "65",
        )
        .expect("build set request");
        assert_eq!(addr.to_string(), "127.0.0.1:8085");
        assert!(req_set.starts_with(
            "POST /Sensor?action=Set&id=%2Flpc%2Fnct6701d%2F0%2Fcontrol%2F1&value=65 HTTP/1.1\r\n"
        ));
        assert!(req_set.contains("Host: localhost:8085\r\n"));
        assert!(req_set.contains("Authorization: Basic dGVzdDp0ZXN0\r\n"));

        let (_, req_auto) = build_sensor_set_request(
            "http://127.0.0.1:8085",
            None,
            "/lpc/nct6701d/0/control/1",
            "null",
        )
        .expect("build auto request");
        assert!(req_auto.starts_with(
            "POST /Sensor?action=Set&id=%2Flpc%2Fnct6701d%2F0%2Fcontrol%2F1&value=null HTTP/1.1\r\n"
        ));
        assert!(!req_auto.contains("Authorization:"));

        // Valid JSON OK response
        let ok_resp = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"result\":\"ok\"}";
        assert!(parse_lhm_http_response(ok_resp).is_ok());

        // Chunked OK response
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nF\r\n{\"result\":\"ok\"}\r\n0\r\n\r\n";
        assert!(parse_lhm_http_response(chunked).is_ok());

        // Refused JSON response (takes first line only)
        let err_resp = b"HTTP/1.1 200 OK\r\n\r\n{\"result\":\"error\",\"message\":\"sensor locked\\nstack trace\"}";
        let err = parse_lhm_http_response(err_resp).unwrap_err();
        assert_eq!(err.to_string(), "sensor locked");

        // Non-200 status
        let unauth = b"HTTP/1.1 401 Unauthorized\r\n\r\n";
        assert!(parse_lhm_http_response(unauth).is_err());
    }

    #[test]
    fn controller_applies_dedups_failsafes_and_releases_channels() {
        let mut ctrl = LhmFanController::new();
        let mut log = Vec::<(String, Option<u8>)>::new();

        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 45);
        targets.insert("/lpc/nct6701d/0/control/1".to_string(), 80);

        ctrl.apply_with(&targets, false, |sid, val| {
            log.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(log.len(), 2);
        assert!(ctrl.errors().is_empty());

        // Re-applying identical duties within 30s sends nothing
        ctrl.apply_with(&targets, false, |sid, val| {
            log.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(log.len(), 2);

        // Failsafe at 60% raises 45% -> 60% while keeping 80% at 80%
        let updated = ctrl.failsafe_with(60, |sid, val| {
            log.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(updated, 2);
        assert!(log.contains(&("/lpc/nct6701d/0/control/0".to_string(), Some(60))));
        assert!(log.contains(&("/lpc/nct6701d/0/control/1".to_string(), Some(80))));

        // Release all hands both channels back to Auto
        let mut released = Vec::new();
        ctrl.release_all_with(|sid| {
            released.push(sid.to_string());
            Ok(())
        });
        released.sort();
        assert_eq!(
            released,
            vec!["/lpc/nct6701d/0/control/0", "/lpc/nct6701d/0/control/1"]
        );
        assert!(ctrl.driven_ids().is_empty());
    }

    #[test]
    fn decode_chunked_handles_huge_chunk_size_without_overflow_or_panic() {
        let huge = format!("{:x}\r\nhello", usize::MAX);
        assert_eq!(decode_chunked(huge.as_bytes()), b"hello");

        let huge_hex = b"ffffffffffffffff\r\npayload";
        assert_eq!(decode_chunked(huge_hex), b"payload");
    }

    #[test]
    fn controller_enforces_min_fan_duty_floor() {
        let mut ctrl = LhmFanController::new();
        let mut sent = Vec::new();
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 0);
        ctrl.apply_with(&targets, false, |sid, val| {
            sent.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(sent, vec![("/lpc/nct6701d/0/control/0".to_string(), Some(MIN_FAN_DUTY))]);

        sent.clear();
        ctrl.failsafe_with(0, |sid, val| {
            sent.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(sent, vec![("/lpc/nct6701d/0/control/0".to_string(), Some(MIN_FAN_DUTY))]);

        // Lowering min_duty to 0 allows 0% normal target writes while failsafe still enforces 20%.
        ctrl.set_min_duty(0);
        sent.clear();
        ctrl.apply_with(&targets, false, |sid, val| {
            sent.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(sent, vec![("/lpc/nct6701d/0/control/0".to_string(), Some(0))]);

        sent.clear();
        ctrl.failsafe_with(0, |sid, val| {
            sent.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(sent, vec![("/lpc/nct6701d/0/control/0".to_string(), Some(MIN_FAN_DUTY))]);
    }

    #[test]
    fn drop_invokes_failsafe_when_channels_remain_unreleased() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = Arc::clone(&requests);

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                if let Ok(n) = stream.read(&mut buf) {
                    let line = String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    req_log.lock().unwrap().push(line);
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                );
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 35);

        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut ctrl = LhmFanController::new();
            ctrl.set_failsafe_duty(65);
            ctrl.apply(&url, None, &targets);
            panic!("simulated fan thread panic without release_all");
        }));

        server.join().expect("mock LHM server finished");
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 2);
        assert!(captured[0].contains("value=35"), "first req: {}", captured[0]);
        assert!(captured[1].contains("value=65"), "drop failsafe req: {}", captured[1]);
    }

    #[test]
    fn failsafe_tries_every_channel_after_one_fails() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = Arc::clone(&requests);

        // Three channel writes, then the failsafe pass. The first failsafe request is dropped
        // without a reply; the others are answered.
        thread::spawn(move || {
            for n in 0..6 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let line = match stream.read(&mut buf) {
                    Ok(k) => String::from_utf8_lossy(&buf[..k])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    Err(_) => String::new(),
                };
                req_log.lock().unwrap().push(line);
                if n == 3 {
                    continue; // drop the connection: the client sees a transport error
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                );
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        for ch in 0..3 {
            targets.insert(format!("/lpc/nct6701d/0/control/{ch}"), 30);
        }
        let mut ctrl = LhmFanController::new();
        ctrl.apply(&url, None, &targets);
        assert!(ctrl.errors().is_empty(), "setup writes failed: {:?}", ctrl.errors());
        let updated = ctrl.failsafe(&url, None, 70);

        let captured = requests.lock().unwrap().clone();
        assert_eq!(captured.len(), 6, "every channel got a failsafe write: {captured:?}");
        for ch in 0..3 {
            let want = format!("control%2F{ch}&value=70");
            assert!(
                captured[3..].iter().any(|l| l.contains(&want)),
                "channel {ch} missing from failsafe pass: {captured:?}"
            );
        }
        assert_eq!(updated, 2, "the dropped channel is not counted as updated");
    }

    #[test]
    fn endpoint_strips_data_json_preserves_localhost_host_and_rejects_invalid_without_panic() {
        let (addr, req) = build_sensor_set_request(
            "HTTP://localhost:8085/data.json",
            None,
            "/lpc/nct6701d/0/control/0",
            "55",
        )
        .expect("strip /data.json and keep Host: localhost:8085");
        assert_eq!(addr.to_string(), "127.0.0.1:8085");
        assert!(
            req.starts_with(
                "POST /Sensor?action=Set&id=%2Flpc%2Fnct6701d%2F0%2Fcontrol%2F0&value=55 HTTP/1.1\r\n"
            ),
            "unexpected request line: {req}"
        );
        assert!(req.contains("Host: localhost:8085\r\n"), "req: {req}");

        let (v6_addr, v6_req) = build_sensor_set_request(
            "http://[::1]:8085/lhm/data.json",
            None,
            "/lpc/nct6701d/0/control/0",
            "null",
        )
        .expect("IPv6 URL with prefix and /data.json");
        assert_eq!(v6_addr.to_string(), "[::1]:8085");
        assert!(v6_req.starts_with(
            "POST /lhm/Sensor?action=Set&id=%2Flpc%2Fnct6701d%2F0%2Fcontrol%2F0&value=null HTTP/1.1\r\n"
        ));
        assert!(v6_req.contains("Host: [::1]:8085\r\n"));

        // Invalid endpoint must return Transport without panicking (regression for unreachable!()).
        let mut client = LhmPostClient::new();
        assert!(matches!(
            client.post_sensor_set("https://127.0.0.1:8085", None, "/lpc/0/control/0", "50"),
            PostOutcome::Transport(_)
        ));
        assert!(matches!(
            client.post_sensor_set("http://127.0.0.1:99999", None, "/lpc/0/control/0", "50"),
            PostOutcome::Transport(_)
        ));
    }

    #[test]
    fn drop_failsafe_never_drops_below_default_floor_even_when_configured_lower() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = Arc::clone(&requests);

        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                if let Ok(n) = stream.read(&mut buf) {
                    let line = String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    req_log.lock().unwrap().push(line);
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                );
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 30);

        {
            let mut ctrl = LhmFanController::new();
            ctrl.set_failsafe_duty(30);
            ctrl.apply(&url, None, &targets);
        }

        server.join().expect("mock LHM server finished");
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 2);
        let expected = format!("value={DEFAULT_DROP_FAILSAFE_DUTY}");
        assert!(
            captured[1].contains(&expected),
            "expected drop failsafe >= {DEFAULT_DROP_FAILSAFE_DUTY}%, got: {}",
            captured[1]
        );
    }

    #[test]
    fn skips_intel_gpu_fans_even_without_hardware_id() {
        let tree = serde_json::json!({
            "Text": "Sensor",
            "Children": [
                {
                    "Text": "Intel Arc A770",
                    "ImageURL": "images_icon/intel.png",
                    "Children": [
                        { "Text": "GPU Fan", "SensorId": "/intelgpu/0/control/0", "Type": "Control", "Value": "40 %" }
                    ]
                },
                {
                    "Text": "Nuvoton NCT6798D",
                    "HardwareId": "/lpc/nct6798d/0",
                    "Children": [
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6798d/0/control/0", "Type": "Control", "Value": "-" }
                    ]
                }
            ]
        });

        let channels = parse_lhm_fan_channels(&tree, &BTreeMap::new());
        assert_eq!(channels.len(), 1);
        assert_eq!(channels[0].id, "/lpc/nct6798d/0/control/0");
        assert_eq!(channels[0].duty, None);
    }

    #[test]
    fn release_all_shutdown_and_drop_short_circuit_on_closed_port_with_one_attempt() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        // Spin up a temporary mock LHM server to drive 5 channels, then shut it down so the
        // loopback port is closed (simulating LHM exiting before Airglow during Windows shutdown).
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..5 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                );
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        for ch in 0..5 {
            targets.insert(format!("/lpc/nct6701d/0/control/{ch}"), 40);
        }

        let mut ctrl = LhmFanController::new();
        ctrl.apply(&url, None, &targets);
        server.join().expect("mock server exited and closed port");
        assert_eq!(ctrl.driven_ids().len(), 5);
        assert!(ctrl.errors().is_empty());

        let attempts = Arc::new(AtomicUsize::new(0));
        ctrl.set_test_attempt_counter(Arc::clone(&attempts));

        // 1. Runtime release_all against closed port short-circuits on the 1st transport error.
        ctrl.release_all(&url, None);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "release_all must short-circuit after 1 transport attempt across 5 channels"
        );
        assert_eq!(ctrl.errors().len(), 5);
        assert_eq!(ctrl.driven_ids().len(), 5);

        // 2. Shutdown release + second shutdown pass + Drop must total 1 attempt (not 15).
        attempts.store(0, Ordering::SeqCst);
        assert!(
            !ctrl.release_driven_channels(),
            "transport failure must be reported"
        );
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        assert!(
            ctrl.driven_ids().is_empty(),
            "shutdown transport error must clear driven channels so Drop skips dead socket"
        );
        ctrl.release_all_for_shutdown(&url, None);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
        drop(ctrl);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "Drop must not re-attempt failsafe() on dead socket after release_all_for_shutdown"
        );
    }

    #[test]
    fn failsafe_short_circuits_on_closed_port_with_one_attempt() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            for _ in 0..5 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                );
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        for ch in 0..5 {
            targets.insert(format!("/lpc/nct6701d/0/control/{ch}"), 35);
        }

        let mut ctrl = LhmFanController::new();
        ctrl.apply(&url, None, &targets);
        server.join().expect("mock server exited and closed port");

        let attempts = Arc::new(AtomicUsize::new(0));
        ctrl.set_test_attempt_counter(Arc::clone(&attempts));

        let updated = ctrl.failsafe(&url, None, 65);
        assert_eq!(updated, 0);
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "failsafe must short-circuit on the first connect failure instead of trying all 5 channels"
        );
        // Prevent Drop from making a second attempt against the closed port after this assertion.
        ctrl.release_all_for_shutdown("", None);
        drop(ctrl);
        assert_eq!(attempts.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn telemetry_loss_bounds_a_stalled_post_and_never_uses_an_expired_slot() {
        // The socket accepts connections but never responds.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut ctrl = LhmFanController::new();
        ctrl.http.cached_url.clone_from(&url);
        ctrl.http.cached_endpoint = Some(parse_lhm_endpoint(&url).unwrap());
        ctrl.last_lhm_url = Some(url);
        let id = "/board/control/0";
        let start = Instant::now();
        ctrl.sent.insert(id.into(), (Some(25), Some(start)));
        let raised = ctrl.raise_driven_to(id, 60, start + Duration::from_millis(100));
        let elapsed = start.elapsed();
        let expired = ctrl.raise_driven_to(id, 60, start);
        ctrl.last_lhm_url = None;
        assert!(!raised && !expired);
        assert!(elapsed < Duration::from_secs(2), "POST outlived its slot: {elapsed:?}");
        assert!(listener.accept().is_ok(), "the original request was never sent");
        assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert!(ctrl.errors.contains_key(id));
        assert_eq!(ctrl.sent[id], (Some(25), None));
    }

    #[test]
    fn telemetry_loss_only_raises_driven_channels_and_preserves_a_rejected_raise() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        // Simulate resolving the same name to a different address during an
        // outage. Only the socket that received the manual command is eligible.
        let replacement = TcpListener::bind("127.0.0.1:0").unwrap();
        replacement.set_nonblocking(true).unwrap();
        let url = format!("http://{}/lhm", replacement.local_addr().unwrap());
        let mut original = parse_lhm_endpoint(&url).unwrap();
        original.addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server = thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut requests = Vec::new();
            while requests.len() < 3 && Instant::now() < deadline {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                // Keep accept nonblocking, then let the loopback client finish its request on Windows.
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                let mut request = String::new();
                use std::io::BufRead;
                std::io::BufReader::new(&stream).read_line(&mut request).unwrap();
                requests.push(request);
                let result = if requests.len() == 3 { "error" } else { "ok" };
                let body = format!(r#"{{"result":"{result}"}}"#);
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
            requests
        });

        let mut ctrl = LhmFanController::new();
        let low = "/board/control/0";
        let high = "/board/control/1";
        let unknown = "/board/control/2";
        let now = Instant::now();
        let deadline = now + Duration::from_secs(2);
        ctrl.http.cached_endpoint = Some(original);
        ctrl.http.cached_url.clone_from(&url);
        ctrl.last_lhm_url = Some(url);
        ctrl.sent.insert(low.into(), (Some(20), Some(now)));
        ctrl.sent.insert(high.into(), (Some(100), Some(now)));
        ctrl.sent.insert(unknown.into(), (None, None));
        ctrl.errors.insert(low.into(), "old failure".into());
        assert!(!ctrl.raise_driven_to("/board/control/3", 60, deadline));
        assert!(ctrl.raise_driven_to(high, 60, deadline));
        assert!(ctrl.raise_driven_to(low, 60, deadline));
        assert!(!ctrl.errors.contains_key(low));
        assert!(ctrl.raise_driven_to(low, 60, deadline));
        assert!(ctrl.raise_driven_to(unknown, 60, deadline));
        assert!(!ctrl.raise_driven_to(low, 100, deadline));
        assert!(ctrl.errors.contains_key(low));
        assert_eq!(ctrl.sent[low].0, Some(60));
        assert_eq!(ctrl.sent[high], (Some(100), Some(now)));
        assert_eq!(ctrl.sent[unknown].0, Some(100));
        assert_eq!(ctrl.sent.len(), 3);
        ctrl.last_lhm_url = None;
        let requests = server.join().unwrap();
        assert_eq!(replacement.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        assert_eq!(requests.len(), 3);
        for (request, channel) in requests.iter().zip(["0&value=60", "2&value=100", "0&value=100"]) {
            assert!(request.starts_with(&format!("POST /lhm/Sensor?action=Set&id=%2Fboard%2Fcontrol%2F{channel} HTTP/")));
        }
    }

    #[test]
    fn rejected_auto_preserves_the_higher_duty_without_deduplicating_a_new_request() {
        let mut ctrl = LhmFanController::new();
        let id = "/lpc/nct6798d/0/control/0".to_string();
        let targets = BTreeMap::from([(id.clone(), 100)]);
        ctrl.apply_with(&targets, false, |_, _| Ok(()));
        ctrl.release_all_with(|_| bail!("Auto unavailable"));
        let mut writes = Vec::new();
        ctrl.failsafe_with(60, |_, duty| {
            writes.push(duty);
            Ok(())
        });
        assert_eq!(writes, [Some(100)]);

        // A missing acknowledgement can also mean Auto actually took effect.
        // Re-selecting the old duty must still send it.
        ctrl.release_all_with(|_| bail!("lost reply"));
        ctrl.apply_with(&targets, false, |_, duty| {
            writes.push(duty);
            Ok(())
        });
        assert_eq!(writes, [Some(100), Some(100)]);
        assert!(ctrl.errors().is_empty());
    }

    #[test]
    fn release_all_for_shutdown_keeps_live_rejected_channel_for_drop_failsafe() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = Arc::clone(&requests);

        // 2 apply writes + 2 shutdown release attempts (ch 0 ok, ch 1 rejected) + 1 Drop failsafe on ch 1.
        let server = thread::spawn(move || {
            for _ in 0..5 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let line = match stream.read(&mut buf) {
                    Ok(n) => String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    Err(_) => String::new(),
                };
                let reject_release = line.contains("control%2F1&value=null");
                req_log.lock().unwrap().push(line);
                if reject_release {
                    let body = "{\"result\":\"error\",\"message\":\"locked\"}";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                    );
                }
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 35);
        targets.insert("/lpc/nct6701d/0/control/1".to_string(), 35);

        {
            let mut ctrl = LhmFanController::new();
            ctrl.apply(&url, None, &targets);
            ctrl.release_all_for_shutdown(&url, None);
            assert_eq!(ctrl.driven_ids(), vec!["/lpc/nct6701d/0/control/1"]);
        }

        server.join().expect("mock server finished");
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 5, "captured: {captured:?}");
        assert!(
            captured[4].contains("control%2F1&value=60"),
            "Drop should push failsafe only to the live rejected channel: {}",
            captured[4]
        );
    }

    #[test]
    fn host_transport_error_preserves_last_duty_for_failsafe_and_skips_15s_lockout() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let reqs = Arc::new(Mutex::new(Vec::<String>::new()));
        let reqs_bg = Arc::clone(&reqs);

        // Phase 1: 2 channels set to 85%.
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut s, _)) = listener.accept() else {
                    break;
                };
                let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                if let Ok(n) = s.read(&mut buf) {
                    let line = String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string();
                    reqs_bg.lock().unwrap().push(line);
                }
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                );
            }
            listener
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 85);
        targets.insert("/lpc/nct6701d/0/control/1".to_string(), 85);

        let mut ctrl = LhmFanController::new();
        ctrl.apply(&url, None, &targets);
        let listener = server.join().expect("phase 1 server");
        let closed_port = listener.local_addr().unwrap();
        drop(listener);

        // Phase 2: host unreachable while changing targets to 50%; short-circuits without wiping
        // prior last_duty (85%) or locking out channels for 15s.
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 50);
        targets.insert("/lpc/nct6701d/0/control/1".to_string(), 50);
        ctrl.apply(&format!("http://{closed_port}"), None, &targets);
        assert_eq!(ctrl.errors().len(), 2);
        assert!(ctrl.retry_at.is_empty(), "host transport failure must not set 15s retry_at");

        // resend_all must also clear any channel retry_at / release_retry_at backoffs.
        ctrl.retry_at
            .insert("/lpc/nct6701d/0/control/0".to_string(), Instant::now() + RETRY_BACKOFF);
        ctrl.release_retry_at
            .insert("/lpc/nct6701d/0/control/0".to_string(), Instant::now() + RETRY_BACKOFF);
        ctrl.resend_all();
        assert!(ctrl.retry_at.is_empty());
        assert!(ctrl.release_retry_at.is_empty());

        // Failsafe at 60% must still honor preserved 85% last_duty, never dropping to 60%!
        let mut failsafe_sent = Vec::new();
        let updated = ctrl.failsafe_with(60, |sid, val| {
            failsafe_sent.push((sid.to_string(), val));
            Ok(())
        });
        assert_eq!(updated, 2);
        assert_eq!(
            failsafe_sent,
            vec![
                ("/lpc/nct6701d/0/control/0".to_string(), Some(85)),
                ("/lpc/nct6701d/0/control/1".to_string(), Some(85)),
            ]
        );
    }

    #[test]
    fn chunked_post_consumes_trailers_and_retries_stale_socket_on_mid_body_eof() {
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();

        let server = thread::spawn(move || {
            // 1. Keep-alive connection answering with chunked body + trailers across two requests.
            let (mut s1, _) = listener.accept().expect("accept keep-alive");
            let _ = s1.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let _ = s1.read(&mut buf);
            let _ = s1.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nF\r\n{\"result\":\"ok\"}\r\n0\r\nX-Trailer: 1\r\n\r\n",
            );
            // 2. Second request reuses socket s1, which simulates mid-chunked-body EOF (stale conn).
            let _ = s1.read(&mut buf);
            let _ = s1.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nF\r\n{\"res");
            drop(s1);

            // 3. LhmPostClient must treat mid-body chunked EOF as StreamClosed and retry on fresh s2.
            let (mut s2, _) = listener.accept().expect("accept retry");
            let _ = s2.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = s2.read(&mut buf);
            let _ = s2.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nF\r\n{\"result\":\"ok\"}\r\n0\r\n\r\n",
            );
        });

        let url = format!("http://{addr}");
        let mut client = LhmPostClient::new();
        assert!(matches!(
            client.post_sensor_set(&url, None, "/lpc/0/control/0", "45"),
            PostOutcome::Ok
        ));
        assert!(matches!(
            client.post_sensor_set(&url, None, "/lpc/0/control/0", "55"),
            PostOutcome::Ok
        ));

        server.join().expect("mock chunked server finished");
    }

    #[test]
    fn release_all_for_shutdown_continues_after_stream_closed_and_protects_unreleased() {
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock LHM listener");
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = Arc::clone(&requests);

        // 3 apply writes + 3 shutdown releases (ch0 closed, ch1 ok, ch2 closed) + 2 Drop failsafes.
        let server = thread::spawn(move || {
            for _ in 0..8 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut buf = [0u8; 2048];
                let line = match stream.read(&mut buf) {
                    Ok(n) => String::from_utf8_lossy(&buf[..n])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string(),
                    Err(_) => String::new(),
                };
                let drop_conn = line.contains("control%2F0&value=null")
                    || line.contains("control%2F2&value=null");
                req_log.lock().unwrap().push(line);
                if drop_conn {
                    drop(stream);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"result\":\"ok\"}",
                    );
                }
            }
        });

        let url = format!("http://{addr}");
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 35);
        targets.insert("/lpc/nct6701d/0/control/1".to_string(), 35);
        targets.insert("/lpc/nct6701d/0/control/2".to_string(), 35);

        {
            let mut ctrl = LhmFanController::new();
            ctrl.apply(&url, None, &targets);
            ctrl.release_all_for_shutdown(&url, None);
            assert_eq!(
                ctrl.driven_ids(),
                vec![
                    "/lpc/nct6701d/0/control/0",
                    "/lpc/nct6701d/0/control/2",
                ]
            );
        }

        server.join().expect("mock server finished");
        let captured = requests.lock().unwrap();
        assert_eq!(captured.len(), 8, "captured: {captured:?}");
        assert!(captured[6].contains("control%2F0&value=60"));
        assert!(captured[7].contains("control%2F2&value=60"));
    }

    #[test]
    fn apply_with_classified_skips_tracking_rejected_unknown_channels() {
        let mut ctrl = LhmFanController::new();
        let mut targets = BTreeMap::new();
        targets.insert("/lpc/nct6701d/0/control/0".to_string(), 50);
        targets.insert("/lpc/nct6701d/0/control/1".to_string(), 50);

        ctrl.apply_with_classified(&targets, false, false, |sid, _| {
            if sid.ends_with('0') {
                Err((anyhow::anyhow!("rejected"), true))
            } else {
                Err((anyhow::anyhow!("stream closed"), false))
            }
        });

        assert_eq!(ctrl.driven_ids(), vec!["/lpc/nct6701d/0/control/1"]);
        assert!(ctrl.retry_at.contains_key("/lpc/nct6701d/0/control/0"));
        assert!(!ctrl.retry_at.contains_key("/lpc/nct6701d/0/control/1"));
    }

    #[test]
    fn apply_unthrottled_bypasses_sends_per_tick_limit() {
        let mut targets = BTreeMap::new();
        for i in 0..9 {
            targets.insert(format!("/lpc/nct6701d/0/control/{i}"), 55);
        }

        let mut throttled = LhmFanController::new();
        let mut sent_throttled = 0usize;
        throttled.apply_with_classified(&targets, false, false, |_, _| {
            sent_throttled += 1;
            Ok(())
        });
        assert_eq!(sent_throttled, SENDS_PER_TICK);

        let mut unthrottled = LhmFanController::new();
        let mut sent_unthrottled = 0usize;
        unthrottled.apply_with_classified(&targets, false, true, |_, _| {
            sent_unthrottled += 1;
            Ok(())
        });
        assert_eq!(sent_unthrottled, 9);
    }

    #[test]
    fn auto_enrollment_requires_a_recognizable_non_pump_fan_header() {
        for name in [
            "Fan #1", "CPU_FAN", "CHA FAN2", "SYSFAN3", "CPU_OPT", "AIO Fan 1",
            "AIOFAN2", "Radiator Fans", "Gehäuselüfter 2", "CPU-LUEFTER",
            "Ventilateur 1", "Ventilador 2", "Ventola 3", "风扇 1",
        ] {
            assert!(can_auto_enroll(name, false), "{name}");
            assert!(!can_auto_enroll(name, true), "paired pump: {name}");
        }
        for name in [
            "AIO", "AIO_PWM", "AIO1", "AIO PUMP", "Pump Fan", "PUMP_FAN1",
            "W_PUMP+", "Wasserpumpe", "Pompe à eau", "Pompa", "Bomba",
            "Насос", "水泵", "Fan LED Brightness", "ARGB Header", "PWM 2",
            "Header 3", "Rear", "Control #1", "Power Limit", "Fanatic", "",
        ] {
            assert!(!can_auto_enroll(name, false), "{name}");
        }
    }

    #[test]
    fn parse_lhm_fan_channels_handles_thousands_separators() {
        let tree = serde_json::json!({
            "Text": "Sensor",
            "Children": [
                {
                    "Text": "Nuvoton NCT6798D",
                    "HardwareId": "/lpc/nct6798d/0",
                    "Children": [
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6798d/0/fan/0", "Type": "Fan", "Value": "1,234 RPM" },
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6798d/0/control/0", "Type": "Control", "Value": "45,6 %" },
                        { "Text": "Fan #2", "SensorId": "/lpc/nct6798d/0/fan/1", "Type": "Fan", "Value": "12,345 RPM" },
                        { "Text": "Fan #2", "SensorId": "/lpc/nct6798d/0/control/1", "Type": "Control", "Value": "1.234,5 %" }
                    ]
                }
            ]
        });

        let channels = parse_lhm_fan_channels(&tree, &BTreeMap::new());
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[0].rpm, Some(1234));
        assert!((channels[0].duty.unwrap() - 45.6).abs() < 0.01);
        assert_eq!(channels[1].rpm, Some(12345));
        assert!((channels[1].duty.unwrap() - 1234.5).abs() < 0.1);
    }

    #[test]
    fn parse_lhm_fan_channels_handles_international_rpm_groupings_and_3dec_commas() {
        let tree = serde_json::json!({
            "Text": "Sensor",
            "Children": [
                {
                    "Text": "Nuvoton NCT6798D",
                    "HardwareId": "/lpc/nct6798d/0",
                    "Children": [
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6798d/0/fan/0", "Type": "Fan", "Value": "1.450 RPM" },
                        { "Text": "Fan #1", "SensorId": "/lpc/nct6798d/0/control/0", "Type": "Control", "Value": "35,250 %" },
                        { "Text": "Fan #2", "SensorId": "/lpc/nct6798d/0/fan/1", "Type": "Fan", "Value": "1\u{00a0}450 RPM" },
                        { "Text": "Fan #2", "SensorId": "/lpc/nct6798d/0/control/1", "Type": "Control", "Value": "50,000 %" },
                        { "Text": "Fan #3", "SensorId": "/lpc/nct6798d/0/fan/2", "Type": "Fan", "Value": "1\u{202f}450 RPM" },
                        { "Text": "Fan #3", "SensorId": "/lpc/nct6798d/0/control/2", "Type": "Control", "Value": "60 %" },
                        { "Text": "Fan #4", "SensorId": "/lpc/nct6798d/0/fan/3", "Type": "Fan", "Value": "1'450 RPM" },
                        { "Text": "Fan #4", "SensorId": "/lpc/nct6798d/0/control/3", "Type": "Control", "Value": "70 %" }
                    ]
                }
            ]
        });

        let channels = parse_lhm_fan_channels(&tree, &BTreeMap::new());
        assert_eq!(channels.len(), 4);
        for ch in &channels {
            assert_eq!(ch.rpm, Some(1450), "channel {} failed RPM parse", ch.id);
        }
        assert!((channels[0].duty.unwrap() - 35.25).abs() < 0.01);
        assert!((channels[1].duty.unwrap() - 50.0).abs() < 0.01);
    }

    #[test]
    fn rejects_crlf_in_auth_header_and_query_or_whitespace_in_url_and_drops_trailing_byte_sockets() {
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::thread;

        // Header injection via \r or \n in auth_header must be rejected.
        assert!(
            build_sensor_set_request(
                "http://127.0.0.1:8085",
                Some("Basic abc\r\nX-Injected: 1"),
                "/lpc/nct6798d/0/control/0",
                "50"
            )
            .is_err()
        );
        assert!(
            build_sensor_set_request(
                "http://127.0.0.1:8085",
                Some("Basic abc\n"),
                "/lpc/nct6798d/0/control/0",
                "50"
            )
            .is_err()
        );

        // Query/fragment stripped cleanly; whitespace/control chars in path rejected.
        let (_, req) = build_sensor_set_request(
            "http://127.0.0.1:8085/lhm/data.json?foo=1/2#bar",
            Some("Basic dGVzdDp0ZXN0"),
            "/lpc/nct6798d/0/control/0",
            "50",
        )
        .expect("query/fragment stripped");
        assert!(req.starts_with("POST /lhm/Sensor?action=Set&id="), "req: {req}");

        assert!(
            build_sensor_set_request(
                "http://127.0.0.1:8085/bad path",
                None,
                "/lpc/nct6798d/0/control/0",
                "50"
            )
            .is_err()
        );

        // Server that sends trailing bytes past Content-Length must NOT have its socket reused.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = std::sync::Arc::new(AtomicUsize::new(0));
        let accepts_srv = std::sync::Arc::clone(&accepts);
        let server = thread::spawn(move || {
            for idx in 0..2 {
                if let Ok((mut s, _)) = listener.accept() {
                    accepts_srv.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 512];
                    let _ = s.read(&mut buf);
                    if idx == 0 {
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"result\":\"ok\"}GARBAGE",
                        );
                    } else {
                        let _ = s.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"result\":\"ok\"}",
                        );
                    }
                    let _ = s.flush();
                }
            }
        });

        let url = format!("http://{addr}");
        let mut client = LhmPostClient::new();
        assert!(matches!(
            client.post_sensor_set(&url, None, "/lpc/nct6798d/0/control/0", "50"),
            PostOutcome::Ok
        ));
        assert!(client.conn.is_none(), "socket with trailing bytes must be dropped");
        assert!(matches!(
            client.post_sensor_set(&url, None, "/lpc/nct6798d/0/control/1", "55"),
            PostOutcome::Ok
        ));
        assert_eq!(accepts.load(Ordering::SeqCst), 2);
        let _ = server.join();
    }
}
