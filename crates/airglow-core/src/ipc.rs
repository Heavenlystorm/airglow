//! Localhost-only HTTP/1.1 JSON IPC server (`127.0.0.1:17421`) for external integrations
//! (e.g. Project Aether `aether-core` day/night sync and Game Shield).
//!
//! All state mutations flow strictly through `EngineCommand` into Airglow's single engine
//! loop so the Iced UI, system tray, HID devices, and OpenRGB (`127.0.0.1:6742`) stay 100%
//! synchronized under the Single-Writer Rule.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::watch;

use crate::config::{Preset, format_hex_rgb, parse_hex_rgb};
use crate::engine::{EngineCommand, EngineSnapshot};

pub const IPC_PORT: u16 = 17421;
pub const IPC_BIND_ADDR: &str = "127.0.0.1:17421";
pub const IPC_TOKEN_FILENAME: &str = "ipc.token";

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CONNS: usize = 16;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const ENGINE_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// Lighting mode reported by `GET /status` and controlled by `POST /mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum IpcLightingMode {
    #[default]
    Normal,
    Gaming,
    Ambient,
}

impl IpcLightingMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "gaming" => Some(Self::Gaming),
            "ambient" => Some(Self::Ambient),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Gaming => "gaming",
            Self::Ambient => "ambient",
        }
    }
}

/// Ephemeral in-memory ambient palette tint applied by `POST /palette` without mutating
/// the user's saved preset or writing to `config.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IpcPaletteOverride {
    pub primary: [u8; 3],
    pub secondary: [u8; 3],
    /// Brightness percentage (`0..=100`), if supplied in the request.
    pub brightness: Option<u8>,
}

/// Synchronous response sent back from `run_engine` after applying an IPC command and
/// publishing the updated `EngineSnapshot`.
#[derive(Debug, Clone, PartialEq)]
pub enum IpcCommandReply {
    PresetApplied {
        active_preset: String,
    },
    PresetNotFound {
        query: String,
        presets: Vec<String>,
    },
    PaletteApplied {
        mode: IpcLightingMode,
        primary: [u8; 3],
        secondary: [u8; 3],
        brightness: u8,
    },
    ModeApplied {
        mode: IpcLightingMode,
        active_preset: String,
    },
}

/// JSON payload returned by `GET /status` (Shared Contract v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcStatusResponse {
    pub ok: bool,
    pub active_preset: String,
    pub presets: Vec<String>,
    pub zones: usize,
    pub mode: IpcLightingMode,
}

#[derive(Debug, Deserialize)]
struct PresetRequest {
    #[serde(alias = "preset", alias = "id")]
    name: String,
}

#[derive(Debug, Deserialize)]
struct PaletteRequest {
    primary: String,
    #[serde(default)]
    secondary: Option<String>,
    #[serde(default)]
    brightness: Option<f32>,
}

