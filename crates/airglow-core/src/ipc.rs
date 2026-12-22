//! Localhost-only HTTP/1.1 JSON IPC server (`127.0.0.1:17421`) for external integrations
//! (e.g. Project Aether `aether-core` day/night sync and Game Shield).
//!
//! All state mutations flow strictly through `EngineCommand` into Airglow's single engine
//! loop so the Iced UI, system tray, HID devices, and OpenRGB (`127.0.0.1:6742`) stay 100%
//! synchronized under the Single-Writer Rule.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::watch;

use crate::config::{Preset, parse_hex_rgb};
use crate::engine::{EngineCommand, EngineSnapshot};

pub const IPC_PORT: u16 = 17421;
pub const IPC_BIND_ADDR: &str = "127.0.0.1:17421";
pub const IPC_TOKEN_FILENAME: &str = "ipc.token";

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;
const MAX_CONCURRENT_CONNS: usize = 16;
const MAX_WORKER_THREADS: usize = 4;
const MAX_REQUESTS_PER_CONN: usize = 100;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const REQUEST_READ_DEADLINE: Duration = IO_TIMEOUT;
const KEEP_ALIVE_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const KEEP_ALIVE_POLL_SLICE: Duration = Duration::from_millis(250);
const ENGINE_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

const ERR_BUSY_JSON: &str = r#"{"ok":false,"error":"IPC server busy"}"#;
const ERR_HEADERS_TOO_LARGE_JSON: &str = r#"{"ok":false,"error":"Request headers too large"}"#;
const ERR_PAYLOAD_TOO_LARGE_JSON: &str = r#"{"ok":false,"error":"Request payload too large"}"#;
const ERR_FORBIDDEN_HOST_JSON: &str = r#"{"ok":false,"error":"Forbidden Host header"}"#;
const ERR_FORBIDDEN_ORIGIN_JSON: &str =
    r#"{"ok":false,"error":"Cross-origin requests are forbidden"}"#;
const ERR_UNAUTHORIZED_JSON: &str = r#"{"ok":false,"error":"Unauthorized"}"#;
const ERR_UNSUPPORTED_MEDIA_JSON: &str =
    r#"{"ok":false,"error":"Content-Type must be application/json"}"#;
const ERR_METHOD_GET_JSON: &str = r#"{"ok":false,"error":"Method not allowed; use GET"}"#;
const ERR_METHOD_POST_JSON: &str = r#"{"ok":false,"error":"Method not allowed; use POST"}"#;
const ERR_ENGINE_UNAVAILABLE_JSON: &str =
    r#"{"ok":false,"error":"Airglow engine unavailable or timed out"}"#;
const ERR_SERIALIZE_JSON: &str = r#"{"ok":false,"error":"serialization error"}"#;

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
        let t = raw.trim();
        if t.eq_ignore_ascii_case("normal") {
            Some(Self::Normal)
        } else if t.eq_ignore_ascii_case("gaming") {
            Some(Self::Gaming)
        } else if t.eq_ignore_ascii_case("ambient") {
            Some(Self::Ambient)
        } else {
            None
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
/// Strips any leading UTF-8 BOM (`\u{FEFF}`) and propagates transient non-`NotFound` read errors
/// without overwriting an existing token file.
pub fn load_or_create_ipc_token(dir: &Path) -> io::Result<String> {
    let path = dir.join(IPC_TOKEN_FILENAME);
    match fs::read_to_string(&path) {
        Ok(raw) => {
            let existing = raw.trim().trim_start_matches('\u{FEFF}').trim();
            if existing.len() >= 32 && existing.bytes().all(|b| b.is_ascii_graphic()) {
                return Ok(existing.to_string());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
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

fn is_bearer_header_authorized(raw_header: Option<&str>, expected_token: &str) -> bool {
    let Some(raw) = raw_header else {
        return false;
    };
    let Some((scheme, provided)) = raw.trim().split_once(char::is_whitespace) else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer")
        && constant_time_eq(provided.trim().as_bytes(), expected_token.as_bytes())
}

fn contains_ascii_icase(haystack: &str, needle_lower: &[u8]) -> bool {
    let h = haystack.as_bytes();
    if needle_lower.is_empty() {
        return true;
    }
    if h.len() < needle_lower.len() {
        return false;
    }
    h.windows(needle_lower.len())
        .any(|w| w.iter().zip(needle_lower).all(|(&a, &b)| a.to_ascii_lowercase() == b))
}

fn header_requests_keep_alive(connection: Option<&str>) -> bool {
    let Some(raw) = connection else {
        return false;
    };
    let mut wants_keep_alive = false;
    for token in raw.split(',') {
        let t = token.trim();
        if t.eq_ignore_ascii_case("close") {
            return false;
        }
        if t.eq_ignore_ascii_case("keep-alive") {
            wants_keep_alive = true;
        }
    }
    wants_keep_alive
}

fn format_hex_rgb_stack(rgb: [u8; 3]) -> [u8; 7] {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    [
        b'#',
        HEX[(rgb[0] >> 4) as usize],
        HEX[(rgb[0] & 0x0f) as usize],
        HEX[(rgb[1] >> 4) as usize],
        HEX[(rgb[1] & 0x0f) as usize],
        HEX[(rgb[2] >> 4) as usize],
        HEX[(rgb[2] & 0x0f) as usize],
    ]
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
                .map(|t| t.trim().trim_start_matches('\u{FEFF}').trim().to_string())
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

struct PoolQueue {
    jobs: VecDeque<(TcpStream, ConnSlotGuard)>,
    idle_workers: usize,
    shutdown: bool,
}

fn accept_loop(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    active_conns: Arc<AtomicUsize>,
    security: Arc<IpcSecurityConfig>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    watch_rx: watch::Receiver<EngineSnapshot>,
) {
    let pool = Arc::new((
        Mutex::new(PoolQueue {
            jobs: VecDeque::new(),
            idle_workers: 0,
            shutdown: false,
        }),
        Condvar::new(),
    ));
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    let mut busy_resp = Vec::new();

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
            write_http_json_response(
                &mut busy_resp,
                503,
                "Service Unavailable",
                ERR_BUSY_JSON,
                None,
                None,
                false,
            );
            let _ = busy_stream.write_all(&busy_resp);
            continue;
        }

        let guard = ConnSlotGuard {
            counter: Arc::clone(&active_conns),
        };

        workers.retain(|h| !h.is_finished());

        let should_spawn = {
            let (lock, cv) = &*pool;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            q.jobs.push_back((stream, guard));
            let need_worker = q.idle_workers == 0 && workers.len() < MAX_WORKER_THREADS;
            cv.notify_one();
            need_worker
        };

        if should_spawn {
            let w_pool = Arc::clone(&pool);
            let w_active = Arc::clone(&active_conns);
            let w_sec = Arc::clone(&security);
            let w_tx = cmd_tx.clone();
            let w_rx = watch_rx.clone();
            let w_stop = Arc::clone(&stop);
            if let Ok(handle) = thread::Builder::new()
                .name("airglow-ipc-worker".to_string())
                .spawn(move || {
                    let mut read_buf = Vec::with_capacity(2048);
                    let mut resp_buf = Vec::with_capacity(1024);
                    let mut json_buf = Vec::with_capacity(512);
                    loop {
                        let job = {
                            let (lock, cv) = &*w_pool;
                            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                            loop {
                                if let Some(item) = q.jobs.pop_front() {
                                    break Some(item);
                                }
                                if q.shutdown {
                                    break None;
                                }
                                q.idle_workers += 1;
                                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                                q.idle_workers -= 1;
                            }
                        };
                        let Some((stream, _guard)) = job else {
                            break;
                        };
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            handle_connection(
                                stream,
                                &w_sec,
                                &w_tx,
                                &w_rx,
                                &w_stop,
                                &w_pool,
                                &w_active,
                                &mut read_buf,
                                &mut resp_buf,
                                &mut json_buf,
                            );
                        }));
                        if read_buf.capacity() > 16 * 1024 {
                            read_buf = Vec::with_capacity(2048);
                        } else {
                            read_buf.clear();
                        }
                        if resp_buf.capacity() > 16 * 1024 {
                            resp_buf = Vec::with_capacity(1024);
                        } else {
                            resp_buf.clear();
                        }
                        if json_buf.capacity() > 16 * 1024 {
                            json_buf = Vec::with_capacity(512);
                        } else {
                            json_buf.clear();
                        }
                    }
                })
            {
                workers.push(handle);
            }
        }
    }

    // Signal workers to exit and wait for in-flight requests to finish cleanly.
    {
        let (lock, cv) = &*pool;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.shutdown = true;
        q.jobs.clear();
        cv.notify_all();
    }
    for handle in workers {
        let _ = handle.join();
    }
}

#[derive(Default)]
struct FastHeaders<'a> {
    host: Option<&'a str>,
    has_origin: bool,
    authorization: Option<&'a str>,
    content_type: Option<&'a str>,
    content_length: Option<&'a str>,
    transfer_encoding: Option<&'a str>,
    expect: Option<&'a str>,
    connection: Option<&'a str>,
}

