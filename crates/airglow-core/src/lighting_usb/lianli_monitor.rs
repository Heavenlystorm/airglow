//! Explicit cached RPM snapshot from an already running personal Lian Li Linux daemon.
//! See docs/USB_LIANLI_MONITOR.md for the pinned contract and its limits.
//! No USB, config, system-service, discovery, or cooling-control requests.
use super::{Pair, Reading, Result};
use serde::de::{DeserializeOwned, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const VISION: Pair = (0x0416, 0x7395);
const UNAVAILABLE: &str = "A verified personal Lian Li Linux 1.4.1 session is required.";
const CHANGED: &str = "The Lian Li controller or session changed. Rescan and try again.";
const NO_SAMPLE: &str =
    "No recent, consistent Lian Li RPM sample. Try again after the next update.";
const FRAME_LIMIT: usize = 128 * 1024;
const MAX_AGE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Query {
    Info,
    Devices,
    Telemetry,
}

impl Query {
    // All three requests serialize cached state. No caller-controlled fields.
    fn request(self) -> &'static [u8] {
        match self {
            Self::Info => b"{\"method\":\"GetDaemonInfo\"}\n",
            Self::Devices => b"{\"method\":\"ListDevices\"}\n",
            Self::Telemetry => b"{\"method\":\"GetTelemetry\"}\n",
        }
    }
}

fn frame(
    end: Instant,
    mut receive: impl FnMut(&mut [u8], Duration) -> Result<usize>,
) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        let left = end
            .checked_duration_since(Instant::now())
            .ok_or(UNAVAILABLE)?;
        let n = receive(&mut chunk, left)?;
        if n == 0 || n > chunk.len() || bytes.len() + n > FRAME_LIMIT || Instant::now() >= end {
            return Err(UNAVAILABLE);
        }
        let data = &chunk[..n];
        if let Some(i) = data.iter().position(|&b| b == b'\n') {
            if i + 1 != n {
                return Err(UNAVAILABLE);
            }
            bytes.extend_from_slice(&data[..i]);
            return Ok(bytes);
        }
        bytes.extend_from_slice(data);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply<T> {
    status: String,
    data: T,
}

#[derive(Deserialize, PartialEq)]
struct Lock {
    device: String,
    inode: String,
}

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Info {
    version: String,
    mode: String,
    protocol_version: u32,
    pid: u32,
    instance_id: String,
    ownership_lock: Lock,
    config_path: serde::de::IgnoredAny,
    capabilities: Vec<String>,
    service_invocation: Option<String>,
    service_operation_lock: Option<Lock>,
}

#[derive(PartialEq, Copy, Clone)]
struct Owner {
    pid: u32,
    device: u64,
    inode: u64,
}

impl Info {
    fn started(&self, owner: Owner) -> Result<u128> {
        if self.version != "1.4.1"
            || self.mode != "user"
            || self.protocol_version != 1
            || self.pid != owner.pid
            || owner.pid <= 1
            || !["service_write_gate", "ownership_lock"]
                .iter()
                .all(|required| self.capabilities.iter().any(|name| name == required))
            || self.ownership_lock.device != owner.device.to_string()
            || self.ownership_lock.inode != owner.inode.to_string()
        {
            return Err(UNAVAILABLE);
        }
        let prefix = format!("{:x}-", owner.pid);
        self.instance_id
            .strip_prefix(&prefix)
            .and_then(|time| u128::from_str_radix(time, 16).ok())
            .filter(|&nanos| nanos > 0)
            .ok_or(UNAVAILABLE)
    }
}

#[derive(Deserialize)]
struct Device {
    vid: u16,
    pid: u16,
    family: String,
    device_id: String,
    topology_key: Option<String>,
    has_fan: bool,
    has_pump: bool,
    has_pump_control: bool,
    fan_count: Option<u8>,
    per_fan_control: Option<bool>,
    is_unbound_wireless: bool,
    wireless_bind_status: Option<String>,
    wireless_group_mac: Option<String>,
}

fn topology(pair: Pair, port: &str) -> Result<String> {
    let valid = |s: &str| s.parse::<u8>().is_ok_and(|v| v != 0 && v.to_string() == s);
    let (bus, path) = port.split_once('-').ok_or(CHANGED)?;
    if pair != VISION
        || port.len() > 31
        || !valid(bus)
        || path.split('.').count() > 7
        || !path.split('.').all(valid)
    {
        return Err(CHANGED);
    }
    Ok(format!("0416:7395:{port}"))
}