#[derive(Debug, Deserialize)]
struct ModeRequest {
    mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpParseError {
    Empty,
    Malformed(String),
    HeadersTooLarge,
    PayloadTooLarge,
    Io(String),
}

#[cfg(windows)]
fn fill_random_bytes(buf: &mut [u8]) -> io::Result<()> {
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut core::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status < 0 {
        return Err(io::Error::other(format!(
            "BCryptGenRandom failed with NTSTATUS 0x{:08x}",
            status as u32
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn fill_random_bytes(buf: &mut [u8]) -> io::Result<()> {
    let mut f = fs::File::open("/dev/urandom")?;
    f.read_exact(buf)
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Loads an existing per-install bearer token from `<dir>/ipc.token`, or generates a new
/// 32-byte CSPRNG hex token and persists it durably to `<dir>/ipc.token`.
pub fn load_or_create_ipc_token(dir: &Path) -> io::Result<String> {
    let path = dir.join(IPC_TOKEN_FILENAME);
    if path.is_file()
        && let Ok(raw) = fs::read_to_string(&path)
    {
        let existing = raw.trim();
        if existing.len() >= 32 && existing.bytes().all(|b| b.is_ascii_graphic()) {
            return Ok(existing.to_string());
        }
    }

    fs::create_dir_all(dir)?;
    let mut bytes = [0u8; 32];
    fill_random_bytes(&mut bytes)?;
    let token = encode_hex_lower(&bytes);

    let tmp = path.with_extension("token.tmp");
    let mut file = fs::File::create(&tmp)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, &path)?;
    Ok(token)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Validates that an HTTP `Host` header refers strictly to loopback (`127.0.0.1`, `localhost`,
/// or `[::1]`), optionally with a port matching `bound_port` or the default IPC port (`17421`).
pub fn is_valid_loopback_host(host_header: &str, bound_port: u16) -> bool {
    let trimmed = host_header.trim();
    if trimmed.is_empty() {
        return false;
    }

    let (host_ok, port_opt) = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ipv6, after)) = rest.split_once(']') else {
            return false;
        };
        if ipv6 != "::1" {
            return false;
        }
        if after.is_empty() {
            (true, None)
        } else if let Some(port_str) = after.strip_prefix(':') {
            (true, Some(port_str))
        } else {
            return false;
        }
    } else if let Some((host, port_str)) = trimmed.split_once(':') {
        if port_str.contains(':') {
            return false;
        }
        let ok = host == "127.0.0.1" || host.eq_ignore_ascii_case("localhost");
        (ok, Some(port_str))
    } else {
        let ok = trimmed == "127.0.0.1" || trimmed.eq_ignore_ascii_case("localhost");
        (ok, None)
    };

    if !host_ok {
        return false;
    }
    if let Some(port_str) = port_opt {
        let Ok(port) = port_str.parse::<u16>() else {
            return false;
        };
        if port != bound_port && port != IPC_PORT {
            return false;
        }
    }
    true
}

fn is_json_content_type(raw: &str) -> bool {
    raw.split(';')
        .next()
        .unwrap_or("")
        .trim()
        .eq_ignore_ascii_case("application/json")
}

fn is_bearer_authorized(headers: &HashMap<String, String>, expected_token: &str) -> bool {
    let Some(raw) = headers.get("authorization") else {
        return false;
    };
    let Some((scheme, provided)) = raw.trim().split_once(char::is_whitespace) else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer")
        && constant_time_eq(provided.trim().as_bytes(), expected_token.as_bytes())
}

struct IpcSecurityConfig {
    bound_port: u16,
    auth_token: Option<String>,
}

/// Handle to the running localhost IPC server thread. Shuts down cleanly on `shutdown()` or drop.
pub struct IpcServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl IpcServerHandle {
    /// Starts the IPC listener strictly on `127.0.0.1:17421` without a bearer token.
    /// Prefer [`Self::spawn_with_token`] with [`load_or_create_ipc_token`] in production.
    ///
    /// If port `17421` is already bound or unavailable, logs a warning and returns `None`
    /// so Airglow continues running normally without crashing.
    pub fn spawn(
        cmd_tx: mpsc::Sender<EngineCommand>,
        watch_rx: watch::Receiver<EngineSnapshot>,
    ) -> Option<Self> {
        Self::spawn_with_token(cmd_tx, watch_rx, None)
    }

    /// Starts the IPC listener strictly on `127.0.0.1:17421`, requiring `Authorization: Bearer <token>`
    /// when `auth_token` is `Some`.
    pub fn spawn_with_token(
        cmd_tx: mpsc::Sender<EngineCommand>,
        watch_rx: watch::Receiver<EngineSnapshot>,
        auth_token: Option<String>,
    ) -> Option<Self> {
        let addr: SocketAddr = IPC_BIND_ADDR
            .parse()
            .expect("IPC_BIND_ADDR is a valid loopback socket address");
        match Self::spawn_on_with_token(addr, cmd_tx, watch_rx, auth_token) {
            Ok(handle) => Some(handle),
            Err(err) => {
                eprintln!(
                    "[airglow-ipc] warning: could not bind {IPC_BIND_ADDR} ({err}); continuing without IPC"
                );
                None
            }
        }
    }

    /// Starts the IPC listener on a specific loopback address (e.g. `127.0.0.1:0` for tests).
    pub fn spawn_on(
        addr: SocketAddr,
        cmd_tx: mpsc::Sender<EngineCommand>,
        watch_rx: watch::Receiver<EngineSnapshot>,
    ) -> io::Result<Self> {
        Self::spawn_on_with_token(addr, cmd_tx, watch_rx, None)
    }

    /// Starts the IPC listener on a specific loopback address with optional bearer authentication.
    pub fn spawn_on_with_token(
        addr: SocketAddr,
        cmd_tx: mpsc::Sender<EngineCommand>,
        watch_rx: watch::Receiver<EngineSnapshot>,
        auth_token: Option<String>,
    ) -> io::Result<Self> {
        if !addr.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Airglow IPC must bind strictly to a loopback address",
            ));
        }

        let listener = TcpListener::bind(addr)?;
        let bound_addr = listener.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let active_conns = Arc::new(AtomicUsize::new(0));
        let security = Arc::new(IpcSecurityConfig {
            bound_port: bound_addr.port(),
            auth_token: auth_token
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty()),
        });

        let loop_stop = Arc::clone(&stop);
        let loop_conns = Arc::clone(&active_conns);
        let join = thread::Builder::new()
            .name("airglow-ipc".to_string())
            .spawn(move || {
                accept_loop(listener, loop_stop, loop_conns, security, cmd_tx, watch_rx);
            })?;

        Ok(Self {
            addr: bound_addr,
            stop,
            join: Some(join),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Nudge the blocking `TcpListener::accept` on loopback so it wakes and exits immediately.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(100));
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ConnSlotGuard {
    counter: Arc<AtomicUsize>,
}

impl Drop for ConnSlotGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::AcqRel);
    }
}

fn accept_loop(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
    security: Arc<IpcSecurityConfig>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    watch_rx: watch::Receiver<EngineSnapshot>,
) {
    for incoming in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let stream = match incoming {
            Ok(s) => s,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
                continue;
            }
        };

