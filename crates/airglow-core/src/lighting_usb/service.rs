//! Engine-side ownership and cancellation. The UI can request one named
//! operation but cannot construct a USB path, report, or persistent binding.

use super::{
    Action, Capability, Controller, Key, Protocol, Result, Status, Target, hwmon, output, transport,
};
use crate::{openrgb::OpenRgbControllerMeta, sensors::SensorSnapshot, system::ConflictingApp};
use std::sync::{
    Arc, Weak,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

pub(crate) struct Environment<'a> {
    pub blocked: bool,
    pub lights_on: bool,
    pub lhm_local: bool,
    pub sensors_fresh: bool,
    pub sdk_pending: bool,
    pub peer: Option<crate::owned_bridge::Peer>,
    pub sdk: &'a [OpenRgbControllerMeta],
    pub conflicts: &'a [ConflictingApp],
    pub sensors: &'a Arc<SensorSnapshot>,
}

struct Job {
    lease: Arc<transport::Lease>,
    writes_color: bool,
    rx: mpsc::Receiver<transport::Update>,
    cancelled: Arc<AtomicBool>,
    worker: std::thread::JoinHandle<()>,
    last_update: Instant,
}

impl Job {
    fn start(
        target: Target,
        action: Action,
        now: Instant,
        peer: Option<crate::owned_bridge::Peer>,
    ) -> Result<Self> {
        let writes_color = matches!(action, Action::Apply(..) | Action::Switch(..));
        let (tx, rx) = mpsc::sync_channel(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        let lease = Arc::new(transport::Lease::new(now));
        let permit = transport::Permit {
            peer,
            lease: Arc::clone(&lease),
            cancelled: Arc::clone(&cancelled),
            tx,
        };
        let worker = std::thread::Builder::new()
            .name("airglow-usb-session".into())
            .spawn(move || {
                if let Err(message) = transport::run(target, action, &permit) {
                    let _ = permit.tx.try_send(transport::Update(
                        Instant::now(),
                        Status::Failed(message),
                        vec![],
                    ));
                }
            })
            .map_err(|_| "Could not start the USB session.")?;
        Ok(Self {
            lease,
            writes_color,
            rx,
            cancelled,
            worker,
            last_update: now,
        })
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.worker.thread().unpark();
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(PartialEq, Eq)]
enum Source {
    Hid(Target),
    Sensor(String),
}

struct Entry {
    source: Source,
    view: Controller,
    available_at: Instant,
    charge_after: Instant,
    job: Option<Job>,
}

impl Entry {
    fn stop(&mut self, status: Status) {
        if let Some(job) = &self.job {
            job.cancel();
        }
        self.view.status = status;
        self.view.readings = Arc::default();
    }

    fn poll(&mut self, now: Instant) {
        let Some(job) = &mut self.job else {
            return;
        };
        let finished = job.worker.is_finished();
        if !job.cancelled.load(Ordering::Acquire) {
            let mut stalled = false;
            while let Ok(transport::Update(at, status, values)) = job.rx.try_recv() {
                if at.saturating_duration_since(job.last_update) >= transport::TIMEOUT {
                    stalled = true;
                    break;
                }
                if at < job.last_update || now.saturating_duration_since(at) >= transport::TIMEOUT {
                    continue;
                }
                job.last_update = at;
                self.view.status = status;
                self.view.readings = values.into();
            }
            if stalled
                || !job.lease.renew(now)
                || (self.view.status.active()
                    && (finished
                        || now.saturating_duration_since(job.last_update) >= transport::TIMEOUT))
            {
                self.stop(Status::Failed(if self.view.capability == Capability::ProfileSwitch {
                    "The Katana stopped responding. Check its Personal profile before trying again."
                } else {
                    "The USB session stopped responding. No stale readings are shown."
                }));
            }
        }
        if finished {
            self.job = None;
            let delay = match self.view.capability {
                Capability::Battery | Capability::CachedBattery | Capability::MouseCharge => 60,
                Capability::Headset => 10,
                Capability::FanSnapshot => 5,
                _ => 1,
            };
            self.available_at = now + Duration::from_secs(delay);
        }
    }

    fn waiting_for_owner(&self, env: &Environment<'_>) -> bool {
        env.sdk_pending
            && matches!(self.source, Source::Hid(_))
            && !matches!(
                self.view.capability,
                Capability::Passive
                    | Capability::CachedBattery
                    | Capability::Battery
                    | Capability::Headset
                    | Capability::FanSnapshot
                    | Capability::Bridge
                    | Capability::Identify
            )
    }

    fn restriction(&self, env: &Environment<'_>) -> Option<&'static str> {
        let Source::Hid(target) = &self.source else {
            return None;
        };
        if let Some(message) = target.restriction() {
            return Some(message);
        }
        if env.blocked {
            return Some("USB sessions are paused during hardware setup, sleep or preview.");
        }
        if env.lhm_local && super::lhm::claims(env.sensors, target) {
            return Some("LibreHardwareMonitor is already reporting this device.");
        }
        if matches!(
            self.view.capability,
            Capability::Passive
                | Capability::CachedBattery
                | Capability::Battery
                | Capability::Headset
                | Capability::FanSnapshot
        ) {
            return None;
        }
        if self.view.capability.controls_lighting()
            && !env.lights_on
            && (!self.view.has_charge() || self.job.as_ref().is_some_and(|job| job.writes_color))
        {
            return Some("Turn on lighting to use these controls.");
        }
        // A fresh start must wait for actual discovery. Do not interrupt a
        // live loop for every routine probe. A positive local match below
        // always revokes the existing session, including while probing.
        if self.waiting_for_owner(env) && self.view.status == Status::Connecting {
            return Some("Waiting for OpenRGB to finish discovery.");
        }
        let product = target.product;
        if env.sdk.iter().any(|meta| {
            if meta.remote_sdk {
                return false;
            }
            if let Some(pair) = meta.usb_vid_pid {
                return pair == product.pair;
            }
            let matches = |s: &str| {
                let name = s.to_ascii_lowercase();
                match product.protocol {
                    Protocol::N7 => name.contains("nzxt motherboard") || name.contains("n7 z790"),
                    Protocol::Kraken => name.contains("kraken"),
                    Protocol::Katana => name.contains("katana") || name.contains("sound blaster"),
                    Protocol::Psu => name.contains("thermaltake") || name.contains("toughpower"),
                    Protocol::Glorious => name.contains("glorious") || name.contains("model o-"),
                    Protocol::Thermal => name.contains("thermaltake") || name.contains("ledfanbox"),
                    Protocol::LianLi => name.contains("lian li") || name.contains("uni hub"),
                    Protocol::Razer => name.contains("razer pwm"),
                    Protocol::HyperX => name.contains("pulsefire") || name.contains("hyperx"),
                    #[cfg(target_os = "linux")]
                    Protocol::Chroma => name.contains("razer"),
                    Protocol::SteelSeries => {
                        name.contains("steelseries") || name.contains("rival 3")
                    }
                    #[cfg(windows)]
                    Protocol::Lamp => {
                        name.contains("lamparray")
                            || name.contains("lamp array")
                            || name.contains("harpe ace")
                            || name.contains("falchion")
                            || name.contains("azoth")
                            || name.contains("promedia lumina")
                            || name.contains("barracuda x")
                    }
                    _ => false,
                }
            };
            matches(&meta.name)
                || matches(&meta.vendor)
                || matches(&meta.description)
                || target.same_location(&meta.location)
        }) {
            return Some("OpenRGB already lists this device. Use its existing controls.");
        }
        if env.conflicts.iter().any(|app| {
            app.name == "SignalRGB"
                || match product.protocol {
                    Protocol::N7 | Protocol::Kraken => app.name == "NZXT CAM",
                    Protocol::LianLi => app.name.contains("L-Connect"),
                    Protocol::Razer => app.name.contains("Razer"),
                    Protocol::HyperX => app.name.contains("NGENUITY"),
                    Protocol::SteelSeries => app.name.contains("SteelSeries"),
                    Protocol::Katana => {
                        app.name.contains("Creative") || app.name.contains("Sound Blaster")
                    }
                    Protocol::Glorious => app.name.contains("Glorious"),
                    Protocol::Thermal | Protocol::Psu => app.name.contains("Thermaltake"),
                    #[cfg(windows)]
                    Protocol::Lamp => match product.pair.0 {
                        0x1532 => app.name.contains("Razer"),
                        0x18b5 => app.name.contains("Klipsch"),
                        _ => {
                            app.name.contains("Armoury")
                                || app.name.contains("Aura Sync")
                                || app.name.contains("ASUS Aura")
                        }
                    },
                    _ => false,
                }
        }) {
            return Some(
                "Another controller app may own this device. Leave cooling software running.",
            );
        }
        None
    }
}

#[derive(Default)]
pub(crate) struct Service {
    targets: Vec<Target>,
    sensors: Weak<SensorSnapshot>,
    lhm_local: bool,
    sensors_fresh: bool,
    entries: Vec<Entry>,
    retiring: Vec<Job>,
    // An explicit rescan rotates consent keys. It cannot reset a request
    // limit on the same live USB allocation. Never persist these paths.
    read_limits: Vec<(Target, Instant)>,
    next: u64,
    request: Option<Action>,
    pub snapshot: Arc<Vec<Controller>>,
}

impl Service {
    pub fn discover(&mut self, targets: &[Target]) {
        if targets != self.targets {
            self.targets = targets.to_vec();
            self.sensors = Weak::new();
        }
    }

    pub fn clear(&mut self) {
        self.targets.clear();
        self.pause();
    }

    /// Drop all authority but keep the last enumeration through demo mode.
    /// A later real session must receive a fresh selection key and consent.
    pub fn pause(&mut self) {
        self.request = None;
        self.retiring.retain(|job| !job.worker.is_finished());
        self.sensors = Weak::new();
        for entry in self.entries.drain(..) {
            if let Some(job) = entry.job {
                job.cancel();
                self.retiring.push(job);
            }
        }
        if !self.snapshot.is_empty() {
            self.snapshot = Arc::default();
        }
    }

    /// Revoke every selection *before* handing off to setup. A running OS
    /// operation may still own the device. Wait for actual worker exit on a
    /// later request, never by blocking the engine.
    pub fn prepare_setup(&mut self) -> bool {
        self.pause();
        !self.retiring.iter().any(|job| !job.worker.is_finished())
    }

    pub fn command(&mut self, action: Action) -> Option<&'static str> {
        if let Action::Stop(key) = action {
            if let Some(entry) = self.entries.iter_mut().find(|e| e.view.key == key)
                && entry.view.status.active()
                && entry.job.is_some()
            {
                entry.stop(Status::Stopped);
            }
            self.request.take_if(|pending| matches!(pending, Action::Read(k) | Action::Apply(k, _) | Action::Switch(k, _) if *k == key));
        } else if self.request.is_none() {
            // At most one user start per engine tick. Re-evaluate current
            // permissions after all scan and power state changes this tick.
            self.request = Some(action);
        } else {
            return Some("A USB request is already queued. Try the second request again.");
        }
        None
    }

    fn rebuild(
        &mut self,
        sensors: &Arc<SensorSnapshot>,
        lhm_local: bool,
        sensors_fresh: bool,
        now: Instant,
    ) {
        if self.lhm_local == lhm_local
            && self.sensors_fresh == sensors_fresh
            && self.sensors.ptr_eq(&Arc::downgrade(sensors))
        {
            return;
        }
        self.sensors_fresh = sensors_fresh;
        self.sensors = Arc::downgrade(sensors);
        self.lhm_local = lhm_local;
        let (groups, capability) = if sensors.has_native_sensors() {
            (hwmon::groups(sensors), Capability::Kernel)
        } else {
            (
                super::lhm::groups_with_targets(sensors, lhm_local, &self.targets),
                Capability::LocalMonitor,
            )
        };
        let mut old = std::mem::take(&mut self.entries);
        let mut retain = |source: Source, product: super::Product| {
            if let Some(index) = old.iter().position(|row| row.source == source) {
                return old.swap_remove(index);
            }
            self.next = self.next.wrapping_add(1);
            Entry {
                source,
                view: product.controller(Key(self.next)),
                available_at: now,
                charge_after: now,
                job: None,
            }
        };
        // A live local monitor takes priority over raw USB. Even a second unit of the same model
        // is not queried on a guessed path if an owner is already reporting it.
        for target in &self.targets {
            if !groups.values().any(|(p, _)| p.pair == target.product.pair) {
                let mut row = retain(Source::Hid(target.clone()), target.product);
                row.view.name = target.display_name();
                if let Some((_, until)) =
                    self.read_limits.iter().find(|(device, _)| device == target)
                {
                    row.charge_after = *until;
                }
                self.entries.push(row);
            }
        }
        for (location, (product, readings)) in groups {
            let mut row = retain(Source::Sensor(location), product);
            row.view.capability = capability;
            if sensors_fresh {
                row.view.status = Status::Monitoring;
                row.view.readings = readings.into();
            } else {
                // Keep the existing owner. A stalled worker or a wake-up
                // invalidates its values, not its claim on the device.
                row.view.status =
                    Status::Failed("Waiting for fresh readings from the hardware monitor.");
                row.view.readings = Arc::default();
            }
            self.entries.push(row);
        }
        for row in old {
            if let Some(job) = row.job {
                job.cancel();
                self.retiring.push(job);
            }
        }
    }

    fn record_read(limits: &mut Vec<(Target, Instant)>, entry: &mut Entry, now: Instant) {
        let Source::Hid(target) = &entry.source else {
            return;
        };
        let seconds = match entry.view.capability {
            Capability::Headset => 10,
            Capability::FanSnapshot => 5,
            _ if entry.view.has_charge() => 60,
            _ => return,
        };
        let until = now + Duration::from_secs(seconds);
        limits.retain(|(device, _)| device != target);
        limits.push((target.clone(), until));
        entry.charge_after = until;
        entry.view.charge_ready = false;
    }

    fn start(&mut self, action: Action, env: &Environment<'_>, now: Instant) -> Result<()> {
        let key = match &action {
            Action::Read(key) | Action::Apply(key, _) | Action::Switch(key, _) => *key,
            Action::Stop(_) => return Ok(()),
        };
        if !self.retiring.is_empty() {
            return Err("A previous USB session is still closing.");
        }
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.view.key == key)
            .ok_or("That device has changed. Select it again.")?;
        if let Some(message) = entry.restriction(env) {
            return Err(message);
        }
        if entry.waiting_for_owner(env) {
            return Err("Waiting for OpenRGB to finish discovery.");
        }
        if entry.job.is_some() || now < entry.available_at {
            return Err(
                if entry.view.has_charge() && matches!(action, Action::Read(_)) {
                    "Allow one minute between battery requests."
                } else {
                    "Wait for the previous USB operation to finish."
                },
            );
        }
        let Source::Hid(target) = &entry.source else {
            return Err("A local service already monitors this device.");
        };
        match &action {
            Action::Apply(_, _) if !env.lights_on => {
                return Err("Turn on lighting before applying a colour.");
            }
            Action::Apply(_, lights) => output::validate(target.product, lights)?,
            Action::Switch(_, _)
                if env.lights_on && target.product.protocol == Protocol::Katana => {}
            Action::Read(_) if now < entry.charge_after => {
                return Err(if entry.view.has_charge() {
                    "Allow one minute between battery requests."
                } else {
                    "Wait a few seconds before requesting another reading."
                });
            }
            Action::Read(_) if entry.view.has_charge() => (),
            Action::Read(_)
                if matches!(
                    entry.view.capability,
                    Capability::Query
                        | Capability::Passive
                        | Capability::Headset
                        | Capability::FanSnapshot
                ) => {}
            _ => return Err("This operation is unavailable on the selected device."),
        }
        if cfg!(test) || crate::engine::hardware_output_disabled() {
            return Err("USB sessions are disabled.");
        }
        let reading = matches!(action, Action::Read(_));
        entry.job = Some(Job::start(target.clone(), action, now, env.peer)?);
        if reading {
            Self::record_read(&mut self.read_limits, entry, now);
        }
        entry.view.status = Status::Connecting;
        entry.view.readings = Arc::default();
        Ok(())
    }

    pub fn tick(&mut self, env: Environment<'_>, now: Instant) -> Option<&'static str> {
        self.retiring.retain(|job| !job.worker.is_finished());
        self.read_limits.retain(|(_, until)| now < *until);
        self.rebuild(env.sensors, env.lhm_local, env.sensors_fresh, now);
        for entry in &mut self.entries {
            if let Some(reason) = entry.restriction(&env) {
                entry.stop(Status::Blocked(reason));
            } else if matches!(entry.view.status, Status::Blocked(_)) {
                entry.view.status = Status::Available;
            }
            entry.poll(now);
            entry.view.charge_ready = now >= entry.charge_after;
            entry.view.checking_owner = entry.waiting_for_owner(&env);
            if matches!(
                entry.view.status,
                Status::BatterySample
                    | Status::CachedBatterySample
                    | Status::HeadsetSample
                    | Status::FanSample
            ) && entry.view.charge_ready
                && now >= entry.available_at
                && entry.job.is_none()
            {
                entry.view.status = Status::Available;
                entry.view.readings = Arc::default();
            }
        }
        let error = self
            .request
            .take()
            .and_then(|action| self.start(action, &env, now).err());
        // Hide a discovery hint as soon as the existing local SDK owner
        // supplies the real controller. A remote server cannot claim it.
        let visible = self.entries.iter().map(|r| &r.view).filter(|device| {
            device.capability != Capability::Bridge
                || !env
                    .sdk
                    .iter()
                    .any(|meta| !meta.remote_sdk && meta.usb_vid_pid == Some(device.usb))
        });
        if !visible.clone().eq(self.snapshot.iter()) {
            self.snapshot = Arc::new(visible.cloned().collect());
        }
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lighting_usb::{Light, Reading};

    const TT: (u16, u16) = (0x264a, 0x232e);

    fn env(snapshot: &Arc<SensorSnapshot>) -> Environment<'_> {
        Environment {
            blocked: false,
            lights_on: true,
            lhm_local: false,
            sensors_fresh: true,
            sdk_pending: false,
            peer: None,
            sdk: &[],
            conflicts: &[],
            sensors: snapshot,
        }
    }

    #[test]
    fn read_throttle_survives_rescan_but_consent_and_samples_do_not() {
        let mut service = Service::default();
        let now = Instant::now();
        let snapshot = Arc::new(SensorSnapshot::default());
        let target = Target::fixture((0x03f0, 0x028e), "receiver");
        service.discover(std::slice::from_ref(&target));
        service.tick(env(&snapshot), now);
        let key = service.snapshot[0].key;
        for (capability, seconds) in [
            (Capability::Headset, 10),
            (Capability::FanSnapshot, 5),
            (Capability::MouseCharge, 60),
        ] {
            let entry = &mut service.entries[0];
            entry.view.capability = capability;
            Service::record_read(&mut service.read_limits, entry, now);
            assert_eq!(service.read_limits.len(), 1);
            assert_eq!(entry.charge_after, now + Duration::from_secs(seconds));
        }
        service.clear();
        service.discover(std::slice::from_ref(&target));
        service.tick(env(&snapshot), now + Duration::from_secs(59));
        assert_ne!(service.snapshot[0].key, key);
        assert!(service.snapshot[0].readings.is_empty());
        assert!(!service.snapshot[0].charge_ready);
        service.tick(env(&snapshot), now + Duration::from_secs(60));
        assert!(service.snapshot[0].charge_ready && service.read_limits.is_empty());
    }

    fn sdk(pair: Option<(u16, u16)>, remote_sdk: bool) -> OpenRgbControllerMeta {
        OpenRgbControllerMeta {
            index: 0,
            device_type: 0,
            name: "unrelated".into(),
            slug: String::new(),
            vendor: String::new(),
            description: String::new(),
            version: String::new(),
            serial: String::new(),
            location: String::new(),
            location_key: String::new(),
            led_count: 0,
            zones: vec![],
            active_mode: 0,
            direct_mode_index: None,
            has_direct_mode: false,
            usb_vid_pid: pair,
            remote_sdk,
            link: Default::default(),
        }
    }

    // An idle worker never opens a device. Stop and teardown must still wake
    // and revoke it, even when a late update has already entered the queue.
    fn worker(
        entry: &mut Entry,
        now: Instant,
    ) -> (Arc<AtomicBool>, mpsc::SyncSender<transport::Update>) {
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let worker = std::thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                std::thread::park_timeout(Duration::from_secs(2));
            }
        });
        let (tx, rx) = mpsc::sync_channel(4);
        entry.job = Some(Job {
            lease: Arc::new(transport::Lease::new(now)),
            writes_color: false,
            rx,
            cancelled: cancelled.clone(),
            worker,
            last_update: now,
        });
        entry.view.status = Status::Connecting;
        (cancelled, tx)
    }

    fn sample() -> transport::Update {
        transport::Update(
            Instant::now(),
            Status::Monitoring,
            vec![Reading {
                label: "Fan",
                unit: "rpm",
                value: 900.0,
            }],
        )
    }

    fn apply(key: Key) -> Action {
        Action::Apply(
            key,
            vec![Light {
                port: 0,
                fans: 1,
                rgb: [5, 9, 13],
            }],
        )
    }

    #[test]
    fn enumeration_never_opens_and_identical_rescans_revoke_selection() {
        let now = Instant::now();
        let snap = Arc::default();
        let targets = [Target::fixture(TT, "one")];
        let mut s = Service::default();
        s.discover(&targets);
        assert!(s.tick(env(&snap), now).is_none());
        let before = Arc::clone(&s.snapshot);
        let old = before[0].key;
        assert_eq!(before[0].status, Status::Available);
        assert!(s.entries[0].job.is_none());
        s.discover(&targets);
        s.tick(env(&snap), now);
        assert!(Arc::ptr_eq(&before, &s.snapshot));
        s.command(apply(old));
        s.clear();
        assert!(s.snapshot.is_empty());
        s.discover(&targets);
        assert!(s.tick(env(&snap), now).is_none());
        let new = s.snapshot[0].key;
        assert_ne!(old, new);
        assert!(
            s.start(apply(old), &env(&snap), now)
                .unwrap_err()
                .contains("changed")
        );
        s.pause();
        s.tick(env(&snap), now);
        assert_ne!(s.snapshot[0].key, new);
        s.discover(&[]);
        s.tick(env(&snap), now);
        assert!(s.snapshot.is_empty());
    }

    #[test]
    fn stale_keys_wrong_actions_and_out_of_bounds_requests_cannot_open_io() {
        let mut s = Service::default();
        let now = Instant::now();
        let snap = Arc::default();
        s.discover(&[
            Target::fixture(TT, "a"),
            Target::fixture((0x0c70, 0xf00f), "b"),
            Target::fixture((0x3904, 0xf001), "c"),
        ]);
        s.tick(env(&snap), now);
        assert!(matches!(s.snapshot[1].status, Status::Blocked(_)));
        let light = s.snapshot[0].key;
        assert!(s.start(Action::Read(light), &env(&snap), now).is_err());
        assert!(
            s.start(Action::Switch(light, false), &env(&snap), now)
                .is_err()
        );
        assert!(
            s.start(Action::Apply(light, vec![]), &env(&snap), now)
                .is_err()
        );
        for key in [s.snapshot[1].key, s.snapshot[2].key, Key(u64::MAX)] {
            assert!(s.start(apply(key), &env(&snap), now).is_err());
        }
        // Even a well-formed action cannot open any hardware in a unit test.
        assert_eq!(
            s.start(apply(light), &env(&snap), now),
            Err("USB sessions are disabled.")
        );
        assert!(s.entries.iter().all(|e| e.job.is_none()));
    }

    #[test]
    fn local_ownership_trumps_an_action_queued_earlier_in_the_same_tick() {
        let mut s = Service::default();
        let now = Instant::now();
        let snap = Arc::default();
        s.discover(&[Target::fixture(TT, "/dev/hidraw77")]);
        s.tick(env(&snap), now);
        let key = s.snapshot[0].key;
        let mut path = sdk(None, false);
        path.location = "HID: /dev/hidraw77".into();
        let mut vendor = sdk(None, false);
        vendor.vendor = "Thermaltake".into();
        for owned in [sdk(Some(TT), false), path, vendor] {
            s.command(apply(key));
            assert!(
                s.tick(
                    Environment {
                        sdk: &[owned],
                        ..env(&snap)
                    },
                    now
                )
                .unwrap()
                .contains("OpenRGB")
            );
            assert!(matches!(s.snapshot[0].status, Status::Blocked(_)));
        }
        for other in [sdk(Some(TT), true), sdk(Some((0x264a, 0x232d)), false)] {
            s.tick(
                Environment {
                    sdk: &[other],
                    ..env(&snap)
                },
                now,
            );
            assert_eq!(s.snapshot[0].status, Status::Available);
        }
        let app = ConflictingApp {
            name: "SignalRGB".into(),
            conflicts_with: String::new(),
            exes: vec![],
            is_service: false,
        };
        for environment in [
            Environment {
                blocked: true,
                ..env(&snap)
            },
            Environment {
                lights_on: false,
                ..env(&snap)
            },
            Environment {
                conflicts: &[app],
                ..env(&snap)
            },
        ] {
            s.tick(environment, now);
            assert!(matches!(s.snapshot[0].status, Status::Blocked(_)));
        }
        s.tick(env(&snap), now);
        assert_eq!(s.snapshot[0].status, Status::Available);
        assert!(s.entries[0].job.is_none());
    }

    #[test]
    fn queued_starts_do_not_silently_disappear_on_an_unrelated_stop() {
        let mut service = Service::default();
        assert_eq!(service.command(apply(Key(1))), None);
        service.command(Action::Stop(Key(2)));
        assert_eq!(service.request, Some(apply(Key(1))));
        assert!(
            service
                .command(Action::Read(Key(2)))
                .unwrap()
                .contains("queued")
        );
        assert_eq!(service.request, Some(apply(Key(1))));
        service.command(Action::Stop(Key(1)));
        assert!(service.request.is_none());
        service.command(Action::Read(Key(3)));
        service.command(Action::Stop(Key(3)));
        assert!(service.request.is_none());
    }

    #[test]
    fn normal_discovery_retries_leave_idle_states_alone_but_block_new_starts() {
        let now = Instant::now();
        let snap = Arc::default();
        let mut s = Service::default();
        s.discover(&[Target::fixture(TT, "one")]);
        s.tick(env(&snap), now);
        let key = s.snapshot[0].key;
        let pending = || Environment {
            sdk_pending: true,
            ..env(&snap)
        };
        for status in [Status::Available, Status::Sent, Status::Failed("test")] {
            s.entries[0].view.status = status;
            s.command(apply(key));
            assert!(s.tick(pending(), now).unwrap().contains("OpenRGB"));
            assert!(s.snapshot[0].checking_owner);
            assert_eq!(s.snapshot[0].status, status);
            assert_eq!(s.snapshot[0].key, key);
        }
        let (cancelled, _) = worker(&mut s.entries[0], now);
        s.tick(pending(), now);
        assert!(cancelled.load(Ordering::Acquire));
        assert!(matches!(s.snapshot[0].status, Status::Blocked(_)));
    }

    #[test]
    fn a_stalled_local_monitor_cannot_publish_stale_data_or_grant_raw_access() {
        let bytes=br#"{"Text":"PC","Children":[{"Text":"controller","HardwareId":"/usbhid/3904/f001/example","Children":[{"SensorId":"/usbhid/3904/f001/example/fan/1","Type":"Fan","Text":"fan","Value":"975 RPM"}]}]}"#;
        let mut snapshot = crate::sensors::parse_lhm_bytes(bytes).unwrap();
        snapshot.online = true;
        snapshot.lhm_connected = true;
        let snap = Arc::new(snapshot);
        let now = Instant::now();
        let mut s = Service::default();
        s.discover(&[Target::fixture((0x3904, 0xf001), "one")]);
        for fresh in [true, false, true, false] {
            let local = || Environment {
                lhm_local: true,
                sensors_fresh: fresh,
                ..env(&snap)
            };
            s.tick(local(), now);
            assert_eq!(s.snapshot.len(), 1);
            let row = &s.snapshot[0];
            assert_eq!(row.capability, Capability::LocalMonitor);
            assert_eq!(row.status == Status::Monitoring, fresh);
            assert_eq!(row.readings.is_empty(), !fresh);
            assert!(
                s.start(Action::Read(row.key), &local(), now)
                    .unwrap_err()
                    .contains("already monitors")
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn lights_off_keeps_a_chroma_charge_read_but_stops_its_colour_write() {
        for writes_color in [true, false] {
            let mut s = Service::default();
            let now = Instant::now();
            let snap = Arc::default();
            s.discover(&[Target::fixture((0x1532, 0x00c7), "one")]);
            s.tick(env(&snap), now);
            let (cancelled, tx) = worker(&mut s.entries[0], now);
            s.entries[0].job.as_mut().unwrap().writes_color = writes_color;
            tx.send(transport::Update(
                now,
                Status::BatterySample,
                vec![Reading {
                    label: "Battery",
                    unit: "%",
                    value: 56.,
                }],
            ))
            .unwrap();
            s.tick(
                Environment {
                    lights_on: false,
                    ..env(&snap)
                },
                now,
            );
            assert_eq!(cancelled.load(Ordering::Acquire), writes_color);
            assert_eq!(s.snapshot[0].readings.is_empty(), writes_color);
            assert_eq!(s.snapshot[0].status == Status::BatterySample, !writes_color);
        }
    }

    #[test]
    fn setup_revokes_queued_and_live_workers_and_waits_for_os_exit() {
        let now = Instant::now();
        let snap = Arc::default();
        let mut s = Service::default();
        s.discover(&[Target::fixture(TT, "one")]);
        s.tick(env(&snap), now);
        let key = s.entries[0].view.key;
        let (cancelled, _) = worker(&mut s.entries[0], now);
        let job = s.entries[0].job.as_mut().unwrap();
        let (done, wait) = mpsc::channel();
        let previous = std::mem::replace(
            &mut job.worker,
            std::thread::spawn(move || {
                let _ = wait.recv();
            }),
        );
        s.command(apply(key));
        assert!(!s.prepare_setup());
        assert!(cancelled.load(Ordering::Acquire));
        assert!(s.request.is_none());
        assert!(s.snapshot.is_empty());
        previous.thread().unpark();
        previous.join().unwrap();
        done.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !s.prepare_setup() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_one_sided_heartbeat_cannot_extend_a_stalled_session() {
        let now = Instant::now();
        let lease = transport::Lease::new(now);
        assert!(lease.renew(now + Duration::from_secs(4)));
        assert!(lease.progress(now + Duration::from_secs(4)));
        assert!(lease.live(now + Duration::from_secs(9)));
        assert!(!lease.live(now + Duration::from_secs(10)));
        assert!(!lease.renew(now + Duration::from_secs(11)));
        let snap = Arc::default();
        let mut s = Service::default();
        s.discover(&[Target::fixture(TT, "one")]);
        s.tick(env(&snap), now);
        let (cancelled, tx) = worker(&mut s.entries[0], now);
        // The engine polled, but the worker's buffered result has aged out.
        s.tick(env(&snap), now + Duration::from_secs(4));
        tx.send(transport::Update(now, Status::Monitoring, vec![]))
            .unwrap();
        s.tick(env(&snap), now + Duration::from_secs(7));
        assert!(cancelled.load(Ordering::Acquire));
        assert!(matches!(s.snapshot[0].status, Status::Failed(_)));
    }

    #[test]
    fn a_recent_engine_tick_cannot_authorize_a_late_first_transfer() {
        let now = Instant::now();
        let lease = transport::Lease::new(now);
        assert!(lease.renew(now + Duration::from_millis(5900)));
        assert!(!lease.live(now + Duration::from_millis(6050)));
        assert!(!lease.progress(now + Duration::from_millis(6050)));
        let snap = Arc::default();
        let mut s = Service::default();
        s.discover(&[Target::fixture(TT, "one")]);
        s.tick(env(&snap), now);
        let (cancelled, tx) = worker(&mut s.entries[0], now);
        s.tick(env(&snap), now + Duration::from_millis(5900));
        tx.send(transport::Update(
            now + Duration::from_millis(6060),
            Status::Sent,
            vec![],
        ))
        .unwrap();
        s.tick(env(&snap), now + Duration::from_millis(6150));
        assert!(cancelled.load(Ordering::Acquire));
        assert!(matches!(s.snapshot[0].status, Status::Failed(_)));
    }

    #[test]
    fn stop_timeout_and_takeover_cannot_revive_late_readings() {
        for reason in 0..4 {
            let now = Instant::now();
            let snap = Arc::default();
            let mut s = Service::default();
            s.discover(&[Target::fixture(TT, "one")]);
            s.tick(env(&snap), now);
            let key = s.snapshot[0].key;
            let (cancelled, tx) = worker(&mut s.entries[0], now);
            tx.send(sample()).unwrap();
            s.tick(env(&snap), now);
            assert_eq!(s.snapshot[0].readings.len(), 1);
            tx.send(sample()).unwrap();
            match reason {
                0 => {
                    s.command(Action::Stop(key));
                    s.tick(env(&snap), now);
                    assert_eq!(s.snapshot[0].status, Status::Stopped);
                }
                1 => {
                    s.tick(env(&snap), now + Duration::from_secs(7));
                    assert!(matches!(s.snapshot[0].status, Status::Failed(_)));
                }
                2 => {
                    s.tick(
                        Environment {
                            sdk: &[sdk(Some(TT), false)],
                            ..env(&snap)
                        },
                        now,
                    );
                    assert!(matches!(s.snapshot[0].status, Status::Blocked(_)));
                }
                _ => {
                    s.clear();
                    assert!(s.snapshot.is_empty());
                }
            }
            assert!(cancelled.load(Ordering::Acquire));
            s.tick(env(&snap), now + Duration::from_secs(8));
            assert!(
                s.snapshot
                    .iter()
                    .all(|r| r.readings.is_empty() && !r.status.active())
            );
        }
    }
}
