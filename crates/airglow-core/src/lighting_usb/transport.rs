//! Blocking HID calls run only on a user-started peripheral worker. No
//! transaction holds the cooling or engine locks. Workers never reopen a
//! disconnected unit, retry a failed write, or take ownership on discovery.

use super::{
    Action, Product, Protocol, Reading, Result, Status, Target, descriptor::Reports, family0c70,
    fans, kraken, output::Plan, thermaltake,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

const IO: &str = "The USB controller stopped responding. Check its connection and rescan.";
const STOPPED: &str = "The USB session ended.";
const BAD_REPLY: &str = "No valid status report arrived. Readings cleared.";
const WRONG: &str = "This command does not match the selected controller.";

pub(super) trait Link {
    fn write(&mut self, data: &[u8]) -> Result<usize>;
    fn feature(&mut self, data: &[u8]) -> Result<()>;
    fn get_feature(&mut self, bytes: usize) -> Result<Vec<u8>>;
    fn read(&mut self, timeout_ms: i32) -> Result<Vec<u8>>;
    fn pause(&mut self, ms: u64) -> Result<()>;

    /// Discard pre-existing reports before a request. A continuously busy
    /// endpoint cannot grant a new request using stale acknowledgements.
    fn drain(&mut self) -> Result<()> {
        for _ in 0..8 {
            if self.read(0)?.is_empty() {
                return Ok(());
            }
        }
        Err("The input queue is busy. No new request was sent.")
    }

    fn send(&mut self, data: &[u8]) -> Result<()> {
        if self.write(data)? == data.len() {
            Ok(())
        } else {
            Err(IO)
        }
    }
}

pub(super) const TIMEOUT: Duration = Duration::from_secs(6);

pub(super) struct Update(
    pub(super) Instant,
    pub(super) Status,
    pub(super) Vec<Reading>,
);

/// The engine and the USB worker must both be responsive for the session
/// to continue. Each side can only advance its own timestamp. A parked
/// worker must check both before every transfer, even if the UI is stuck.
pub(super) struct Lease {
    started: Instant,
    last_poll_ms: AtomicU64,
    last_update_ms: AtomicU64,
}

impl Lease {
    pub(super) fn new(started: Instant) -> Self {
        Self {
            started,
            last_poll_ms: AtomicU64::new(0),
            last_update_ms: AtomicU64::new(0),
        }
    }

    fn elapsed_ms(&self, now: Instant) -> u64 {
        now.saturating_duration_since(self.started)
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }

    pub(super) fn live(&self, now: Instant) -> bool {
        let oldest = self
            .last_poll_ms
            .load(Ordering::Acquire)
            .min(self.last_update_ms.load(Ordering::Acquire));
        self.elapsed_ms(now).saturating_sub(oldest) < TIMEOUT.as_millis() as u64
    }

    pub(super) fn progress(&self, now: Instant) -> bool {
        if !self.live(now) {
            return false;
        }
        self.last_update_ms
            .fetch_max(self.elapsed_ms(now), Ordering::Release);
        true
    }

    pub(super) fn renew(&self, now: Instant) -> bool {
        if !self.live(now) {
            return false;
        }
        self.last_poll_ms
            .fetch_max(self.elapsed_ms(now), Ordering::Release);
        true
    }
}

pub(super) struct Permit {
    pub(super) peer: Option<crate::owned_bridge::Peer>,
    pub(super) lease: Arc<Lease>,
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) tx: mpsc::SyncSender<Update>,
}

impl Permit {
    pub(super) fn check(&self) -> Result<()> {
        if cfg!(test)
            || self.cancelled.load(Ordering::Acquire)
            || !self.lease.live(Instant::now())
            || crate::engine::hardware_output_disabled()
        {
            Err(STOPPED)
        } else {
            Ok(())
        }
    }

    pub(super) fn emit(&self, status: Status, values: Vec<Reading>) -> Result<()> {
        self.check()?;
        let now = Instant::now();
        if !self.lease.live(now) {
            return Err(STOPPED);
        }
        self.tx
            .try_send(Update(now, status, values))
            .map_err(|_| STOPPED)?;
        self.lease.progress(now).then_some(()).ok_or(STOPPED)
    }
}

const BUSY: &str = "USB discovery is in progress. Try again when it finishes.";

// Lock only the global HIDAPI operation. A session never waits for a scan,
// and neither descriptor parsing nor per-handle exchanges delay fan writes.
fn current(target: &Target, permit: &Permit) -> Result<hidapi::HidApi> {
    permit.check()?;
    let api = {
        let _guard = crate::devices::try_hid_discovery().ok_or(BUSY)?;
        hidapi::HidApi::new().map_err(|_| IO)?
    };
    if !super::scan::enumerate(&api).contains(target) {
        return Err("The selected interface changed. Rescan before trying again.");
    }
    permit.check()?;
    Ok(api)
}