fn parse_fast_head(head: &[u8]) -> Result<(&str, &str, FastHeaders<'_>), HttpParseError> {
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
        .ok_or_else(|| HttpParseError::Malformed("Missing HTTP method".to_string()))?;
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

    let mut headers = FastHeaders::default();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("host") {
                if headers.host.is_some() {
                    return Err(HttpParseError::Malformed(
                        "Duplicate Host header".to_string(),
                    ));
                }
                headers.host = Some(val);
            } else if key.eq_ignore_ascii_case("origin") {
                headers.has_origin = true;
            } else if key.eq_ignore_ascii_case("authorization") {
                headers.authorization = Some(val);
            } else if key.eq_ignore_ascii_case("content-type") {
                headers.content_type = Some(val);
            } else if key.eq_ignore_ascii_case("content-length") {
                if headers.content_length.is_some() {
                    return Err(HttpParseError::Malformed(
                        "Duplicate Content-Length header".to_string(),
                    ));
                }
                headers.content_length = Some(val);
            } else if key.eq_ignore_ascii_case("transfer-encoding") {
                if headers.transfer_encoding.is_some() {
                    return Err(HttpParseError::Malformed(
                        "Duplicate Transfer-Encoding header".to_string(),
                    ));
                }
                if !val.eq_ignore_ascii_case("chunked") {
                    return Err(HttpParseError::Malformed(format!(
                        "Unsupported Transfer-Encoding \"{val}\""
                    )));
                }
                headers.transfer_encoding = Some(val);
            } else if key.eq_ignore_ascii_case("expect") {
                headers.expect = Some(val);
            } else if key.eq_ignore_ascii_case("connection") {
                headers.connection = Some(val);
            }
        }
    }
    if headers.transfer_encoding.is_some() && headers.content_length.is_some() {
        return Err(HttpParseError::Malformed(
            "Conflicting Transfer-Encoding and Content-Length headers".to_string(),
        ));
    }

    Ok((method, normalize_path_slice(target), headers))
}