        if stop.load(Ordering::Acquire) {
            break;
        }

        let prev = active_conns.fetch_add(1, Ordering::AcqRel);
        if prev >= MAX_CONCURRENT_CONNS {
            active_conns.fetch_sub(1, Ordering::AcqRel);
            let mut busy_stream = stream;
            let _ = busy_stream.set_write_timeout(Some(Duration::from_millis(250)));
            let body = serde_json::json!({
                "ok": false,
                "error": "IPC server busy"
            })
            .to_string();
            let resp = format_http_json_response(503, "Service Unavailable", &body, None);
            let _ = busy_stream.write_all(&resp);
            continue;
        }

        let guard = ConnSlotGuard {
            counter: Arc::clone(&active_conns),
        };
        let sec = Arc::clone(&security);
        let tx = cmd_tx.clone();
        let rx = watch_rx.clone();
        let spawned = thread::Builder::new()
            .name("airglow-ipc-conn".to_string())
            .spawn(move || {
                let _guard = guard;
                handle_connection(stream, &sec, &tx, &rx);
            });
        if spawned.is_err() {
            // `guard` is dropped automatically inside the error branch if moved, or never moved
            // if spawn failed before closure capture is dropped.
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    security: &IpcSecurityConfig,
    cmd_tx: &mpsc::Sender<EngineCommand>,
    watch_rx: &watch::Receiver<EngineSnapshot>,
) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let parsed = parse_http_request_from_stream(&mut stream);
    let response_bytes = match parsed {
        Ok(req) => route_request(&req, security, cmd_tx, watch_rx),
        Err(HttpParseError::Empty) => return,
        Err(HttpParseError::HeadersTooLarge) => {
            let body = serde_json::json!({"ok": false, "error": "Request headers too large"})
                .to_string();
            format_http_json_response(431, "Request Header Fields Too Large", &body, None)
        }
        Err(HttpParseError::PayloadTooLarge) => {
            let body =
                serde_json::json!({"ok": false, "error": "Request payload too large"}).to_string();
            format_http_json_response(413, "Payload Too Large", &body, None)
        }
        Err(HttpParseError::Malformed(msg)) => {
            let body = serde_json::json!({"ok": false, "error": msg}).to_string();
            format_http_json_response(400, "Bad Request", &body, None)
        }
        Err(HttpParseError::Io(_)) => return,
    };

    let _ = stream.write_all(&response_bytes);
    let _ = stream.flush();
}

/// Builds the `GET /status` JSON payload directly from the latest `EngineSnapshot`.
pub fn status_from_snapshot(snap: &EngineSnapshot) -> IpcStatusResponse {
    let active_preset = active_preset_display_name(
        snap.config.active_preset.as_deref(),
        &snap.config.presets,
    );
    let presets = snap
        .config
        .presets
        .iter()
        .map(|p| p.name.clone())
        .collect();
    IpcStatusResponse {
        ok: true,
        active_preset,
        presets,
        zones: snap.config.zones.len(),
        mode: snap.ipc_mode,
    }
}

/// Resolves an active preset ID (`config.active_preset`) to its human-readable display name,
/// returning `""` when no preset is active.
pub fn active_preset_display_name(active_id: Option<&str>, presets: &[Preset]) -> String {
    let Some(id) = active_id else {
        return String::new();
    };
    presets
        .iter()
        .find(|p| p.id == id || p.id.eq_ignore_ascii_case(id))
        .map(|p| p.name.clone())
        .unwrap_or_else(|| id.to_string())
}

/// Case-insensitive preset lookup matching by display name, ID, or normalized slug
/// (e.g. `"kiln ember"`, `"Kiln Ember"`, `"kiln-ember"`, `"kiln_ember"`).
pub fn match_preset<'a>(presets: &'a [Preset], query: &str) -> Option<&'a Preset> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(found) = presets
        .iter()
        .find(|p| p.name.trim().eq_ignore_ascii_case(trimmed))
    {
        return Some(found);
    }
    if let Some(found) = presets
        .iter()
        .find(|p| p.id.trim().eq_ignore_ascii_case(trimmed))
    {
        return Some(found);
    }
    let needle_slug = normalize_slug(trimmed);
    if needle_slug.is_empty() {
        return None;
    }
    presets.iter().find(|p| {
        normalize_slug(&p.id) == needle_slug || normalize_slug(&p.name) == needle_slug
    })
}