struct Device<'a> {
    hid: hidapi::HidDevice,
    permit: &'a Permit,
    reports: Reports,
    protocol: Protocol,
}

impl<'a> Device<'a> {
    fn open(target: &Target, permit: &'a Permit) -> Result<Self> {
        permit.check()?;
        if target.restriction().is_some() {
            return Err(WRONG);
        }
        let api = current(target, permit)?;
        #[cfg(target_os = "linux")]
        if !target.unclaimed() {
            return Err(
                "Linux already manages this interface or its driver could not be verified.",
            );
        }
        let _guard = crate::devices::try_hid_discovery().ok_or(BUSY)?;
        permit.check()?;
        let hid = api
            .open_path(&target.path)
            .map_err(|_| "USB access failed. Check device ownership and permissions.")?;
        let reports = target.recheck_opened(&hid)?;
        Ok(Self {
            hid,
            permit,
            reports,
            protocol: target.product.protocol,
        })
    }
}

impl Link for Device<'_> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.permit.check()?;
        if self.reports.output.get(data.first().ok_or(WRONG)?) != Some(&data.len()) {
            return Err(WRONG);
        }
        self.hid.write(data).map_err(|_| IO)
    }

    fn feature(&mut self, data: &[u8]) -> Result<()> {
        self.permit.check()?;
        if self.reports.feature.get(data.first().ok_or(WRONG)?) != Some(&data.len()) {
            return Err(WRONG);
        }
        // hidapi reports short feature writes as errors.
        self.hid.send_feature_report(data).map_err(|_| IO)
    }

    fn get_feature(&mut self, bytes: usize) -> Result<Vec<u8>> {
        self.permit.check()?;
        let expected = match self.protocol {
            Protocol::Razer => fans::RAZER_REPORT,
            Protocol::Glorious => super::glorious::request().len(),
            _ => return Err(WRONG),
        };
        if self.reports.feature.get(&0) != Some(&bytes) || bytes != expected {
            return Err(WRONG);
        }
        let mut data = vec![0; bytes];
        if self.hid.get_feature_report(&mut data).map_err(|_| IO)? != bytes {
            return Err(BAD_REPLY);
        }
        Ok(data)
    }

    fn read(&mut self, timeout_ms: i32) -> Result<Vec<u8>> {
        self.permit.check()?;
        // Reserve extra space to distinguish an oversized report from a valid
        // prefix. The longest reviewed input is 512 bytes.
        let mut bytes = [0; 513];
        let count = self
            .hid
            .read_timeout(&mut bytes, timeout_ms)
            .map_err(|_| IO)?;
        Ok(bytes.get(..count).ok_or(BAD_REPLY)?.to_vec())
    }

    fn pause(&mut self, ms: u64) -> Result<()> {
        let start = Instant::now();
        let duration = Duration::from_millis(ms);
        loop {
            self.permit.check()?;
            let left = duration.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::park_timeout(left.min(Duration::from_millis(100)));
        }
    }
}

fn name_conflicts(protocol: Protocol, raw: &str) -> bool {
    owner_name(protocol, raw, false)
}

fn owner_name(protocol: Protocol, raw: &str, linux_comm: bool) -> bool {
    let lowercase = raw.to_ascii_lowercase();
    let name = lowercase.strip_suffix(".exe").unwrap_or(&lowercase);
    // Linux comm is limited to 15 bytes. A process can be visible even when
    // /proc/<pid>/exe and its launch arguments are inaccessible.
    let listed = |names: &[&str]| {
        names.iter().any(|&known| {
            name == known
                || (linux_comm && raw.len() == 15 && known.starts_with(lowercase.as_str()))
        })
    };
    if listed(&[
        "signalrgb",
        "signalrgblauncher",
        "signalrgbcore",
        "camless",
        "nexus",
        "liquidctl",
        "coolercontrold",
        "coolercontrol-liqctld",
        "fancontrol",
    ]) {
        return true;
    }
    match protocol {
        Protocol::N7 | Protocol::Kraken => {
            name.starts_with("nzxt cam")
                || name == "nzxtcam"
                || name == "cam"
                || (protocol == Protocol::Kraken && listed(&["librehardwaremonitor", "lhm"]))
        }
        Protocol::Psu
            if listed(&[
                "ttpsu",
                "dp sg",
                "dpsg",
                "dpsapp",
                "ttdpsg",
                "dps g app",
                "siv64x",
                "siv32x",
                "ttpsu.py",
            ]) || name.starts_with("thermaltake")
                || name.starts_with("tt dps") =>
        {
            true
        }
        Protocol::Psu | Protocol::Thermal => {
            name.starts_with("tt rgb plus")
                || name.starts_with("ttrgbplus")
                || listed(&[
                    "ttcontroller",
                    "ttcontroller.service",
                    "tt-rgb-plus",
                    "tt-rgb-plus-linux",
                    "tt_rgb_plus.py",
                    "thermaltakergbplus",
                ])
        }
        Protocol::LianLi => {
            name.starts_with("l-connect")
                || name.starts_with("lconnect")
                || matches!(
                    name,
                    "uni-sync" | "lianli" | "lianli-daemon" | "lianli-service"
                )
        }
        #[cfg(target_os = "linux")]
        Protocol::Chroma => {
            matches!(name, "razercommander" | "razer-cli" | "razer-genie")
                || name.starts_with("polychromatic")
        }
        Protocol::Katana => {
            name.starts_with("creative")
                || name.starts_with("sound blaster")
                || listed(&[
                    "frugalrgb",
                    "katanactl",
                    "sbconnect",
                    "sbcommand",
                    "sbzcontrol",
                    "cplgame",
                ])
        }
        Protocol::Glorious => {
            name.starts_with("glorious")
                || listed(&[
                    "mxw",
                    "mow",
                    "openmouse",
                    "gbm",
                    "halobattery",
                    "batteryhub",
                    "wireless-device-battery-monitor",
                    "wireless device battery monitor",
                ])
        }
        Protocol::HyperX => {
            name.contains("ngenuity")
                || name.starts_with("hyperx")
                || listed(&[
                    "batteryhub",
                    "openmouse",
                    "open-pulsefire-haste",
                    "open-pulsefire-",
                    "halobattery",
                    "wireless-device-battery-monitor",
                    "wireless device battery monitor",
                ])
        }
        Protocol::SteelSeries => {
            name.starts_with("steelseries") || matches!(name, "rivalcfg" | "alloyctl" | "alloyctld")
        }
        Protocol::Razer => razer_owner(name) || listed(&["librehardwaremonitor", "lhm"]),
        _ => false,
    }
}