fn has_queued_jobs(pool: &(Mutex<PoolQueue>, Condvar)) -> bool {
    pool.0
        .lock()
        .map(|q| !q.jobs.is_empty())
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn handle_connection(
    mut stream: TcpStream,
    security: &IpcSecurityConfig,
    cmd_tx: &mpsc::Sender<EngineCommand>,
    watch_rx: &watch::Receiver<EngineSnapshot>,
    stop: &AtomicBool,
    pool: &(Mutex<PoolQueue>, Condvar),
    active_conns: &AtomicUsize,
    read_buf: &mut Vec<u8>,
    resp_buf: &mut Vec<u8>,
    json_buf: &mut Vec<u8>,
) {
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    read_buf.clear();

    let mut tmp = [0u8; 1024];
    let mut requests_served = 0usize;

    loop {
        if stop.load(Ordering::Acquire) {
            break;
        }

        let is_keep_alive_wait = requests_served > 0;
        let idle_deadline = if is_keep_alive_wait {
            let _ = stream.set_read_timeout(Some(KEEP_ALIVE_POLL_SLICE));
            Some(Instant::now() + KEEP_ALIVE_IDLE_TIMEOUT)
        } else {
            None
        };
        let mut req_deadline = if is_keep_alive_wait && read_buf.is_empty() {
            None
        } else {
            Some(Instant::now() + REQUEST_READ_DEADLINE)
        };

        let mut scan_from = 0usize;
        let header_res: Result<(usize, usize), HttpParseError> = loop {
            if let Some(pos) = find_header_end_from(read_buf, scan_from) {
                break Ok(pos);
            }
            if read_buf.len() >= MAX_HEADER_BYTES {
                break Err(HttpParseError::HeadersTooLarge);
            }
            if stop.load(Ordering::Acquire) {
                break Err(HttpParseError::Empty);
            }
            if let Some(dl) = req_deadline {
                let Some(timeout) = remaining_read_timeout(dl, Instant::now()) else {
                    break Err(HttpParseError::Io("Request read deadline exceeded".to_string()));
                };
                let _ = stream.set_read_timeout(Some(timeout));
            }
            scan_from = read_buf.len();
            match stream.read(&mut tmp) {
                Ok(0) => {
                    if read_buf.is_empty() {
                        break Err(HttpParseError::Empty);
                    }
                    break Err(HttpParseError::Malformed(
                        "Incomplete HTTP request headers".to_string(),
                    ));
                }
                Ok(n) => {
                    if req_deadline.is_none() {
                        // First bytes of next keep-alive request arrived; enforce one total deadline.
                        req_deadline = Some(Instant::now() + REQUEST_READ_DEADLINE);
                    }
                    read_buf.extend_from_slice(&tmp[..n]);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                    if stop.load(Ordering::Acquire) {
                        break Err(HttpParseError::Empty);
                    }
                    if let Some(dl) = req_deadline {
                        if Instant::now() >= dl {
                            break Err(HttpParseError::Io(
                                "Request read deadline exceeded".to_string(),
                            ));
                        }
                        continue;
                    }
                    if is_keep_alive_wait
                        && read_buf.is_empty()
                        && (idle_deadline.is_some_and(|dl| Instant::now() >= dl)
                            || has_queued_jobs(pool))
                    {
                        break Err(HttpParseError::Empty);
                    }
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => break Err(HttpParseError::Io(e.to_string())),
            }
        };
        let req_deadline = req_deadline.unwrap_or_else(|| Instant::now() + REQUEST_READ_DEADLINE);

        let (head_end, body_start) = match header_res {
            Ok(pair) => pair,
            Err(HttpParseError::Empty | HttpParseError::Io(_)) => break,
            Err(HttpParseError::HeadersTooLarge) => {
                write_http_json_response(
                    resp_buf,
                    431,
                    "Request Header Fields Too Large",
                    ERR_HEADERS_TOO_LARGE_JSON,
                    None,
                    None,
                    false,
                );
                let _ = stream.write_all(resp_buf);
                let _ = stream.flush();
                break;
            }
            Err(HttpParseError::PayloadTooLarge) => {
                write_http_json_response(
                    resp_buf,
                    413,
                    "Payload Too Large",
                    ERR_PAYLOAD_TOO_LARGE_JSON,
                    None,
                    None,
                    false,
                );
                let _ = stream.write_all(resp_buf);
                let _ = stream.flush();
                break;
            }
            Err(HttpParseError::Malformed(msg)) => {
                write_error_response(resp_buf, json_buf, 400, "Bad Request", &msg, false);
                let _ = stream.write_all(resp_buf);
                let _ = stream.flush();
                break;
            }
        };

        // Parse request line + known headers once; validate security before sending 100 Continue
        // or reading the body. Record byte ranges so we never re-parse headers or re-validate
        // security after reading the body.
        let mut rejected_security = false;
        let (
            is_chunked,
            content_length,
            expect_continue,
            client_keep_alive,
            is_get,
            is_post,
            is_json_ct,
            path_range,
        ) = {
            let head_base = read_buf.as_ptr() as usize;
            match parse_fast_head(&read_buf[..head_end]) {
                Ok((m, p, headers)) => {
                    if !validate_request_security(&headers, security, false, resp_buf) {
                        rejected_security = true;
                        (false, 0, false, false, false, false, false, 0..0)
                    } else {
                        let chunked = headers
                            .transfer_encoding
                            .is_some_and(|v| contains_ascii_icase(v, b"chunked"));
                        let cl = if chunked {
                            0usize
                        } else {
                            match headers.content_length {
                                Some(raw) => match raw.trim().parse::<usize>() {
                                    Ok(n) => n,
                                    Err(_) => {
                                        let msg = format!("Invalid Content-Length \"{raw}\"");
                                        write_error_response(
                                            resp_buf,
                                            json_buf,
                                            400,
                                            "Bad Request",
                                            &msg,
                                            false,
                                        );
                                        let _ = stream.write_all(resp_buf);
                                        let _ = stream.flush();
                                        break;
                                    }
                                },
                                None => 0,
                            }
                        };
                        if cl > MAX_BODY_BYTES {
                            write_http_json_response(
                                resp_buf,
                                413,
                                "Payload Too Large",
                                ERR_PAYLOAD_TOO_LARGE_JSON,
                                None,
                                None,
                                false,
                            );
                            let _ = stream.write_all(resp_buf);
                            let _ = stream.flush();
                            break;
                        }
                        let exp = headers
                            .expect
                            .is_some_and(|v| contains_ascii_icase(v, b"100-continue"));
                        let ka = !chunked && header_requests_keep_alive(headers.connection);
                        let p_start = p.as_ptr() as usize - head_base;
                        let p_range = p_start..p_start + p.len();
                        (
                            chunked,
                            cl,
                            exp,
                            ka,
                            m.eq_ignore_ascii_case("GET"),
                            m.eq_ignore_ascii_case("POST"),
                            headers.content_type.is_some_and(is_json_content_type),
                            p_range,
                        )
                    }
                }
                Err(HttpParseError::Malformed(msg)) => {
                    write_error_response(resp_buf, json_buf, 400, "Bad Request", &msg, false);
                    let _ = stream.write_all(resp_buf);
                    let _ = stream.flush();
                    break;
                }
                Err(_) => break,
            }
        };
        if rejected_security {
            let _ = stream.write_all(resp_buf);
            let _ = stream.flush();
            break;
        }

        if expect_continue {
            let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
            let _ = stream.flush();
        }

        let mut chunked_body: Vec<u8> = Vec::new();
        let consumed: usize;
        if is_chunked {
            match read_chunked_body_bounded(
                &mut stream,
                &read_buf[body_start..],
                Some(req_deadline),
                Some(stop),
            ) {
                Ok(b) => {
                    chunked_body = b;
                    consumed = read_buf.len();
                }
                Err(HttpParseError::PayloadTooLarge) => {
                    write_http_json_response(
                        resp_buf,
                        413,
                        "Payload Too Large",
                        ERR_PAYLOAD_TOO_LARGE_JSON,
                        None,
                        None,
                        false,
                    );
                    let _ = stream.write_all(resp_buf);
                    let _ = stream.flush();
                    break;
                }
                Err(HttpParseError::Malformed(msg)) => {
                    write_error_response(resp_buf, json_buf, 400, "Bad Request", &msg, false);
                    let _ = stream.write_all(resp_buf);
                    let _ = stream.flush();
                    break;
                }
                Err(_) => break,
            }
        } else {
            let body_end = body_start + content_length;
            if read_buf.len() < body_end {
                let start = read_buf.len();
                read_buf.resize(body_end, 0);
                if read_fixed_body_bounded(
                    &mut stream,
                    &mut read_buf[start..body_end],
                    req_deadline,
                    stop,
                )
                .is_err()
                {
                    break;
                }
            }
            consumed = body_end;
        }

        requests_served += 1;
        let has_pool_pressure =
            active_conns.load(Ordering::Acquire) >= MAX_WORKER_THREADS || has_queued_jobs(pool);
        let keep_alive = client_keep_alive
            && requests_served < MAX_REQUESTS_PER_CONN
            && !has_pool_pressure
            && !stop.load(Ordering::Acquire);

        let Ok(path) = std::str::from_utf8(&read_buf[path_range]) else {
            break;
        };
        let body: &[u8] = if is_chunked {
            &chunked_body
        } else {
            &read_buf[body_start..consumed]
        };

        route_fast_request_validated(
            is_get,
            is_post,
            is_json_ct,
            path,
            body,
            cmd_tx,
            watch_rx,
            stop,
            keep_alive,
            resp_buf,
            json_buf,
        );

        if stream.write_all(resp_buf).is_err() || stream.flush().is_err() {
            break;
        }

        if !keep_alive {
            break;
        }
        if consumed < read_buf.len() {
            read_buf.copy_within(consumed.., 0);
            read_buf.truncate(read_buf.len() - consumed);
        } else {
            read_buf.clear();
        }
    }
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
    let trimmed = raw.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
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

#[derive(Serialize)]
struct ErrorBody<'a> {
    ok: bool,
    error: &'a str,
}

#[derive(Serialize)]
struct PresetAppliedBody<'a> {
    ok: bool,
    active_preset: &'a str,
}

#[derive(Serialize)]
struct PresetNotFoundBody<'a> {
    ok: bool,
    error: &'a str,
    presets: &'a [String],
}