fn match_device(devices: Vec<Device>, key: &str, id: &str) -> Result<()> {
    // The daemon can also list an unopened LCD-only USB cache entry. Only
    // accept a single live wired fan/pump endpoint at the caller's USB port.
    let mut rows = devices.iter().filter(|d| {
        (d.vid, d.pid) == VISION || d.device_id == id || d.topology_key.as_deref() == Some(key)
    });
    let d = rows.next().ok_or(CHANGED)?;
    if rows.next().is_some()
        || (d.vid, d.pid) != VISION
        || d.family != "Galahad2Lcd"
        || d.device_id != id
        || d.topology_key.as_deref() != Some(key)
        || !d.has_fan
        || !d.has_pump
        || !d.has_pump_control
        || d.fan_count != Some(1)
        || d.per_fan_control != Some(true)
        || d.is_unbound_wireless
        || d.wireless_bind_status.is_some()
        || d.wireless_group_mac.is_some()
    {
        return Err(CHANGED);
    }
    Ok(())
}

// Deserializing directly to a map would silently replace a duplicate device ID.
fn unique<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, T>, D::Error> {
    struct Entries<T>(std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> Visitor<'de> for Entries<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("one value per controller")
        }
        fn visit_map<A: MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut rows = BTreeMap::new();
            while let Some((id, v)) = map.next_entry()? {
                if rows.len() >= 128 || rows.insert(id, v).is_some() {
                    return Err(serde::de::Error::custom("ambiguous device map"));
                }
            }
            Ok(rows)
        }
    }
    d.deserialize_map(Entries(std::marker::PhantomData))
}

#[derive(Deserialize)]
struct Telemetry {
    #[serde(deserialize_with = "unique")]
    fan_rpms: BTreeMap<String, Vec<u16>>,
    #[serde(deserialize_with = "unique")]
    pump_rpms: BTreeMap<String, u16>,
    #[serde(deserialize_with = "unique")]
    coolant_temps: BTreeMap<String, f32>,
}

#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    inode: u64,
    modified: SystemTime,
    value: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct Samples {
    coolant: Stamp,
    pump: Stamp,
}

fn decode(
    data: Telemetry,
    id: &str,
    samples: Samples,
    started: u128,
    now: SystemTime,
) -> Result<Vec<Reading>> {
    let Samples { coolant, pump } = samples;
    // Publication can race a controller replacement. A second Vision in
    // any RPM or temperature map contradicts the unique device list.
    if data
        .fan_rpms
        .keys()
        .chain(data.pump_rpms.keys())
        .chain(data.coolant_temps.keys())
        .any(|key| key.starts_with("hid:0416:7395:") && key != id)
    {
        return Err(CHANGED);
    }
    // The pump file is timestamped at publication, even for an old pump
    // value. Only coolant carries the observation time of the same HID
    // handshake. The daemon does not export its temperature-valid bit.
    let observed = coolant
        .modified
        .duration_since(UNIX_EPOCH)
        .map_err(|_| NO_SAMPLE)?;
    let age = now
        .duration_since(coolant.modified)
        .map_err(|_| NO_SAMPLE)?;
    if observed.as_nanos() < started
        || age >= MAX_AGE
        || pump.modified < coolant.modified
        || pump.modified > now
        || !(2.0..=90.0).contains(&coolant.value)
        || data.coolant_temps.get(id) != Some(&coolant.value)
    {
        return Err(NO_SAMPLE);
    }
    let Some([fan, rpm]) = data.fan_rpms.get(id).map(Vec::as_slice) else {
        return Err(NO_SAMPLE);
    };
    if data.pump_rpms.get(id) != Some(rpm)
        || pump.value != f32::from(*rpm)
        || !(100..=6000).contains(rpm)
        || *fan > 10000
    {
        return Err(NO_SAMPLE);
    }
    let mut out = vec![Reading {
        label: "Cached pump",
        value: f32::from(*rpm),
        unit: "rpm",
    }];
    // An unplugged radiator fan or missing reading can be encoded as zero.
    if *fan != 0 {
        out.push(Reading {
            label: "Cached radiator fan",
            value: f32::from(*fan),
            unit: "rpm",
        });
    }
    Ok(out)
}