#[cfg(any(test, target_os = "linux"))]
fn linux_owner(protocol: Protocol, comm: &str, exe: Option<&std::path::Path>) -> bool {
    owner_name(protocol, comm, true)
        || exe
            .and_then(std::path::Path::file_name)
            .and_then(std::ffi::OsStr::to_str)
            .is_some_and(|name| {
                name_conflicts(protocol, name.strip_suffix(" (deleted)").unwrap_or(name))
            })
}

#[cfg(any(test, target_os = "linux"))]
fn interpreter(name: &str) -> bool {
    matches!(name, "sh" | "bash" | "dash" | "zsh" | "env")
        || name
            .strip_prefix("python")
            .or_else(|| name.strip_prefix("pypy"))
            .is_some_and(|v| {
                v.strip_suffix('t')
                    .unwrap_or(v)
                    .bytes()
                    .all(|c| c.is_ascii_digit() || c == b'.')
            })
}

#[cfg(any(test, target_os = "linux"))]
fn script_owner(protocol: Protocol, args: &[std::ffi::OsString]) -> bool {
    // Only inspect the launcher and its entry point. File arguments passed
    // to an unrelated script do not make that script an RGB controller.
    fn basename(arg: &std::ffi::OsStr) -> Option<&str> {
        std::path::Path::new(arg).file_name()?.to_str()
    }
    let Some((first, rest)) = args.split_first() else {
        return false;
    };
    let Some(launcher) = basename(first) else {
        return false;
    };
    if name_conflicts(protocol, launcher) {
        return true;
    }
    if !interpreter(launcher) {
        return false;
    }
    let mut entry = rest.iter().take(3);
    let script =
        entry.find(|arg| !matches!(arg.to_str(), Some("-m" | "-u" | "-E" | "-I" | "-B" | "--")));
    script.and_then(|arg| basename(arg)).is_some_and(|name| {
        name_conflicts(protocol, name)
            || name
                .strip_suffix(".py")
                .is_some_and(|stem| name_conflicts(protocol, stem))
    })
}

#[cfg(windows)]
fn lamp_conflict(pair: super::Pair, name: &str) -> bool {
    let lowercase = name.to_ascii_lowercase();
    let name = lowercase.strip_suffix(".exe").unwrap_or(&lowercase);
    match pair.0 {
        0x0b05 => matches!(
            name,
            "lightingservice"
                | "armourybase"
                | "armourycrate"
                | "armourycrateservice"
                | "armourycrate.service"
                | "aura"
                | "ghelper"
        ),
        0x1532 => razer_owner(name),
        0x18b5 => name.starts_with("klipsch") || name.starts_with("lumina"),
        _ => false,
    }
}

fn razer_owner(name: &str) -> bool {
    name.starts_with("razer")
        || name.starts_with("openrazer")
        || name.contains("synapse")
        || name.starts_with("rzchrom")
}

// A standalone OpenRGB GUI can control these products even with the SDK
// disabled. Exempt only the verified PID of a connected private bridge.
// Its published controller list is checked separately by the engine.
fn bridge_overlap(product: Product) -> bool {
    #[cfg(windows)]
    if product.protocol == Protocol::Lamp {
        return true;
    }
    matches!(product.pair, (0x1e71, 0x3014))
}