#[derive(Serialize)]
struct PaletteAppliedBody<'a> {
    ok: bool,
    mode: IpcLightingMode,
    primary: &'a str,
    secondary: &'a str,
    brightness: f32,
}

#[derive(Serialize)]
struct ModeAppliedBody<'a> {
    ok: bool,
    mode: IpcLightingMode,
    active_preset: &'a str,
}

struct PresetNamesSeq<'a>(&'a [Preset]);

impl Serialize for PresetNamesSeq<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for preset in self.0 {
            seq.serialize_element(&preset.name)?;
        }
        seq.end()
    }
}

#[derive(Serialize)]
struct BorrowedStatusBody<'a> {
    ok: bool,
    active_preset: &'a str,
    presets: PresetNamesSeq<'a>,
    zones: usize,
    mode: IpcLightingMode,
}

fn active_preset_display_slice<'a>(active_id: Option<&'a str>, presets: &'a [Preset]) -> &'a str {
    let Some(id) = active_id else {
        return "";
    };
    presets
        .iter()
        .find(|p| p.id == id || p.id.eq_ignore_ascii_case(id))
        .map(|p| p.name.as_str())
        .unwrap_or(id)
}

fn serialize_into_json_buf<'a, T: Serialize>(json_buf: &'a mut Vec<u8>, value: &T) -> &'a str {
    json_buf.clear();
    if serde_json::to_writer(&mut *json_buf, value).is_ok()
        && let Ok(s) = std::str::from_utf8(json_buf)
    {
        return s;
    }
    ERR_SERIALIZE_JSON
}

fn write_error_response(
    resp_buf: &mut Vec<u8>,
    json_buf: &mut Vec<u8>,
    status_code: u16,
    reason: &str,
    error: &str,
    keep_alive: bool,
) {
    let body = serialize_into_json_buf(
        json_buf,
        &ErrorBody {
            ok: false,
            error,
        },
    );
    write_http_json_response(resp_buf, status_code, reason, body, None, None, keep_alive);
}