trait Session {
    fn exchange(&mut self, query: Query) -> Result<Vec<u8>>;
    fn owner(&self) -> Result<Owner>;
    fn samples(&self, id: &str) -> Result<Samples>;
    fn ask<T: DeserializeOwned>(&mut self, q: Query) -> Result<T> {
        let raw = self.exchange(q)?;
        let reply: Reply<T> = serde_json::from_slice(&raw).map_err(|_| UNAVAILABLE)?;
        if reply.status != "ok" {
            return Err(UNAVAILABLE);
        }
        Ok(reply.data)
    }
}

fn snapshot(session: &mut impl Session, key: &str) -> Result<Vec<Reading>> {
    let id = format!("hid:{key}");
    let owner = session.owner()?;
    let info: Info = session.ask(Query::Info)?;
    let started = info.started(owner)?;
    match_device(session.ask(Query::Devices)?, key, &id)?;
    let before = session.samples(&id)?;
    let data: Telemetry = session.ask(Query::Telemetry)?;
    match_device(session.ask(Query::Devices)?, key, &id)?;
    if session.ask::<Info>(Query::Info)? != info || session.owner()? != owner {
        return Err(CHANGED);
    }
    if session.samples(&id)? != before {
        return Err(NO_SAMPLE);
    }
    decode(data, &id, before, started, SystemTime::now())
}