fn normalize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn parse_preset_request(body: &[u8]) -> Result<String, String> {
    let req: PresetRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid JSON body: {e}"))?;
    let trimmed = req.name.trim();
    if trimmed.is_empty() {
        return Err("Preset 'name' cannot be empty".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn parse_palette_request(body: &[u8]) -> Result<IpcPaletteOverride, String> {
    let req: PaletteRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid JSON body: {e}"))?;
    let primary = parse_hex_rgb(&req.primary)
        .ok_or_else(|| format!("Invalid 'primary' hex color: \"{}\"", req.primary.trim()))?;
    let secondary = match req.secondary.as_deref().map(str::trim) {
        Some(raw) if !raw.is_empty() => parse_hex_rgb(raw)
            .ok_or_else(|| format!("Invalid 'secondary' hex color: \"{raw}\""))?,
        _ => [primary[0] / 3, primary[1] / 3, primary[2] / 3],
    };
    let brightness = match req.brightness {
        Some(v) => {
            if !v.is_finite() || !(0.0..=100.0).contains(&v) {
                return Err(format!(
                    "Invalid 'brightness' value {v}; expected 0.0..=1.0 (or 0..=100)"
                ));
            }
            let pct = if v <= 1.0 {
                (v * 100.0).round() as u8
            } else {
                v.round() as u8
            };
            Some(pct.min(100))
        }
        None => None,
    };

    Ok(IpcPaletteOverride {
        primary,
        secondary,
        brightness,
    })
}

pub fn parse_mode_request(body: &[u8]) -> Result<IpcLightingMode, String> {
    let req: ModeRequest =
        serde_json::from_slice(body).map_err(|e| format!("Invalid JSON body: {e}"))?;
    IpcLightingMode::parse(&req.mode).ok_or_else(|| {
        format!(
            "Unknown mode \"{}\"; expected \"normal\", \"gaming\", or \"ambient\"",
            req.mode.trim()
        )
    })
}

fn route_request(
    req: &HttpRequest,
    security: &IpcSecurityConfig,
    cmd_tx: &mpsc::Sender<EngineCommand>,
    watch_rx: &watch::Receiver<EngineSnapshot>,
) -> Vec<u8> {
    if !req
        .headers
        .get("host")
        .is_some_and(|h| is_valid_loopback_host(h, security.bound_port))
    {
        let body = serde_json::json!({
            "ok": false,
            "error": "Forbidden Host header",
        })
        .to_string();
        return format_http_json_response(403, "Forbidden", &body, None);
    }

    if req.headers.contains_key("origin") {
        let body = serde_json::json!({
            "ok": false,
            "error": "Cross-origin requests are forbidden",
        })
        .to_string();
        return format_http_json_response(403, "Forbidden", &body, None);
    }

    if let Some(ref expected) = security.auth_token
        && !is_bearer_authorized(&req.headers, expected)
    {
        let body = serde_json::json!({
            "ok": false,
            "error": "Unauthorized",
        })
        .to_string();
        return format_http_json_response_with_extra(
            401,
            "Unauthorized",
            &body,
            None,
            Some("WWW-Authenticate: Bearer"),
        );
    }

    if req.method == "POST"
        && !req
            .headers
            .get("content-type")
            .is_some_and(|ct| is_json_content_type(ct))
    {
        let body = serde_json::json!({
            "ok": false,
            "error": "Content-Type must be application/json",
        })
        .to_string();
        return format_http_json_response(415, "Unsupported Media Type", &body, None);
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/status") => {
            let status = status_from_snapshot(&watch_rx.borrow());
            let body = serde_json::to_string(&status)
                .unwrap_or_else(|_| "{\"ok\":false,\"error\":\"serialization error\"}".to_string());
            format_http_json_response(200, "OK", &body, None)
        }
        ("POST", "/preset") => {
            let name = match parse_preset_request(&req.body) {
                Ok(n) => n,
                Err(msg) => {
                    let body = serde_json::json!({"ok": false, "error": msg}).to_string();
                    return format_http_json_response(400, "Bad Request", &body, None);
                }
            };
            let (reply_tx, reply_rx) = mpsc::channel();
            if cmd_tx
                .send(EngineCommand::IpcApplyPreset {
                    name,
                    reply: reply_tx,
                })
                .is_err()
            {
                return engine_unavailable_response();
            }
            match reply_rx.recv_timeout(ENGINE_REPLY_TIMEOUT) {
                Ok(IpcCommandReply::PresetApplied { active_preset }) => {
                    let body = serde_json::json!({
                        "ok": true,
                        "active_preset": active_preset,
                    })
                    .to_string();
                    format_http_json_response(200, "OK", &body, None)
                }
                Ok(IpcCommandReply::PresetNotFound { query, presets }) => {
                    let body = serde_json::json!({
                        "ok": false,
                        "error": format!("Unknown preset \"{query}\""),
                        "presets": presets,
                    })
                    .to_string();
                    format_http_json_response(404, "Not Found", &body, None)
                }
                _ => engine_unavailable_response(),
            }
        }
        ("POST", "/palette") => {
            let palette = match parse_palette_request(&req.body) {
                Ok(p) => p,
                Err(msg) => {
                    let body = serde_json::json!({"ok": false, "error": msg}).to_string();
                    return format_http_json_response(400, "Bad Request", &body, None);
                }
            };
            let (reply_tx, reply_rx) = mpsc::channel();
            if cmd_tx
                .send(EngineCommand::IpcApplyPalette {
                    palette,
                    reply: reply_tx,
                })
                .is_err()
            {
                return engine_unavailable_response();
            }
            match reply_rx.recv_timeout(ENGINE_REPLY_TIMEOUT) {
                Ok(IpcCommandReply::PaletteApplied {
                    mode,
                    primary,
                    secondary,
                    brightness,
                }) => {
                    let body = serde_json::json!({
                        "ok": true,
                        "mode": mode,
                        "primary": format_hex_rgb(primary),
                        "secondary": format_hex_rgb(secondary),
                        "brightness": (brightness as f32) / 100.0,
                    })
                    .to_string();
                    format_http_json_response(200, "OK", &body, None)
                }
                _ => engine_unavailable_response(),
            }
        }
        ("POST", "/mode") => {
            let mode = match parse_mode_request(&req.body) {
                Ok(m) => m,
                Err(msg) => {
                    let body = serde_json::json!({"ok": false, "error": msg}).to_string();
                    return format_http_json_response(400, "Bad Request", &body, None);
                }
            };
            let (reply_tx, reply_rx) = mpsc::channel();
            if cmd_tx
                .send(EngineCommand::IpcSetMode {
                    mode,
                    reply: reply_tx,
                })
                .is_err()
            {
                return engine_unavailable_response();
            }
            match reply_rx.recv_timeout(ENGINE_REPLY_TIMEOUT) {
                Ok(IpcCommandReply::ModeApplied {
                    mode,
                    active_preset,
                }) => {
                    let body = serde_json::json!({
                        "ok": true,
                        "mode": mode,
                        "active_preset": active_preset,
                    })
                    .to_string();
                    format_http_json_response(200, "OK", &body, None)
                }
                _ => engine_unavailable_response(),
            }
        }
        (_, "/status") => {
            let body =
                serde_json::json!({"ok": false, "error": "Method not allowed; use GET"})
                    .to_string();
            format_http_json_response(405, "Method Not Allowed", &body, Some("GET"))
        }
        (_, "/preset" | "/palette" | "/mode") => {
            let body =
                serde_json::json!({"ok": false, "error": "Method not allowed; use POST"})
                    .to_string();
            format_http_json_response(405, "Method Not Allowed", &body, Some("POST"))
        }
        _ => {
            let body = serde_json::json!({
                "ok": false,
                "error": format!("Unknown endpoint \"{}\"", req.path),
            })
            .to_string();
            format_http_json_response(404, "Not Found", &body, None)
        }
    }
}

fn engine_unavailable_response() -> Vec<u8> {
    let body = serde_json::json!({
        "ok": false,
        "error": "Airglow engine unavailable or timed out",
    })
    .to_string();
    format_http_json_response(503, "Service Unavailable", &body, None)
}

pub fn format_http_json_response(
    status_code: u16,
    reason: &str,
    body_json: &str,
    allow_header: Option<&str>,
) -> Vec<u8> {
    format_http_json_response_with_extra(status_code, reason, body_json, allow_header, None)
}

fn format_http_json_response_with_extra(
    status_code: u16,
    reason: &str,
    body_json: &str,
    allow_header: Option<&str>,
    extra_header: Option<&str>,
) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n",
        body_json.len()
    );
    if let Some(allow) = allow_header {
        out.push_str("Allow: ");
        out.push_str(allow);
        out.push_str("\r\n");
    }
    if let Some(extra) = extra_header {
        out.push_str(extra);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.push_str(body_json);
    out.into_bytes()
}

fn normalize_path(target: &str) -> String {
    let without_query = target.split('?').next().unwrap_or(target);
    let trimmed = without_query.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    for i in 0..buf.len() {
        if i + 4 <= buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if i + 2 <= buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
    }
    None
}

fn parse_http_request_from_stream(stream: &mut TcpStream) -> Result<HttpRequest, HttpParseError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];

    let (head_end, body_start) = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HttpParseError::HeadersTooLarge);
        }
        let n = stream
            .read(&mut tmp)
            .map_err(|e| HttpParseError::Io(e.to_string()))?;
        if n == 0 {
            if buf.is_empty() {
                return Err(HttpParseError::Empty);
            }
            return Err(HttpParseError::Malformed(
                "Incomplete HTTP request headers".to_string(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let (method, path, headers) = parse_request_head(&buf[..head_end])?;

    if headers
        .get("expect")
        .is_some_and(|v| v.to_ascii_lowercase().contains("100-continue"))
    {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    let leftover = &buf[body_start..];
    let body = read_http_body(stream, &headers, leftover)?;
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

/// Parses a complete HTTP/1.1 request from any `Read` source (used by unit tests).
pub fn parse_http_request<R: Read>(reader: &mut R) -> Result<HttpRequest, HttpParseError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];

    let (head_end, body_start) = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HttpParseError::HeadersTooLarge);
        }
        let n = reader
            .read(&mut tmp)
            .map_err(|e| HttpParseError::Io(e.to_string()))?;
        if n == 0 {
            if buf.is_empty() {
                return Err(HttpParseError::Empty);
            }
            return Err(HttpParseError::Malformed(
                "Incomplete HTTP request headers".to_string(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let (method, path, headers) = parse_request_head(&buf[..head_end])?;
    let leftover = &buf[body_start..];
    let body = read_http_body(reader, &headers, leftover)?;
    Ok(HttpRequest {
        method,
        path,
        headers,
        body,
    })
}

fn parse_request_head(head: &[u8]) -> Result<(String, String, HashMap<String, String>), HttpParseError> {
    let head_str = std::str::from_utf8(head)
        .map_err(|_| HttpParseError::Malformed("HTTP headers must be valid UTF-8".to_string()))?;
    let mut lines = head_str.lines();
    let request_line = lines
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HttpParseError::Malformed("Missing HTTP request line".to_string()))?;

    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| HttpParseError::Malformed("Missing HTTP method".to_string()))?
        .to_ascii_uppercase();
    let target = parts
        .next()
        .ok_or_else(|| HttpParseError::Malformed("Missing HTTP target".to_string()))?;
    let version = parts
        .next()
        .ok_or_else(|| HttpParseError::Malformed("Missing HTTP version".to_string()))?;
    if !version.starts_with("HTTP/") {
        return Err(HttpParseError::Malformed(format!(
            "Unsupported HTTP version \"{version}\""
        )));
    }

    let mut headers = HashMap::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    Ok((method, normalize_path(target), headers))
}

fn read_http_body<R: Read>(
    reader: &mut R,
    headers: &HashMap<String, String>,
    leftover: &[u8],
) -> Result<Vec<u8>, HttpParseError> {
    if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        return read_chunked_body(reader, leftover);
    }

    let content_length = match headers.get("content-length") {
        Some(raw) => raw.trim().parse::<usize>().map_err(|_| {
            HttpParseError::Malformed(format!("Invalid Content-Length \"{raw}\""))
        })?,
        None => 0,
    };
    if content_length > MAX_BODY_BYTES {
        return Err(HttpParseError::PayloadTooLarge);
    }
    if content_length == 0 {
        return Ok(Vec::new());
    }

    let mut body = Vec::with_capacity(content_length);
    let take_from_leftover = leftover.len().min(content_length);
    body.extend_from_slice(&leftover[..take_from_leftover]);

    let remaining = content_length - body.len();
    if remaining > 0 {
        let start = body.len();
        body.resize(content_length, 0);
        reader
            .read_exact(&mut body[start..])
            .map_err(|e| HttpParseError::Io(e.to_string()))?;
    }
    Ok(body)
}

fn read_chunked_body<R: Read>(reader: &mut R, leftover: &[u8]) -> Result<Vec<u8>, HttpParseError> {
    let mut raw = leftover.to_vec();
    let mut decoded = Vec::new();
    let mut cursor = 0usize;
    let mut tmp = [0u8; 1024];

    loop {
        // Ensure we have a complete chunk-size line ending in '\n'
        let line_end = loop {
            if let Some(rel) = raw[cursor..].iter().position(|&b| b == b'\n') {
                break cursor + rel;
            }
            if raw.len() > MAX_BODY_BYTES * 2 {
                return Err(HttpParseError::PayloadTooLarge);
            }
            let n = reader
                .read(&mut tmp)
                .map_err(|e| HttpParseError::Io(e.to_string()))?;
            if n == 0 {
                return Err(HttpParseError::Malformed(
                    "Unexpected EOF while reading chunk size".to_string(),
                ));
            }
            raw.extend_from_slice(&tmp[..n]);
        };

        let size_line = std::str::from_utf8(&raw[cursor..line_end])
            .map_err(|_| HttpParseError::Malformed("Invalid chunk header UTF-8".to_string()))?
            .trim();
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| HttpParseError::Malformed(format!("Invalid chunk size \"{size_hex}\"")))?;
        cursor = line_end + 1;

        if chunk_size == 0 {
            break;
        }
        if decoded.len().saturating_add(chunk_size) > MAX_BODY_BYTES {
            return Err(HttpParseError::PayloadTooLarge);
        }

        let needed_end = cursor + chunk_size + 2; // chunk bytes + CRLF
        while raw.len() < needed_end {
            let n = reader
                .read(&mut tmp)
                .map_err(|e| HttpParseError::Io(e.to_string()))?;
            if n == 0 {
                if raw.len() >= cursor + chunk_size {
                    break;
                }
                return Err(HttpParseError::Malformed(
                    "Unexpected EOF while reading chunk data".to_string(),
                ));
            }
            raw.extend_from_slice(&tmp[..n]);
        }

        decoded.extend_from_slice(&raw[cursor..cursor + chunk_size]);
        cursor += chunk_size;
        if raw.get(cursor) == Some(&b'\r') {
            cursor += 1;
        }
        if raw.get(cursor) == Some(&b'\n') {
            cursor += 1;
        }
    }

    Ok(decoded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use std::io::Cursor;

    #[test]
    fn parses_http_get_and_post_requests_and_normalizes_paths() {
        let raw_get = b"GET /status/?foo=1 HTTP/1.1\r\nHost: 127.0.0.1:17421\r\n\r\n";
        let req = parse_http_request(&mut Cursor::new(raw_get.as_slice())).expect("valid GET");
        assert_eq!(req.method, "GET");
        assert_eq!(req.path, "/status");
        assert!(req.body.is_empty());

        let payload = br#"{"name":"Kiln Ember"}"#;
        let raw_post = format!(
            "POST /preset HTTP/1.1\r\nHost: 127.0.0.1:17421\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            payload.len(),
            std::str::from_utf8(payload).unwrap()
        );
        let post = parse_http_request(&mut Cursor::new(raw_post.as_bytes())).expect("valid POST");
        assert_eq!(post.method, "POST");
        assert_eq!(post.path, "/preset");
        assert_eq!(post.body, payload);
    }

    #[test]
    fn parses_chunked_http_post_request() {
        let raw = concat!(
            "POST /mode HTTP/1.1\r\n",
            "Host: 127.0.0.1:17421\r\n",
            "Transfer-Encoding: chunked\r\n",
            "\r\n",
            "8\r\n{\"mode\":\r\n",
            "9\r\n\"gaming\"}\r\n",
            "0\r\n\r\n"
        );
        let req = parse_http_request(&mut Cursor::new(raw.as_bytes())).expect("chunked POST");
        assert_eq!(req.path, "/mode");
        assert_eq!(req.body, br#"{"mode":"gaming"}"#);
        assert_eq!(
            parse_mode_request(&req.body).unwrap(),
            IpcLightingMode::Gaming
        );
    }

    #[test]
    fn rejects_oversized_payload_and_malformed_requests() {
        let too_big = b"POST /preset HTTP/1.1\r\nContent-Length: 999999\r\n\r\n";
        assert_eq!(
            parse_http_request(&mut Cursor::new(too_big.as_slice())),
            Err(HttpParseError::PayloadTooLarge)
        );

        let bad_line = b"GARBAGE\r\n\r\n";
        assert!(matches!(
            parse_http_request(&mut Cursor::new(bad_line.as_slice())),
            Err(HttpParseError::Malformed(_))
        ));
    }

    #[test]
    fn matches_presets_case_insensitively_by_name_id_and_slug() {
        let mut cfg = AppConfig::default();
        let mut kiln = cfg.presets[0].clone();
        kiln.id = "kiln-ember".to_string();
        kiln.name = "Kiln Ember".to_string();
        cfg.presets.push(kiln);

        let mut meteor = cfg.presets[0].clone();
        meteor.id = "meteor-watch".to_string();
        meteor.name = "Meteor watch".to_string();
        cfg.presets.push(meteor);

        assert_eq!(
            match_preset(&cfg.presets, "kiln ember").map(|p| p.id.as_str()),
            Some("kiln-ember")
        );
        assert_eq!(
            match_preset(&cfg.presets, "  KILN EMBER  ").map(|p| p.name.as_str()),
            Some("Kiln Ember")
        );
        assert_eq!(
            match_preset(&cfg.presets, "kiln_ember").map(|p| p.id.as_str()),
            Some("kiln-ember")
        );
        assert_eq!(
            match_preset(&cfg.presets, "METEOR WATCH").map(|p| p.name.as_str()),
            Some("Meteor watch")
        );
        assert_eq!(
            match_preset(&cfg.presets, "meteor-watch").map(|p| p.id.as_str()),
            Some("meteor-watch")
        );
        assert!(match_preset(&cfg.presets, "does-not-exist").is_none());
        assert!(match_preset(&cfg.presets, "   ").is_none());
    }

    #[test]
    fn parses_palette_and_mode_payloads_with_validation() {
        let pal = parse_palette_request(
            br##"{"primary":"#E07A47","secondary":"#8FA88B","brightness":0.75}"##,
        )
        .expect("valid palette");
        assert_eq!(pal.primary, [0xE0, 0x7A, 0x47]);
        assert_eq!(pal.secondary, [0x8F, 0xA8, 0x8B]);
        assert_eq!(pal.brightness, Some(75));

        // Optional secondary and 0..100 brightness fallback
        let pal_min = parse_palette_request(br##"{"primary":"60A5FA","brightness":50}"##)
            .expect("valid palette with defaults");
        assert_eq!(pal_min.primary, [0x60, 0xA5, 0xFA]);
        assert_eq!(pal_min.secondary, [0x20, 0x37, 0x53]);
        assert_eq!(pal_min.brightness, Some(50));

        assert!(parse_palette_request(br##"{"primary":"not-hex"}"##).is_err());
        assert!(parse_palette_request(br##"{"primary":"#E07A47","brightness":-0.2}"##).is_err());
        assert!(parse_palette_request(br##"{"primary":"#E07A47","brightness":150}"##).is_err());

        assert_eq!(
            parse_mode_request(br#"{"mode":"GAMING"}"#).unwrap(),
            IpcLightingMode::Gaming
        );
        assert_eq!(
            parse_mode_request(br#"{"mode":"normal"}"#).unwrap(),
            IpcLightingMode::Normal
        );
        assert_eq!(
            parse_mode_request(br#"{"mode":"Ambient"}"#).unwrap(),
            IpcLightingMode::Ambient
        );
        assert!(parse_mode_request(br#"{"mode":"disco"}"#).is_err());
    }

    #[test]
    fn refuses_non_loopback_bind_address() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let err = IpcServerHandle::spawn_on("0.0.0.0:0".parse().unwrap(), cmd_tx, watch_rx)
            .err()
            .expect("0.0.0.0 must be rejected");
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn handles_port_already_bound_gracefully_without_panicking() {
        let occupied = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        let addr = occupied.local_addr().unwrap();

        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let (cmd_tx, _cmd_rx) = mpsc::channel();

        let res = IpcServerHandle::spawn_on(addr, cmd_tx, watch_rx);
        assert!(res.is_err(), "already-bound port should return Err cleanly");
        drop(occupied);
    }

    #[test]
    fn loads_or_creates_persistent_hex_ipc_token() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_ipc_token_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let token1 = load_or_create_ipc_token(&dir).expect("create token");
        assert_eq!(token1.len(), 64);
        assert!(token1.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(dir.join(IPC_TOKEN_FILENAME).is_file());

        let token2 = load_or_create_ipc_token(&dir).expect("reload token");
        assert_eq!(token1, token2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn validates_loopback_host_origin_content_type_and_bearer_token() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string();

        let ipc = IpcServerHandle::spawn_on_with_token(
            "127.0.0.1:0".parse().unwrap(),
            cmd_tx,
            watch_rx,
            Some(token.clone()),
        )
        .expect("spawn secured IPC server");
        let addr = ipc.local_addr();
        let port = addr.port();

        fn send_raw(addr: SocketAddr, raw_req: &str) -> u16 {
            let mut stream =
                TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
            stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            stream.write_all(raw_req.as_bytes()).expect("write");
            let mut resp = String::new();
            stream.read_to_string(&mut resp).expect("read");
            resp.lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0)
        }

        // 1. Missing Host -> 403
        assert_eq!(
            send_raw(
                addr,
                &format!("GET /status HTTP/1.1\r\nAuthorization: Bearer {token}\r\n\r\n")
            ),
            403
        );

        // 2. Non-loopback Host (DNS rebinding) -> 403
        assert_eq!(
            send_raw(
                addr,
                &format!(
                    "GET /status HTTP/1.1\r\nHost: evil.example:{port}\r\nAuthorization: Bearer {token}\r\n\r\n"
                )
            ),
            403
        );

        // 3. Loopback Host with mismatched port -> 403
        let wrong_port = if port == 17422 { 17423 } else { 17422 };
        assert_eq!(
            send_raw(
                addr,
                &format!(
                    "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{wrong_port}\r\nAuthorization: Bearer {token}\r\n\r\n"
                )
            ),
            403
        );

        // 4. Present Origin header -> 403
        assert_eq!(
            send_raw(
                addr,
                &format!(
                    "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nAuthorization: Bearer {token}\r\n\r\n"
                )
            ),
            403
        );

        // 5. Missing Authorization token -> 401
        assert_eq!(
            send_raw(addr, &format!("GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n")),
            401
        );

        // 6. Wrong Authorization token -> 401
        assert_eq!(
            send_raw(
                addr,
                &format!(
                    "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer wrongtoken\r\n\r\n"
                )
            ),
            401
        );

        // 7. POST with text/plain Content-Type (CORS-simple attempt) -> 415
        let payload = r#"{"name":"Gaming"}"#;
        assert_eq!(
            send_raw(
                addr,
                &format!(
                    "POST /preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{payload}",
                    payload.len()
                )
            ),
            415
        );

        // 8. POST with missing Content-Type -> 415
        assert_eq!(
            send_raw(
                addr,
                &format!(
                    "POST /preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{payload}",
                    payload.len()
                )
            ),
            415
        );

        // 9. Valid GET /status with 127.0.0.1, localhost, and [::1] + Bearer token -> 200
        for host in [
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            format!("[::1]:{port}"),
            "127.0.0.1".to_string(),
        ] {
            assert_eq!(
                send_raw(
                    addr,
                    &format!(
                        "GET /status HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\n\r\n"
                    )
                ),
                200,
                "valid loopback Host {host} should succeed"
            );
        }

        // 10. Valid POST /preset with application/json; charset=utf-8 and Bearer token reaches engine
        let post_req = format!(
            "POST /preset HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {token}\r\nContent-Type: Application/JSON; charset=utf-8\r\nContent-Length: {}\r\n\r\n{payload}",
            payload.len()
        );
        let post_thread = thread::spawn(move || send_raw(addr, &post_req));
        let cmd = cmd_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("authenticated POST /preset reaches engine");
        match cmd {
            EngineCommand::IpcApplyPreset { name, reply } => {
                assert_eq!(name, "Gaming");
                let _ = reply.send(IpcCommandReply::PresetApplied {
                    active_preset: "Gaming".to_string(),
                });
            }
            other => panic!("unexpected command: {other:?}"),
        }
        assert_eq!(post_thread.join().unwrap(), 200);

        drop(ipc);
    }
}