fn openrgb_executable(raw: &str) -> bool {
    let lowercase = raw.to_ascii_lowercase();
    let name = lowercase.strip_suffix(".exe").unwrap_or(&lowercase);
    name == "openrgb" || name.starts_with("openrgb_") || name.starts_with("openrgb-")
}

fn has_competitor(
    mut candidates: impl Iterator<Item = u32>,
    verify: impl FnOnce() -> Option<u32>,
) -> bool {
    let Some(pid) = candidates.next() else {
        return false;
    };
    candidates.next().is_some() || verify() != Some(pid)
}

fn check_owner(
    product: Product,
    system: &mut System,
    peer: Option<crate::owned_bridge::Peer>,
) -> Result<()> {
    let protocol = product.protocol;
    if matches!(protocol, Protocol::Arctic | Protocol::Aqua) {
        return Ok(());
    }
    let kind = ProcessRefreshKind::nothing();
    #[cfg(target_os = "linux")]
    let kind = kind.without_tasks().with_exe(sysinfo::UpdateKind::Always);
    let count = system.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    if count == 0 {
        return Err("Unable to check other USB controller apps.");
    }
    const CONFLICT: &str =
        "Another controller app may own this device. Leave cooling software running.";
    if bridge_overlap(product)
        && has_competitor(
            system.processes().iter().filter_map(|(pid, p)| {
                let known = openrgb_executable(&p.name().to_string_lossy())
                    || p.exe()
                        .and_then(std::path::Path::file_name)
                        .and_then(std::ffi::OsStr::to_str)
                        .is_some_and(openrgb_executable);
                known.then_some(pid.as_u32())
            }),
            || peer.and_then(crate::owned_bridge::Peer::verified_pid),
        )
    {
        return Err(
            "Another OpenRGB process could control this device. Check its device list first.",
        );
    }
    #[cfg(target_os = "linux")]
    {
        // Request command lines only for interpreters. An executable can
        // have a custom comm, so check both names before inspecting argv.
        let mut wrappers = Vec::new();
        for (&pid, process) in system.processes() {
            let comm = process.name().to_string_lossy();
            if linux_owner(protocol, &comm, process.exe()) {
                return Err(CONFLICT);
            }
            if interpreter(&comm)
                || process
                    .exe()
                    .and_then(std::path::Path::file_name)
                    .and_then(std::ffi::OsStr::to_str)
                    .is_some_and(interpreter)
            {
                wrappers.push(pid);
            }
        }
        if !wrappers.is_empty() {
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&wrappers),
                true,
                kind.with_cmd(sysinfo::UpdateKind::Always),
            );
            if wrappers
                .into_iter()
                .filter_map(|pid| system.process(pid))
                .any(|p| {
                    linux_owner(protocol, &p.name().to_string_lossy(), p.exe())
                        || script_owner(protocol, p.cmd())
                })
            {
                return Err(CONFLICT);
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    if system.processes().values().any(|p| {
        let name = p.name().to_string_lossy();
        #[cfg(windows)]
        if protocol == Protocol::Lamp && lamp_conflict(product.pair, &name) {
            return true;
        }
        name_conflicts(protocol, &name)
    }) {
        return Err(CONFLICT);
    }
    Ok(())
}

// Opening and validating a HID descriptor can take long enough for a new
// owner to appear. Drop the handle without any command if ownership changed.
fn verified_open<T>(
    mut verify: impl FnMut() -> Result<()>,
    open: impl FnOnce() -> Result<T>,
) -> Result<T> {
    verify()?;
    let handle = open()?;
    verify()?;
    Ok(handle)
}

pub(super) fn run(target: Target, action: Action, permit: &Permit) -> Result<()> {
    permit.check()?;
    let product = target.product;
    #[cfg(windows)]
    if product.protocol == Protocol::Lamp {
        let Action::Apply(_, lights) = action else {
            return Err(WRONG);
        };
        if target.restriction().is_some() {
            return Err(WRONG);
        }
        super::output::validate(product, &lights)?;
        current(&target, permit)?;
        let mut system = System::new();
        check_owner(product, &mut system, permit.peer)?;
        return super::dynamic::run(&target, &lights, permit, || {
            check_owner(product, &mut system, permit.peer)
        });
    }
    #[cfg(target_os = "linux")]
    if product.protocol == Protocol::Chroma
        && let Action::Apply(_, lights) = &action
    {
        if target.restriction().is_some() {
            return Err(WRONG);
        }
        super::output::validate(product, lights)?;
        let mut system = System::new();
        check_owner(product, &mut system, permit.peer)?;
        super::openrazer::set_static(
            product.pair.1,
            lights,
            || {
                current(&target, permit)?;
                check_owner(product, &mut system, permit.peer)?;
                permit.check()
            },
            || permit.check(),
        )?;
        return permit.emit(Status::Sent, vec![]);
    }
    #[cfg(target_os = "linux")]
    if matches!(
        product.protocol,
        Protocol::Battery | Protocol::Chroma | Protocol::Eruption
    ) {
        if !matches!(action, Action::Read(_)) || target.restriction().is_some() {
            return Err(WRONG);
        }
        current(&target, permit)?;
        permit.check()?;
        let (status, values) = match product.protocol {
            Protocol::Eruption => (
                Status::CachedBatterySample,
                super::eruption::battery(product.pair.1)?,
            ),
            Protocol::Battery | Protocol::Chroma => (
                Status::BatterySample,
                super::openrazer::battery(product.pair.1)?,
            ),
            _ => return Err(WRONG),
        };
        permit.check()?;
        // Never attach a late daemon sample to a new USB allocation.
        current(&target, permit)?;
        return permit.emit(status, values);
    }
    #[cfg(target_os = "linux")]
    if product.protocol == Protocol::Galahad {
        if !matches!(action, Action::Read(_)) {
            return Err(WRONG);
        }
        let port = target.galahad_port().ok_or(WRONG)?;
        current(&target, permit)?;
        let values = super::lianli_monitor::readings(product.pair, port)?;
        current(&target, permit)?;
        return permit.emit(Status::FanSample, values);
    }
    #[cfg(target_os = "linux")]
    if product.protocol == Protocol::Headset {
        if !matches!(action, Action::Read(_)) || target.restriction().is_some() {
            return Err(WRONG);
        }
        let values = super::void::readings(product.pair.1, &target.node)?;
        return permit.emit(Status::HeadsetSample, values);
    }
    let mut system = System::new();
    let mut verify = || {
        permit.check()?;
        check_owner(product, &mut system, permit.peer)?;
        #[cfg(target_os = "linux")]
        if !target.unclaimed() {
            return Err(
                "Linux already manages this interface or its driver could not be verified.",
            );
        }
        permit.check()
    };
    let mut link = verified_open(&mut verify, || Device::open(&target, permit))?;
    if product.protocol == Protocol::Glorious && matches!(action, Action::Read(_)) {
        return permit.emit(Status::BatterySample, receiver_charge(&mut link)?);
    }
    if product.protocol == Protocol::HyperX && matches!(action, Action::Read(_)) {
        return permit.emit(
            Status::BatterySample,
            mouse_charge(product.pair.1, &mut link)?,
        );
    }
    match action {
        Action::Apply(_, lights) => {
            let feature_len = link.reports.feature.get(&0xe0).copied().unwrap_or_default();
            let plan = Plan::build(product, &lights, feature_len)?;
            plan.begin(&mut link)?;
            if product.protocol != Protocol::Thermal {
                return permit.emit(Status::Sent, vec![]);
            }
            loop {
                permit.emit(Status::KeepingColor, vec![])?;
                link.pause(thermaltake::REFRESH_MS)?;
                verify()?;
                plan.refresh(&mut link)?;
            }
        }
        Action::Read(_) => {
            if product.protocol == Protocol::Psu {
                super::psu::confirm(&mut link)?;
                verify()?;
            }
            let mut sequence = 0;
            loop {
                let started = Instant::now();
                let values = sample(product, &mut link, &mut sequence, &mut verify)?;
                permit.emit(Status::Monitoring, values)?;
                if matches!(
                    product.protocol,
                    Protocol::Razer | Protocol::Kraken | Protocol::Psu
                ) {
                    link.pause(2_000)?;
                    verify()?;
                } else {
                    // Bound display traffic even if firmware floods the input
                    // endpoint. A valid sample is required again on each cycle.
                    link.pause(250u64.saturating_sub(started.elapsed().as_millis() as u64))?;
                }
            }
        }
        Action::Switch(_, on) if product.protocol == Protocol::Katana => {
            super::katana::set_lights(&mut link, on, verify)?;
            permit.emit(Status::Switched(on), vec![])
        }
        Action::Stop(_) | Action::Switch(..) => Err(WRONG),
    }
}

fn receiver_charge(link: &mut impl Link) -> Result<Vec<Reading>> {
    let request = super::glorious::request();
    link.feature(&request)?;
    link.pause(super::glorious::DELAY_MS)?;
    super::glorious::parse(&link.get_feature(request.len())?).ok_or(BAD_REPLY)
}

fn mouse_charge(pid: u16, link: &mut impl Link) -> Result<Vec<Reading>> {
    let query = super::hyperx::query(pid).ok_or(WRONG)?;
    link.drain()?;
    link.send(&query)?;
    super::hyperx::readings(pid, &link.read(800)?).ok_or(BAD_REPLY)
}

fn sample(
    product: Product,
    link: &mut impl Link,
    sequence: &mut u8,
    mut verify: impl FnMut() -> Result<()>,
) -> Result<Vec<Reading>> {
    let pid = product.pair.1;
    match product.protocol {
        Protocol::Psu => return super::psu::sample(link),
        Protocol::Razer => {
            let mut readings = Vec::with_capacity(8);
            let mut last_check = Instant::now();
            for port in 0..8 {
                if port == 4 || last_check.elapsed() >= Duration::from_millis(250) {
                    verify()?;
                    last_check = Instant::now();
                }
                *sequence = sequence.wrapping_add(1) & 31;
                let query = fans::query(port, *sequence).ok_or(WRONG)?;
                link.feature(&query)?;
                let mut value = None;
                for _ in 0..10 {
                    link.pause(10)?;
                    let bytes = link.get_feature(fans::RAZER_REPORT)?;
                    match fans::response(port, *sequence, &bytes).ok_or(BAD_REPLY)? {
                        fans::Response::Busy => continue,
                        fans::Response::New(reading) => {
                            value = Some(reading);
                            break;
                        }
                    }
                }
                readings.push(value.ok_or(BAD_REPLY)?);
            }
            return Ok(readings);
        }
        Protocol::Kraken => {
            link.drain()?;
            link.send(&kraken::query(pid).ok_or(WRONG)?)?;
        }
        Protocol::Aqua | Protocol::Arctic => (),
        _ => return Err(WRONG),
    }
    // A non-matching report can be an unrelated acknowledgement. Bound both
    // wall time and frame count, including when input is continually queued.
    let start = Instant::now();
    for _ in 0..32 {
        if start.elapsed() >= Duration::from_millis(2500) {
            break;
        }
        let data = link.read(120)?;
        if data.is_empty() {
            continue;
        }
        let result = match product.protocol {
            Protocol::Arctic => fans::arctic(&data),
            Protocol::Aqua => family0c70::readings(pid, &data),
            Protocol::Kraken => kraken::readings(pid, &data),
            _ => return Err(WRONG),
        };
        if let Some(readings) = result {
            return Ok(readings);
        }
    }
    Err(BAD_REPLY)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) tx: Vec<Vec<u8>>,
        pub(crate) rx: VecDeque<Vec<u8>>,
        pub(crate) waits: Vec<u64>,
        pub(crate) short: bool,
        pub(crate) features: Vec<Vec<u8>>,
    }

    impl Fake {
        pub(crate) fn with(rx: &[&[u8]]) -> Self {
            Self {
                rx: rx.iter().map(|v| v.to_vec()).collect(),
                ..Default::default()
            }
        }
    }

    impl Link for Fake {
        fn write(&mut self, bytes: &[u8]) -> Result<usize> {
            self.tx.push(bytes.to_vec());
            Ok(bytes.len() - usize::from(self.short))
        }
        fn feature(&mut self, bytes: &[u8]) -> Result<()> {
            self.features.push(bytes.to_vec());
            Ok(())
        }
        fn get_feature(&mut self, len: usize) -> Result<Vec<u8>> {
            self.rx.pop_front().filter(|r| r.len() == len).ok_or(IO)
        }
        fn read(&mut self, _: i32) -> Result<Vec<u8>> {
            Ok(self.rx.pop_front().unwrap_or_default())
        }
        fn pause(&mut self, ms: u64) -> Result<()> {
            self.waits.push(ms);
            Ok(())
        }
    }

    #[test]
    #[cfg(windows)]
    fn headset_vendor_ownership_does_not_disable_an_unrelated_speaker() {
        assert!(lamp_conflict((0x1532, 0x0574), "Razer Synapse.exe"));
        assert!(!lamp_conflict((0x18b5, 0x0070), "Razer Synapse.exe"));
        assert!(lamp_conflict((0x18b5, 0x0070), "Klipsch Control.exe"));
        let blocks = |id, name| lamp_conflict(id, name) || name_conflicts(Protocol::Lamp, name);
        for name in [
            "LightingService.exe",
            "ArmouryCrate.Service.exe",
            "GHelper.exe",
        ] {
            assert!(blocks((0x0b05, 0x1b04), name));
            assert!(!blocks((0x1532, 0x0574), name));
            assert!(!blocks((0x18b5, 0x0070), name));
        }
        assert!(blocks((0x18b5, 0x0070), "SignalRGB.exe"));
    }

    #[test]
    fn glorious_reads_the_feature_once_and_drops_an_asleep_reply() {
        for (flag, success) in [(0xa1, true), (0xa4, false)] {
            let mut input = [0; 65];
            input[..9].copy_from_slice(&[0, flag, 0, 2, 2, 0, 0x83, 0, 38]);
            let mut link = Fake::with(&[&input]);
            assert_eq!(receiver_charge(&mut link).is_ok(), success);
            assert!(link.tx.is_empty());
            assert!(link.rx.is_empty());
            assert_eq!(link.waits, [100]);
            assert_eq!(link.features, [super::super::glorious::request().to_vec()]);
        }
        for name in [
            "Glorious CORE.exe",
            "HaloBattery",
            "mxw",
            "mow",
            "GloriousBatteryMonitor",
        ] {
            assert!(name_conflicts(Protocol::Glorious, name));
        }
        for name in [
            "TT RGB PLUS.exe",
            "TTDPSG",
            "TTController.Service.exe",
            "ttpsu",
        ] {
            assert!(name_conflicts(Protocol::Psu, name));
        }
    }

    #[test]
    fn blocking_apps_are_vendor_scoped_but_shared_writers_block_all() {
        for p in [
            Protocol::Thermal,
            Protocol::N7,
            Protocol::LianLi,
            Protocol::Kraken,
            Protocol::Razer,
        ] {
            assert!(name_conflicts(p, "SignalRgb.exe"));
        }
        assert!(name_conflicts(Protocol::LianLi, "L-Connect-Service.exe"));
        assert!(name_conflicts(Protocol::LianLi, "lianli-daemon"));
        assert!(name_conflicts(
            Protocol::Thermal,
            "TTController.Service.exe"
        ));
        assert!(name_conflicts(Protocol::Razer, "LibreHardwareMonitor.exe"));
        assert!(name_conflicts(Protocol::SteelSeries, "SteelSeriesGG.exe"));
        assert!(name_conflicts(Protocol::Thermal, "TT RGB PLUS.exe"));
        assert!(name_conflicts(Protocol::Razer, "Razer Synapse Service.exe"));
        assert!(name_conflicts(Protocol::N7, "NZXT CAM.exe"));
        assert!(!name_conflicts(Protocol::Thermal, "NZXT CAM.exe"));
    }

    #[test]
    fn linux_short_names_and_executables_cover_the_same_reviewed_owners() {
        for (protocol, name) in [
            (Protocol::Kraken, "coolercontrol-liqctld"),
            (Protocol::N7, "SignalRgbLauncher"),
            (Protocol::Thermal, "ttcontroller.service"),
            (Protocol::Thermal, "tt-rgb-plus-linux"),
            (Protocol::HyperX, "wireless-device-battery-monitor"),
            (Protocol::HyperX, "open-pulsefire-haste"),
            (Protocol::Razer, "librehardwaremonitor"),
        ] {
            assert!(linux_owner(protocol, &name[..15], None), "{name}");
            assert!(!linux_owner(protocol, &name[..14], None), "{name}");
            let path = std::path::Path::new("/usr/bin").join(name);
            assert!(linux_owner(protocol, "custom-name", Some(&path)));
        }
        assert!(!linux_owner(Protocol::LianLi, "wireless-device", None));
        assert!(!linux_owner(Protocol::HyperX, "wireless-devices", None));
        assert!(!name_conflicts(Protocol::N7, "coolercontrol-l"));
        assert!(linux_owner(
            Protocol::Thermal,
            "other",
            Some(std::path::Path::new("/opt/tt-rgb-plus-linux (deleted)"))
        ));
    }

    #[test]
    fn linux_interpreter_checks_exclude_ordinary_file_arguments() {
        let matches = |protocol, args: &[&str]| {
            script_owner(
                protocol,
                &args
                    .iter()
                    .map(std::ffi::OsString::from)
                    .collect::<Vec<_>>(),
            )
        };
        assert!(matches(
            Protocol::Thermal,
            &["python3.11", "-u", "/tmp/tt_rgb_plus.py"]
        ));
        assert!(matches(
            Protocol::Thermal,
            &["/bin/bash", "/usr/bin/tt-rgb-plus-linux"]
        ));
        assert!(matches(
            Protocol::Kraken,
            &["/usr/bin/python3", "-m", "liquidctl"]
        ));
        assert!(matches(
            Protocol::LianLi,
            &["pypy3", "-B", "-u", "/bin/lianli-daemon.py"]
        ));
        assert!(matches(Protocol::SteelSeries, &["/bin/rivalcfg"]));
        assert!(!matches(
            Protocol::Kraken,
            &["python3", "/tmp/tt_rgb_plus.py"]
        ));
        assert!(!matches(
            Protocol::N7,
            &["python3", "other.py", "liquidctl"]
        ));
        assert!(!matches(Protocol::N7, &["/usr/bin/cat", "/bin/liquidctl"]));
        assert!(!matches(Protocol::N7, &["python-backup", "/bin/liquidctl"]));
        assert!(!matches(Protocol::Thermal, &[]));
    }

    #[test]
    fn a_changed_owner_during_open_drops_the_handle_before_any_command() {
        use std::cell::Cell;
        struct Handle<'a>(&'a Cell<bool>);
        impl Drop for Handle<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        for conflict_at in [0, 1, 2] {
            let checks = Cell::new(0);
            let opened = Cell::new(false);
            let closed = Cell::new(false);
            let result = verified_open(
                || {
                    let index = checks.get();
                    assert_eq!(opened.get(), index == 1);
                    checks.set(index + 1);
                    if index == conflict_at {
                        Err("busy")
                    } else {
                        Ok(())
                    }
                },
                || {
                    opened.set(true);
                    Ok(Handle(&closed))
                },
            );
            assert_eq!(opened.get(), conflict_at > 0);
            assert_eq!(closed.get(), conflict_at == 1);
            assert_eq!(result.is_ok(), conflict_at == 2);
            assert_eq!(checks.get(), if conflict_at == 0 { 1 } else { 2 });
        }
    }

    #[test]
    fn passive_protocols_send_nothing_even_on_error() {
        for pair in [
            fans::ARCTIC,
            (0x0c70, 0xf00e),
            (0x0c70, 0xf010),
            (0x0c70, 0xf012),
        ] {
            let product = Product::lookup(pair).unwrap();
            let mut fake = Fake::with(&[&[2, 1], &[0; 512]]);
            assert!(sample(product, &mut fake, &mut 0, || Ok(())).is_err());
            assert!(fake.tx.is_empty() && fake.features.is_empty());
        }
    }

    #[test]
    fn hyperx_charge_requires_a_fresh_reply_and_one_request() {
        for &pid in super::super::hyperx::PIDS {
            let mut good = [0; 64];
            good[..6].copy_from_slice(&[0x51, 0, 0, 9, 83, u8::from(pid == 0x048e)]);
            let mut stale = Fake::with(&[&good, &[]]);
            assert!(mouse_charge(pid, &mut stale).is_err());
            assert_eq!(stale.tx.len(), 1);
            let mut link = Fake::with(&[&[], &good]);
            assert_eq!(mouse_charge(pid, &mut link).unwrap()[0].value, 83.0);
            assert!(link.features.is_empty());
            assert_eq!(link.tx.len(), 1);
            assert_eq!(link.tx[0].len(), 65);
            assert_eq!(link.tx[0][1], 0x51);
        }
        assert!(name_conflicts(Protocol::HyperX, "HyperX NGENUITY.exe"));
        assert!(name_conflicts(Protocol::HyperX, "HaloBattery.exe"));
    }

    #[test]
    fn kraken_only_accepts_a_full_status_after_the_request() {
        for pid in [0x3008, 0x300c, 0x300e, 0x3014] {
            let mut status = vec![0; kraken::input_len(pid).unwrap()];
            status[..2].copy_from_slice(&[0x75, 1]);
            status[15] = 33;
            let mut old = status.clone();
            old[15] = 99;
            let mut fake = Fake::with(&[&old, &[], &[0xff, 1], &status]);
            let p = Product::lookup((0x1e71, pid)).unwrap();
            assert_eq!(
                sample(p, &mut fake, &mut 0, || Ok(())).unwrap()[0].value,
                33.0
            );
            assert_eq!(fake.tx, [kraken::query(pid).unwrap()]);
            assert!(fake.features.is_empty());
        }
    }

    #[test]
    fn standalone_bridge_never_inherits_a_managed_exemption() {
        assert!(openrgb_executable("OpenRGB.exe"));
        assert!(openrgb_executable("OpenRGB_1.0rc2.AppImage"));
        assert!(!openrgb_executable("AirglowOpenRGB.exe"));
        assert!(!has_competitor([].into_iter(), || panic!(
            "unneeded verification"
        )));
        assert!(has_competitor([3].into_iter(), || None));
        assert!(has_competitor([3].into_iter(), || Some(4)));
        assert!(!has_competitor([3].into_iter(), || Some(3)));
        assert!(has_competitor([3, 5].into_iter(), || Some(3)));
        assert!(bridge_overlap(Product::lookup((0x1e71, 0x3014)).unwrap()));
        #[cfg(windows)]
        assert!(bridge_overlap(Product::lookup((0x1532, 0x0574)).unwrap()));
        for name in [
            "RzSynapseService.exe",
            "RzChromaSDKService.exe",
            "openrazer-daemon",
        ] {
            assert!(name_conflicts(Protocol::Razer, name));
            assert!(!name_conflicts(Protocol::N7, name));
        }
    }

    #[test]
    fn status_requests_never_touch_razer_speed_or_mode_registers() {
        let mut fake = Fake::default();
        for port in 0..8u8 {
            let mut data = fans::query(port, port + 1).unwrap();
            data[1] = 2;
            fake.rx.push_back(data.to_vec());
        }
        let mut interrupted = Fake {
            rx: fake.rx.clone(),
            ..Default::default()
        };
        assert_eq!(
            sample(
                Product::lookup(fans::RAZER).unwrap(),
                &mut interrupted,
                &mut 0,
                || Err("New owner")
            ),
            Err("New owner")
        );
        assert!(interrupted.features.len() <= 4);
        let readings = sample(
            Product::lookup(fans::RAZER).unwrap(),
            &mut fake,
            &mut 0,
            || Ok(()),
        )
        .unwrap();
        assert_eq!(readings.len(), 8);
        assert!(fake.tx.is_empty());
        assert_eq!(fake.features.len(), 8);
        for request in fake.features {
            assert_eq!(&request[7..9], &[0x0d, 0x81]);
        }
    }
}