fn owns_lock(table: &str, pid: u32, major: u32, minor: u32, inode: u64) -> bool {
    let mut held = false;
    for line in table.lines() {
        let fields: Vec<_> = line.split_ascii_whitespace().collect();
        if fields.get(1) == Some(&"->") {
            continue;
        }
        let [_, kind, policy, mode, owner, identity, start, end] = fields.as_slice() else {
            return false;
        };
        let mut parts = identity.split(':');
        let Some(maj) = parts.next().and_then(|m| u32::from_str_radix(m, 16).ok()) else {
            return false;
        };
        let Some(min) = parts.next().and_then(|m| u32::from_str_radix(m, 16).ok()) else {
            return false;
        };
        let Some(ino) = parts.next().and_then(|m| m.parse::<u64>().ok()) else {
            return false;
        };
        if parts.next().is_some() {
            return false;
        }
        if (major, minor, inode) != (maj, min, ino) {
            continue;
        }
        if held
            || *kind != "FLOCK"
            || *policy != "ADVISORY"
            || *mode != "WRITE"
            || owner.parse::<u32>() != Ok(pid)
            || *start != "0"
            || *end != "EOF"
        {
            return false;
        }
        held = true;
    }
    held
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use std::fs::{self, File, Metadata, OpenOptions};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};

    type Identity = (u64, u64);
    fn identity(m: &Metadata) -> Identity {
        (m.dev(), m.ino())
    }

    fn metadata(path: impl AsRef<Path>) -> Result<Metadata> {
        fs::symlink_metadata(path).map_err(|_| UNAVAILABLE)
    }

    fn endpoint(dir: &Path, uid: u32) -> Result<(Identity, Identity)> {
        let runtime = metadata(dir)?;
        let socket = metadata(dir.join("lianli-daemon.sock"))?;
        // Upstream sets the socket itself to 0666. Only its private
        // directory makes this a per-user endpoint.
        if !runtime.is_dir()
            || runtime.uid() != uid
            || runtime.mode() & 0o777 != 0o700
            || !socket.file_type().is_socket()
            || socket.uid() != uid
            || socket.nlink() != 1
            || socket.dev() != runtime.dev()
        {
            return Err(UNAVAILABLE);
        }
        Ok((identity(&runtime), identity(&socket)))
    }

    fn local_stream(path: &Path) -> Result<UnixStream> {
        let name = path.as_os_str().as_encoded_bytes();
        // SAFETY: zero is a valid initial family and a NUL-filled sun_path.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if name.len() >= addr.sun_path.len() {
            return Err(UNAVAILABLE);
        }
        addr.sun_family = libc::AF_UNIX as _;
        for (byte, field) in name.iter().zip(&mut addr.sun_path) {
            *field = *byte as _;
        }
        // SAFETY: AF_UNIX stream takes no pointer arguments. Use NONBLOCK
        // from creation, so a full accept queue cannot stall connect().
        let fd = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        };
        if fd < 0 {
            return Err(UNAVAILABLE);
        }
        // SAFETY: socket returned a new FD with no other owner.
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        let len = std::mem::offset_of!(libc::sockaddr_un, sun_path) + name.len() + 1;
        // SAFETY: addr remains alive, including the terminating NUL. Any
        // error (including EAGAIN) fails without retrying another address.
        if unsafe { libc::connect(fd, std::ptr::from_ref(&addr).cast(), len as _) } != 0 {
            return Err(UNAVAILABLE);
        }
        Ok(stream)
    }

    fn peer_pid(stream: &UnixStream, uid: u32) -> Result<u32> {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut size = size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: stream owns the FD. Both pointers refer to writable
        // storage of the size passed to SO_PEERCRED.
        let code = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                std::ptr::from_mut(&mut cred).cast(),
                &mut size,
            )
        };
        if code != 0
            || size as usize != size_of::<libc::ucred>()
            || cred.pid <= 1
            || cred.uid != uid
        {
            return Err(UNAVAILABLE);
        }
        Ok(cred.pid as u32)
    }

    pub(super) struct Local {
        stream: UnixStream,
        uid: u32,
        dir: PathBuf,
        original: (Identity, Identity),
        end: Instant,
    }

    impl Local {
        pub(super) fn connect() -> Result<Self> {
            let end = Instant::now() + Duration::from_millis(750);
            // SAFETY: UID getters have no arguments or preconditions.
            let (uid, effective) = unsafe { (libc::getuid(), libc::geteuid()) };
            if uid == 0 || effective != uid {
                return Err(UNAVAILABLE);
            }
            let dir = PathBuf::from(format!("/run/user/{uid}"));
            let original = endpoint(&dir, uid)?;
            let stream = local_stream(&dir.join("lianli-daemon.sock"))?;
            Ok(Self {
                stream,
                uid,
                dir,
                original,
                end,
            })
        }

        fn read_stamp(&self, kind: &str, id: &str) -> Result<Stamp> {
            let file = self
                .dir
                .join(format!("lianli-{kind}-{}", id.replace(':', "-")));
            // Pin and verify the inode before opening it for input. A
            // symlink, FIFO or device node must never be opened for reading.
            let handle = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC)
                .open(file)
                .map_err(|_| NO_SAMPLE)?;
            let m = handle.metadata().map_err(|_| NO_SAMPLE)?;
            let ((runtime_dev, _), _) = self.original;
            if !m.is_file()
                || m.uid() != self.uid
                || m.mode() & 0o077 != 0
                || m.nlink() != 1
                || m.dev() != runtime_dev
                || !(1..=64).contains(&m.len())
            {
                return Err(NO_SAMPLE);
            }
            let mut s = String::new();
            File::open(format!("/proc/self/fd/{}", handle.as_raw_fd()))
                .map_err(|_| NO_SAMPLE)?
                .take(65)
                .read_to_string(&mut s)
                .map_err(|_| NO_SAMPLE)?;
            if s.len() as u64 != m.len() {
                return Err(NO_SAMPLE);
            }
            Ok(Stamp {
                inode: m.ino(),
                modified: m.modified().map_err(|_| NO_SAMPLE)?,
                value: s.parse().map_err(|_| NO_SAMPLE)?,
            })
        }
    }

    impl Session for Local {
        fn owner(&self) -> Result<Owner> {
            if endpoint(&self.dir, self.uid)? != self.original {
                return Err(CHANGED);
            }
            let pid = peer_pid(&self.stream, self.uid)?;
            let executable = metadata("/usr/bin/lianli-daemon")?;
            let running = fs::metadata(format!("/proc/{pid}/exe")).map_err(|_| UNAVAILABLE)?;
            let lock = metadata("/run/lianli-daemon.lock")?;
            if !executable.is_file()
                || executable.uid() != 0
                || executable.mode() & 0o022 != 0
                || identity(&running) != identity(&executable)
                || !lock.is_file()
                || lock.uid() != 0
                || lock.nlink() != 1
            {
                return Err(UNAVAILABLE);
            }
            // Verify the live kernel lock. Its world-writable PID text
            // alone cannot establish that this peer owns the controllers.
            let mut table = String::new();
            File::open("/proc/locks")
                .map_err(|_| UNAVAILABLE)?
                .take(65537)
                .read_to_string(&mut table)
                .map_err(|_| UNAVAILABLE)?;
            if table.len() > 65536
                || !owns_lock(
                    &table,
                    pid,
                    libc::major(lock.dev()),
                    libc::minor(lock.dev()),
                    lock.ino(),
                )
            {
                return Err(UNAVAILABLE);
            }
            Ok(Owner {
                pid,
                device: lock.dev(),
                inode: lock.ino(),
            })
        }

        fn exchange(&mut self, query: Query) -> Result<Vec<u8>> {
            let request = query.request();
            if Instant::now() >= self.end || self.stream.write(request).ok() != Some(request.len())
            {
                return Err(UNAVAILABLE);
            }
            frame(self.end, |buffer, left| {
                let mut fd = libc::pollfd {
                    fd: self.stream.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd, a nonnegative timeout bounded
                // by one overall deadline shared across all five requests.
                let ready = unsafe { libc::poll(&mut fd, 1, left.as_millis().max(1) as i32) };
                if ready != 1 || fd.revents != libc::POLLIN {
                    return Err(UNAVAILABLE);
                }
                self.stream.read(buffer).map_err(|_| UNAVAILABLE)
            })
        }

        fn samples(&self, id: &str) -> Result<Samples> {
            let samples = Samples {
                coolant: self.read_stamp("coolant", id)?,
                pump: self.read_stamp("pump", id)?,
            };
            if Instant::now() >= self.end {
                return Err(UNAVAILABLE);
            }
            Ok(samples)
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn readings(pair: Pair, port: &str) -> Result<Vec<Reading>> {
    let key = topology(pair, port)?;
    if cfg!(test)
        || std::env::var_os("AIRGLOW_NO_HARDWARE").is_some_and(|s| !s.is_empty() && s != "0")
    {
        return Err(UNAVAILABLE);
    }
    let mut session = system::Local::connect()?;
    snapshot(&mut session, &key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::collections::VecDeque;
    use std::io::Read;

    const KEY: &str = "0416:7395:1-2.3";
    const ID: &str = "hid:0416:7395:1-2.3";

    struct Fake {
        owner: Owner,
        samples: Samples,
        replies: VecDeque<(Query, Value)>,
        replace_owner: bool,
        replace_file: bool,
    }

    impl Fake {
        fn new() -> Self {
            let when = SystemTime::now() - Duration::from_secs(1);
            let owner = Owner {
                pid: 234,
                device: 47,
                inode: 773,
            };
            let info = json!({
                "version":"1.4.1", "protocol_version":1, "mode":"user", "pid":234,
                "instance_id":"ea-a0", "ownership_lock":{"device":"47","inode":"773"},
                "capabilities":["service_write_gate", "ownership_lock"], "config_path":"/private/config",
                "service_invocation":null, "service_operation_lock":null
            });
            let devices = json!([{
                "vid":VISION.0, "pid":VISION.1, "family":"Galahad2Lcd",
                "device_id":ID, "topology_key":KEY, "name":"private", "serial":"private",
                "has_fan":true, "has_pump":true, "has_pump_control":true,
                "is_unbound_wireless":false,"fan_count":1,"per_fan_control":true
            }]);
            let telemetry = json!({
                "fan_rpms":{(ID):[940,1290]}, "pump_rpms":{(ID):1290},
                "coolant_temps":{(ID):34.9}, "streaming_active":true
            });
            let replies = VecDeque::from([
                (Query::Info, info.clone()),
                (Query::Devices, devices.clone()),
                (Query::Telemetry, telemetry),
                (Query::Devices, devices),
                (Query::Info, info),
            ]);
            Self {
                owner,
                replies,
                replace_file: false,
                replace_owner: false,
                samples: Samples {
                    coolant: Stamp {
                        inode: 23,
                        modified: when,
                        value: 34.9,
                    },
                    pump: Stamp {
                        inode: 24,
                        modified: when,
                        value: 1290.0,
                    },
                },
            }
        }
    }

    impl Session for Fake {
        fn exchange(&mut self, q: Query) -> Result<Vec<u8>> {
            let (expected, data) = self.replies.pop_front().unwrap();
            assert_eq!(q, expected);
            Ok(serde_json::to_vec(&json!({"status":"ok","data":data})).unwrap())
        }
        fn owner(&self) -> Result<Owner> {
            let mut owner = self.owner;
            if self.replies.is_empty() && self.replace_owner {
                owner.inode += 1;
            }
            Ok(owner)
        }
        fn samples(&self, id: &str) -> Result<Samples> {
            assert_eq!(id, ID);
            let mut samples = self.samples;
            if self.replies.is_empty() && self.replace_file {
                samples.coolant.inode += 1;
            }
            Ok(samples)
        }
    }

    #[test]
    fn only_a_wired_vision_on_the_selected_local_port() {
        assert_eq!(topology(VISION, "1-2.3").unwrap(), KEY);
        for bad in [
            "",
            "1-0",
            "0-1",
            "1-2.",
            "01-2",
            "1-+2",
            "2-4.1/..",
            "3-6:port0",
            "1-256",
            "1-1.2.3.4.5.6.7.8",
        ] {
            assert!(topology(VISION, bad).is_err());
        }
        for pair in [
            (0x0416, 0x7372),
            (0x0416, 0x7391),
            (0x04fc, 0x7393),
            (0xffff, 0x7395),
        ] {
            assert!(topology(pair, "1-2.3").is_err());
        }
        assert!(snapshot(&mut Fake::new(), "0416:7395:9-8.1").is_err());
    }

    #[test]
    fn five_fixed_queries_and_only_cached_rpm_leave_the_adapter() {
        assert_eq!(Query::Info.request(), b"{\"method\":\"GetDaemonInfo\"}\n");
        assert_eq!(Query::Devices.request(), b"{\"method\":\"ListDevices\"}\n");
        assert_eq!(
            Query::Telemetry.request(),
            b"{\"method\":\"GetTelemetry\"}\n"
        );
        let mut f = Fake::new();
        let data = snapshot(&mut f, KEY).unwrap();
        assert_eq!(
            data,
            [
                Reading {
                    label: "Cached pump",
                    unit: "rpm",
                    value: 1290.0
                },
                Reading {
                    label: "Cached radiator fan",
                    unit: "rpm",
                    value: 940.0
                }
            ]
        );
        assert!(f.replies.is_empty());
        let mut no_fan = Fake::new();
        no_fan.replies[2].1["fan_rpms"][ID][0] = json!(0);
        assert_eq!(snapshot(&mut no_fan, KEY).unwrap(), data[..1]);
    }

    #[test]
    fn refuse_lcd_only_entries_duplicate_or_changed_devices_and_broker_swaps() {
        for idx in [1, 3] {
            for (field, bad) in [
                ("has_fan", json!(false)),
                ("has_pump", json!(false)),
                ("has_pump_control", json!(false)),
                ("per_fan_control", Value::Null),
                ("fan_count", json!(4)),
                ("family", json!("TlFan")),
                ("pid", json!(0x7391)),
                ("device_id", json!("hid:0416:7395:1-2")),
                ("topology_key", Value::Null),
                ("is_unbound_wireless", json!(true)),
                ("wireless_bind_status", json!("bind_link")),
                ("wireless_group_mac", json!("other")),
            ] {
                let mut f = Fake::new();
                f.replies[idx].1[0][field] = bad;
                assert!(snapshot(&mut f, KEY).is_err(), "{field}");
            }
            let mut f = Fake::new();
            let another = f.replies[idx].1[0].clone();
            f.replies[idx].1.as_array_mut().unwrap().push(another);
            assert!(snapshot(&mut f, KEY).is_err());
        }
        for (field, bad) in [
            ("mode", json!("system")),
            ("pid", json!(235)),
            ("instance_id", json!("eb-99")),
            ("protocol_version", json!(2)),
            ("version", json!("1.4.0")),
            ("ownership_lock", Value::Null),
            ("fake", json!(true)),
            ("capabilities", json!([])),
        ] {
            let mut f = Fake::new();
            f.replies[0].1[field] = bad;
            assert!(snapshot(&mut f, KEY).is_err(), "{field}");
        }
        let mut f = Fake::new();
        f.replies[4].1["instance_id"] = json!("ea-a1");
        assert!(snapshot(&mut f, KEY).is_err());
        let mut f = Fake::new();
        f.replace_owner = true;
        assert!(snapshot(&mut f, KEY).is_err());
    }

    #[test]
    fn pump_publication_does_not_make_an_old_handshake_fresh() {
        let now = SystemTime::now();
        for when in [now - MAX_AGE, now + Duration::from_secs(60), UNIX_EPOCH] {
            let mut f = Fake::new();
            f.samples.coolant.modified = when;
            assert!(snapshot(&mut f, KEY).is_err());
        }
        let mut f = Fake::new();
        f.samples.pump.modified -= Duration::from_secs(1);
        assert!(snapshot(&mut f, KEY).is_err());
        let mut f = Fake::new();
        f.samples.coolant.value = 1.0;
        f.replies[2].1["coolant_temps"][ID] = json!(1.0);
        assert!(snapshot(&mut f, KEY).is_err());
        let mut f = Fake::new();
        f.replace_file = true;
        assert!(snapshot(&mut f, KEY).is_err());
        let mut f = Fake::new();
        let restart = now.duration_since(UNIX_EPOCH).unwrap().as_nanos();
        for idx in [0, 4] {
            f.replies[idx].1["instance_id"] = json!(format!("ea-{restart:x}"));
        }
        assert!(snapshot(&mut f, KEY).is_err());
    }

    #[test]
    fn telemetry_must_match_selected_topology_even_with_other_devices() {
        let mut f = Fake::new();
        f.replies[2].1["pump_rpms"]["hid:0416:7395:1-4"] = json!(2400);
        assert_eq!(snapshot(&mut f, KEY), Err(CHANGED));
        let mut other = Fake::new();
        other.replies[2].1["pump_rpms"]["hid:0416:7391:1-4"] = json!(2400);
        assert_eq!(snapshot(&mut other, KEY).unwrap()[0].value, 1290.0);
    }

    #[test]
    fn no_mismatched_guessed_or_placeholder_readings() {
        for (field, bad) in [
            ("fan_rpms", json!([900])),
            ("fan_rpms", json!([940, 1300])),
            ("fan_rpms", json!([65535, 1290])),
            ("pump_rpms", json!(1666)),
            ("coolant_temps", json!(36.2)),
            ("coolant_temps", Value::Null),
        ] {
            let mut f = Fake::new();
            f.replies[2].1[field][ID] = bad;
            assert!(snapshot(&mut f, KEY).is_err());
        }
        for bad in [0, 1, 65535] {
            let mut f = Fake::new();
            f.replies[2].1["fan_rpms"][ID][1] = json!(bad);
            f.replies[2].1["pump_rpms"][ID] = json!(bad);
            f.samples.pump.value = bad as f32;
            assert!(snapshot(&mut f, KEY).is_err());
        }
        let duplicate =
            br#"{"fan_rpms":{"id":[1,2],"id":[2,3]},"pump_rpms":{},"coolant_temps":{}}"#;
        assert!(serde_json::from_slice::<Telemetry>(duplicate).is_err());
    }

    #[test]
    fn lock_requires_the_exact_exclusive_kernel_owner() {
        let good = "5: FLOCK ADVISORY WRITE 234 00:2f:773 0 EOF\n";
        let waiter = "5: -> FLOCK ADVISORY WRITE 235 00:2f:773 0 EOF\n";
        let owns = |text: &str| owns_lock(text, 234, 0, 47, 773);
        assert!(owns(&format!("{good}{waiter}")));
        for bad in [
            waiter.to_owned(),
            good.repeat(2),
            good.replace("234", "245"),
            good.replace("00:2f", "00:3f"),
            good.replace("773", "772"),
            good.replace("WRITE", "READ"),
            good.replace("EOF", "25"),
            good.replace("FLOCK", "POSIX"),
            good.replace("ADVISORY", ""),
        ] {
            assert!(!owns(&bad));
        }
    }

    #[test]
    fn fragmented_single_reply_only_with_fixed_deadline_and_size() {
        let receive = |mut source: &[u8]| {
            frame(Instant::now() + Duration::from_secs(2), |buf, _| {
                source.read(buf).map_err(|_| UNAVAILABLE)
            })
        };
        let mut input = vec![b'a'; 9000];
        assert!(receive(&input).is_err());
        input.push(b'\n');
        assert_eq!(receive(&input).unwrap(), input[..9000]);
        assert!(receive(b"{}\n{}\n").is_err());
        assert!(receive(&vec![b'a'; FRAME_LIMIT + 1]).is_err());
        assert!(
            frame(Instant::now() - Duration::from_millis(1), |_, _| panic!(
                "expired"
            ))
            .is_err()
        );
    }
}