fn validate_request_security(
    headers: &FastHeaders<'_>,
    security: &IpcSecurityConfig,
    keep_alive: bool,
    resp_buf: &mut Vec<u8>,
) -> bool {
    if !headers
        .host
        .is_some_and(|h| is_valid_loopback_host(h, security.bound_port))
    {
        write_http_json_response(
            resp_buf,
            403,
            "Forbidden",
            ERR_FORBIDDEN_HOST_JSON,
            None,
            None,
            keep_alive,
        );
        return false;
    }

    if headers.has_origin {
        write_http_json_response(
            resp_buf,
            403,
            "Forbidden",
            ERR_FORBIDDEN_ORIGIN_JSON,
            None,
            None,
            keep_alive,
        );
        return false;
    }

    if let Some(ref expected) = security.auth_token
        && !is_bearer_header_authorized(headers.authorization, expected)
    {
        write_http_json_response(
            resp_buf,
            401,
            "Unauthorized",
            ERR_UNAUTHORIZED_JSON,
            None,
            Some("WWW-Authenticate: Bearer"),
            keep_alive,
        );
        return false;
    }

    true
}

fn recv_engine_reply(
    reply_rx: &mpsc::Receiver<IpcCommandReply>,
    stop: &AtomicBool,
    timeout: Duration,
) -> Option<IpcCommandReply> {
    let deadline = Instant::now() + timeout;
    loop {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        let now = Instant::now();
        if now >= deadline {
            return None;
        }
        let slice = (deadline - now).min(Duration::from_millis(50));
        match reply_rx.recv_timeout(slice) {
            Ok(reply) => return Some(reply),
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn route_fast_request_validated(
    is_get: bool,
    is_post: bool,
    is_json_ct: bool,
    path: &str,
    body: &[u8],
    cmd_tx: &mpsc::Sender<EngineCommand>,
    watch_rx: &watch::Receiver<EngineSnapshot>,
    stop: &AtomicBool,
    keep_alive: bool,
    resp_buf: &mut Vec<u8>,
    json_buf: &mut Vec<u8>,
) {
    if is_post && !is_json_ct {
        write_http_json_response(
            resp_buf,
            415,
            "Unsupported Media Type",
            ERR_UNSUPPORTED_MEDIA_JSON,
            None,
            None,
            keep_alive,
        );
        return;
    }

    match path {
        "/status" if is_get => {
            let snap = watch_rx.borrow();
            let active_preset = active_preset_display_slice(
                snap.config.active_preset.as_deref(),
                &snap.config.presets,
            );
            let status_body = BorrowedStatusBody {
                ok: true,
                active_preset,
                presets: PresetNamesSeq(&snap.config.presets),
                zones: snap.config.zones.len(),
                mode: snap.ipc_mode,
            };
            let json = serialize_into_json_buf(json_buf, &status_body);
            drop(snap);
            write_http_json_response(resp_buf, 200, "OK", json, None, None, keep_alive);
        }
        "/preset" if is_post => {
            let name = match parse_preset_request(body) {
                Ok(n) => n,
                Err(msg) => {
                    write_error_response(resp_buf, json_buf, 400, "Bad Request", &msg, keep_alive);
                    return;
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
                write_http_json_response(
                    resp_buf,
                    503,
                    "Service Unavailable",
                    ERR_ENGINE_UNAVAILABLE_JSON,
                    None,
                    None,
                    keep_alive,
                );
                return;
            }
            match recv_engine_reply(&reply_rx, stop, ENGINE_REPLY_TIMEOUT) {
                Some(IpcCommandReply::PresetApplied { active_preset }) => {
                    let json = serialize_into_json_buf(
                        json_buf,
                        &PresetAppliedBody {
                            ok: true,
                            active_preset: &active_preset,
                        },
                    );
                    write_http_json_response(resp_buf, 200, "OK", json, None, None, keep_alive);
                }
                Some(IpcCommandReply::PresetNotFound { query, presets }) => {
                    let err_msg = format!("Unknown preset \"{query}\"");
                    let json = serialize_into_json_buf(
                        json_buf,
                        &PresetNotFoundBody {
                            ok: false,
                            error: &err_msg,
                            presets: &presets,
                        },
                    );
                    write_http_json_response(
                        resp_buf,
                        404,
                        "Not Found",
                        json,
                        None,
                        None,
                        keep_alive,
                    );
                }
                _ => write_http_json_response(
                    resp_buf,
                    503,
                    "Service Unavailable",
                    ERR_ENGINE_UNAVAILABLE_JSON,
                    None,
                    None,
                    keep_alive,
                ),
            }
        }
        "/palette" if is_post => {
            let palette = match parse_palette_request(body) {
                Ok(p) => p,
                Err(msg) => {
                    write_error_response(resp_buf, json_buf, 400, "Bad Request", &msg, keep_alive);
                    return;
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
                write_http_json_response(
                    resp_buf,
                    503,
                    "Service Unavailable",
                    ERR_ENGINE_UNAVAILABLE_JSON,
                    None,
                    None,
                    keep_alive,
                );
                return;
            }
            match recv_engine_reply(&reply_rx, stop, ENGINE_REPLY_TIMEOUT) {
                Some(IpcCommandReply::PaletteApplied {
                    mode,
                    primary,
                    secondary,
                    brightness,
                }) => {
                    let p_hex = format_hex_rgb_stack(primary);
                    let s_hex = format_hex_rgb_stack(secondary);
                    let json = serialize_into_json_buf(
                        json_buf,
                        &PaletteAppliedBody {
                            ok: true,
                            mode,
                            primary: std::str::from_utf8(&p_hex).unwrap_or("#000000"),
                            secondary: std::str::from_utf8(&s_hex).unwrap_or("#000000"),
                            brightness: (brightness as f32) / 100.0,
                        },
                    );
                    write_http_json_response(resp_buf, 200, "OK", json, None, None, keep_alive);
                }
                _ => write_http_json_response(
                    resp_buf,
                    503,
                    "Service Unavailable",
                    ERR_ENGINE_UNAVAILABLE_JSON,
                    None,
                    None,
                    keep_alive,
                ),
            }
        }
        "/mode" if is_post => {
            let mode = match parse_mode_request(body) {
                Ok(m) => m,
                Err(msg) => {
                    write_error_response(resp_buf, json_buf, 400, "Bad Request", &msg, keep_alive);
                    return;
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
                write_http_json_response(
                    resp_buf,
                    503,
                    "Service Unavailable",
                    ERR_ENGINE_UNAVAILABLE_JSON,
                    None,
                    None,
                    keep_alive,
                );
                return;
            }
            match recv_engine_reply(&reply_rx, stop, ENGINE_REPLY_TIMEOUT) {
                Some(IpcCommandReply::ModeApplied {
                    mode,
                    active_preset,
                }) => {
                    let json = serialize_into_json_buf(
                        json_buf,
                        &ModeAppliedBody {
                            ok: true,
                            mode,
                            active_preset: &active_preset,
                        },
                    );
                    write_http_json_response(resp_buf, 200, "OK", json, None, None, keep_alive);
                }
                _ => write_http_json_response(
                    resp_buf,
                    503,
                    "Service Unavailable",
                    ERR_ENGINE_UNAVAILABLE_JSON,
                    None,
                    None,
                    keep_alive,
                ),
            }
        }
        "/status" => write_http_json_response(
            resp_buf,
            405,
            "Method Not Allowed",
            ERR_METHOD_GET_JSON,
            Some("GET"),
            None,
            keep_alive,
        ),
        "/preset" | "/palette" | "/mode" => write_http_json_response(
            resp_buf,
            405,
            "Method Not Allowed",
            ERR_METHOD_POST_JSON,
            Some("POST"),
            None,
            keep_alive,
        ),
        _ => {
            let err_msg = format!("Unknown endpoint \"{path}\"");
            write_error_response(resp_buf, json_buf, 404, "Not Found", &err_msg, keep_alive);
        }
    }
}

pub fn format_http_json_response(
    status_code: u16,
    reason: &str,
    body_json: &str,
    allow_header: Option<&str>,
) -> Vec<u8> {
    let mut out = Vec::with_capacity(140 + body_json.len());
    write_http_json_response(
        &mut out,
        status_code,
        reason,
        body_json,
        allow_header,
        None,
        false,
    );
    out
}

fn write_http_json_response(
    out: &mut Vec<u8>,
    status_code: u16,
    reason: &str,
    body_json: &str,
    allow_header: Option<&str>,
    extra_header: Option<&str>,
    keep_alive: bool,
) {
    out.clear();
    let conn_hdr = if keep_alive {
        "Connection: keep-alive\r\nKeep-Alive: timeout=15, max=100\r\n"
    } else {
        "Connection: close\r\n"
    };
    let _ = write!(
        out,
        "HTTP/1.1 {status_code} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n{conn_hdr}",
        body_json.len()
    );
    if let Some(allow) = allow_header {
        out.extend_from_slice(b"Allow: ");
        out.extend_from_slice(allow.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    if let Some(extra) = extra_header {
        out.extend_from_slice(extra.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(body_json.as_bytes());
}

fn normalize_path_slice(target: &str) -> &str {
    let without_query = target.split('?').next().unwrap_or(target);
    let trimmed = without_query.trim_end_matches('/');
    if trimmed.is_empty() { "/" } else { trimmed }
}

fn find_header_end_from(buf: &[u8], start: usize) -> Option<(usize, usize)> {
    let from = start.saturating_sub(3);
    for i in from..buf.len() {
        if i + 4 <= buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if i + 2 <= buf.len() && &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
    }
    None
}

/// Parses a complete HTTP/1.1 request from any `Read` source (used by unit tests).
pub fn parse_http_request<R: Read>(reader: &mut R) -> Result<HttpRequest, HttpParseError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let mut scan_from = 0usize;

    let (head_end, body_start) = loop {
        if let Some(pos) = find_header_end_from(&buf, scan_from) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HttpParseError::HeadersTooLarge);
        }
        scan_from = buf.len();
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
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if matches!(
                key.as_str(),
                "host" | "content-length" | "transfer-encoding"
            ) && headers.contains_key(&key)
            {
                return Err(HttpParseError::Malformed(format!(
                    "Duplicate {} header",
                    k.trim()
                )));
            }
            if key == "transfer-encoding" && !val.eq_ignore_ascii_case("chunked") {
                return Err(HttpParseError::Malformed(format!(
                    "Unsupported Transfer-Encoding \"{val}\""
                )));
            }
            headers.insert(key, val.to_string());
        }
    }
    if headers.contains_key("transfer-encoding") && headers.contains_key("content-length") {
        return Err(HttpParseError::Malformed(
            "Conflicting Transfer-Encoding and Content-Length headers".to_string(),
        ));
    }

    Ok((method, normalize_path_slice(target).to_string(), headers))
}

fn read_http_body<R: Read>(
    reader: &mut R,
    headers: &HashMap<String, String>,
    leftover: &[u8],
) -> Result<Vec<u8>, HttpParseError> {
    if let Some(te) = headers.get("transfer-encoding") {
        if !te.trim().eq_ignore_ascii_case("chunked") {
            return Err(HttpParseError::Malformed(format!(
                "Unsupported Transfer-Encoding \"{te}\""
            )));
        }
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

fn remaining_read_timeout(deadline: Instant, now: Instant) -> Option<Duration> {
    let rem = deadline.checked_duration_since(now)?;
    if rem.is_zero() {
        None
    } else {
        Some(rem.min(KEEP_ALIVE_POLL_SLICE))
    }
}

fn read_fixed_body_bounded(
    stream: &mut TcpStream,
    dst: &mut [u8],
    deadline: Instant,
    stop: &AtomicBool,
) -> Result<(), HttpParseError> {
    let mut filled = 0usize;
    while filled < dst.len() {
        if stop.load(Ordering::Acquire) {
            return Err(HttpParseError::Empty);
        }
        let Some(timeout) = remaining_read_timeout(deadline, Instant::now()) else {
            return Err(HttpParseError::Io("Request read deadline exceeded".to_string()));
        };
        let _ = stream.set_read_timeout(Some(timeout));
        match stream.read(&mut dst[filled..]) {
            Ok(0) => {
                return Err(HttpParseError::Malformed(
                    "Unexpected EOF while reading request body".to_string(),
                ));
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                    return Err(HttpParseError::Io("Request read deadline exceeded".to_string()));
                }
            }
            Err(e) => return Err(HttpParseError::Io(e.to_string())),
        }
    }
    Ok(())
}

fn read_chunked_body_bounded(
    stream: &mut TcpStream,
    leftover: &[u8],
    deadline: Option<Instant>,
    stop: Option<&AtomicBool>,
) -> Result<Vec<u8>, HttpParseError> {
    let mut raw = leftover.to_vec();
    let mut decoded = Vec::new();
    let mut cursor = 0usize;
    let mut tmp = [0u8; 1024];

    let read_next = |s: &mut TcpStream, buf: &mut [u8]| -> Result<usize, HttpParseError> {
        loop {
            if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                return Err(HttpParseError::Empty);
            }
            if let Some(dl) = deadline {
                let Some(timeout) = remaining_read_timeout(dl, Instant::now()) else {
                    return Err(HttpParseError::Io("Request read deadline exceeded".to_string()));
                };
                let _ = s.set_read_timeout(Some(timeout));
            }
            match s.read(buf) {
                Ok(n) => return Ok(n),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e)
                    if deadline.is_some()
                        && matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
                {
                    if stop.is_some_and(|flag| flag.load(Ordering::Acquire))
                        || deadline.is_some_and(|dl| Instant::now() >= dl)
                    {
                        return Err(HttpParseError::Io(
                            "Request read deadline exceeded".to_string(),
                        ));
                    }
                }
                Err(e) => return Err(HttpParseError::Io(e.to_string())),
            }
        }
    };

    loop {
        // Ensure we have a complete chunk-size line ending in '\n'
        let line_end = loop {
            if let Some(rel) = raw[cursor..].iter().position(|&b| b == b'\n') {
                break cursor + rel;
            }
            if raw.len() > MAX_BODY_BYTES * 2 {
                return Err(HttpParseError::PayloadTooLarge);
            }
            let n = read_next(stream, &mut tmp)?;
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
            let n = read_next(stream, &mut tmp)?;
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

    #[test]
    fn reuses_single_tcp_connection_with_keep_alive_and_shuts_down_promptly() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let (cmd_tx, _cmd_rx) = mpsc::channel();

        let ipc = IpcServerHandle::spawn_on("127.0.0.1:0".parse().unwrap(), cmd_tx, watch_rx)
            .expect("spawn IPC server");
        let addr = ipc.local_addr();
        let port = addr.port();

        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

        let req = format!(
            "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: keep-alive\r\n\r\n"
        );
        for _ in 0..3 {
            stream.write_all(req.as_bytes()).expect("write");
            let mut buf = Vec::new();
            let mut chunk = [0u8; 512];
            let (head_end, body_start) = loop {
                if let Some(pos) = find_header_end_from(&buf, 0) {
                    break pos;
                }
                let n = stream.read(&mut chunk).expect("read headers");
                assert!(n > 0, "keep-alive socket closed unexpectedly");
                buf.extend_from_slice(&chunk[..n]);
            };
            let head = std::str::from_utf8(&buf[..head_end]).unwrap();
            assert!(head.starts_with("HTTP/1.1 200 OK"), "head: {head}");
            assert!(head.to_ascii_lowercase().contains("connection: keep-alive"));
            let cl: usize = head
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())
                        .flatten()
                })
                .expect("Content-Length");
            while buf.len() < body_start + cl {
                let n = stream.read(&mut chunk).expect("read body");
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
            }
            let parsed: IpcStatusResponse =
                serde_json::from_slice(&buf[body_start..body_start + cl]).expect("valid JSON");
            assert!(parsed.ok);
        }

        // Verify shutdown completes rapidly even while a keep-alive client is still connected.
        let t0 = Instant::now();
        drop(ipc);
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "shutdown stalled on idle keep-alive socket: {:?}",
            t0.elapsed()
        );
        drop(stream);
    }

    #[test]
    fn idle_keep_alive_clients_do_not_starve_subsequent_connections() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let (cmd_tx, _cmd_rx) = mpsc::channel();

        let ipc = IpcServerHandle::spawn_on("127.0.0.1:0".parse().unwrap(), cmd_tx, watch_rx)
            .expect("spawn IPC server");
        let addr = ipc.local_addr();
        let port = addr.port();

        let ka_req = format!(
            "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: keep-alive\r\n\r\n"
        );
        let mut held_clients = Vec::new();
        for _ in 0..MAX_WORKER_THREADS {
            let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(ka_req.as_bytes()).expect("write ka");
            let mut buf = [0u8; 2048];
            let n = s.read(&mut buf).expect("read ka response");
            assert!(
                std::str::from_utf8(&buf[..n])
                    .unwrap_or("")
                    .starts_with("HTTP/1.1 200 OK")
            );
            held_clients.push(s);
        }

        // With MAX_WORKER_THREADS keep-alive sockets held open, additional requests must complete
        // promptly instead of stalling behind the 15s keep-alive idle timeout.
        let t0 = Instant::now();
        for idx in 0..4 {
            let mut extra =
                TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect extra");
            extra
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let req = format!(
                "GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
            );
            extra.write_all(req.as_bytes()).expect("write extra");
            let mut resp = String::new();
            extra
                .read_to_string(&mut resp)
                .unwrap_or_else(|e| panic!("extra request {idx} stalled/failed: {e}"));
            assert!(
                resp.starts_with("HTTP/1.1 200 OK"),
                "extra request {idx} unexpected response: {resp}"
            );
        }
        assert!(
            t0.elapsed() < Duration::from_secs(3),
            "queued IPC requests took too long while keep-alive clients were idle: {:?}",
            t0.elapsed()
        );

        drop(held_clients);
        drop(ipc);
    }

    #[test]
    fn expect_continue_is_rejected_before_100_continue_on_bad_auth_or_host() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let mut ipc = IpcServerHandle::spawn_on_with_token(
            "127.0.0.1:0".parse().unwrap(),
            cmd_tx,
            watch_rx,
            Some("secret-token".to_string()),
        )
        .expect("start ipc");
        let addr = ipc.local_addr();
        let port = addr.port();

        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let req = format!(
            "POST /preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nExpect: 100-continue\r\nContent-Length: 15\r\n\r\n"
        );
        s.write_all(req.as_bytes()).expect("write req");
        let mut resp = String::new();
        s.read_to_string(&mut resp).expect("read resp");
        assert!(resp.starts_with("HTTP/1.1 401 Unauthorized"), "resp: {resp}");
        assert!(!resp.contains("100 Continue"), "resp: {resp}");

        ipc.shutdown();
    }

    #[test]
    fn slow_drip_body_hits_deadline_and_shutdown_completes_promptly() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let mut ipc =
            IpcServerHandle::spawn_on("127.0.0.1:0".parse().unwrap(), cmd_tx, watch_rx)
                .expect("start ipc");
        let addr = ipc.local_addr();
        let port = addr.port();

        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
        let head = format!(
            "POST /preset HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 20\r\n\r\n{{"
        );
        s.write_all(head.as_bytes()).expect("write partial body");
        let t0 = Instant::now();
        ipc.shutdown();
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "shutdown stalled on incomplete request body: {:?}",
            t0.elapsed()
        );
    }

    #[test]
    fn remaining_read_timeout_rejects_zero_and_caps_slice() {
        let now = Instant::now();
        assert_eq!(remaining_read_timeout(now, now), None);
        assert_eq!(remaining_read_timeout(now, now + Duration::from_millis(1)), None);
        assert_eq!(
            remaining_read_timeout(now + Duration::from_millis(50), now),
            Some(Duration::from_millis(50))
        );
        assert_eq!(
            remaining_read_timeout(now + KEEP_ALIVE_POLL_SLICE + Duration::from_secs(1), now),
            Some(KEEP_ALIVE_POLL_SLICE)
        );
    }

    #[test]
    fn shutdown_aborts_pending_engine_reply_wait_within_200ms_instead_of_2s_deadlock() {
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (cmd_tx, _cmd_rx_unanswered) = mpsc::channel();
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let mut ipc =
            IpcServerHandle::spawn_on("127.0.0.1:0".parse().unwrap(), cmd_tx, watch_rx)
                .expect("start ipc");
        let addr = ipc.local_addr();
        let port = addr.port();

        let client = thread::spawn(move || {
            let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let body = r#"{"mode":"gaming"}"#;
            let req = format!(
                "POST /mode HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).expect("write");
            let mut resp = String::new();
            let _ = s.read_to_string(&mut resp);
            resp
        });

        // Give the worker thread a moment to enqueue EngineCommand::IpcSetMode and enter reply wait.
        thread::sleep(Duration::from_millis(35));
        let t0 = Instant::now();
        ipc.shutdown();
        let elapsed = t0.elapsed();
        assert!(
            elapsed < Duration::from_millis(400),
            "ipc.shutdown() stalled for {elapsed:?} waiting on ENGINE_REPLY_TIMEOUT"
        );
        let resp = client.join().expect("client finished");
        assert!(resp.starts_with("HTTP/1.1 503"), "resp: {resp}");
    }

    #[test]
    fn rejects_smuggled_duplicate_headers_and_handles_bom_and_non_notfound_token_reads() {
        // 1) Duplicate Host, duplicate Content-Length, simultaneous TE + CL, and non-chunked TE -> 400.
        let cfg = AppConfig::default();
        let snap = crate::engine::build_initial_snapshot_for_test(&cfg);
        let (cmd_tx, _cmd_rx) = mpsc::channel();
        let (_watch_tx, watch_rx) = watch::channel(snap);
        let mut ipc =
            IpcServerHandle::spawn_on("127.0.0.1:0".parse().unwrap(), cmd_tx, watch_rx)
                .expect("start ipc");
        let addr = ipc.local_addr();
        let port = addr.port();

        let bad_requests = [
            format!("GET /status HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nHost: evil.example\r\n\r\n"),
            format!(
                "POST /mode HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
            format!(
                "POST /mode HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n0\r\n\r\n"
            ),
            format!(
                "POST /mode HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n"
            ),
        ];

        for raw_req in &bad_requests {
            assert!(
                matches!(
                    parse_http_request(&mut Cursor::new(raw_req.as_bytes())),
                    Err(HttpParseError::Malformed(_))
                ),
                "parse_http_request must reject: {raw_req}"
            );
            let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).expect("connect");
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            s.write_all(raw_req.as_bytes()).expect("write");
            let mut resp = String::new();
            s.read_to_string(&mut resp).expect("read");
            assert!(
                resp.starts_with("HTTP/1.1 400 Bad Request") && resp.contains("Connection: close"),
                "live IPC must reject with 400 + Connection: close, got: {resp}"
            );
        }
        ipc.shutdown();

        // 2) UTF-8 BOM in ipc.token is stripped cleanly without overwriting the token.
        let dir = std::env::temp_dir().join(format!(
            "airglow_ipc_bom_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let expected_tok = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
        fs::write(
            dir.join(IPC_TOKEN_FILENAME),
            format!("\u{FEFF}{expected_tok}\r\n"),
        )
        .unwrap();
        let loaded = load_or_create_ipc_token(&dir).expect("BOM token loads");
        assert_eq!(loaded, expected_tok);

        // 3) Non-NotFound read error (e.g. ipc.token is a directory / locked) returns Err instead of clobbering.
        let _ = fs::remove_file(dir.join(IPC_TOKEN_FILENAME));
        fs::create_dir_all(dir.join(IPC_TOKEN_FILENAME)).unwrap();
        assert!(load_or_create_ipc_token(&dir).is_err());
        assert!(dir.join(IPC_TOKEN_FILENAME).is_dir());
        let _ = fs::remove_dir_all(&dir);
    }
}
