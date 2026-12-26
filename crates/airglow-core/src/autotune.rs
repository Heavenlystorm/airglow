//! Fan auto-tune: measures how the fans and the rig actually behave and proposes a quiet curve.
//!
//! A run has two stages, driven by [`FanTune::tick`] from the engine loop:
//!
//! 1. **RPM sweep** (idle, ~2 min). Every fan channel that reports RPM steps from 100 % down to
//!    the app-wide floor ([`MIN_FAN_DUTY`]). A fan that stops is stepped back up until it spins
//!    again. The result is a per-channel RPM table, stall and restart points, and a safe floor
//!    for the whole curve.
//! 2. **Thermal steps** (under the user's own load, ~10–15 min). Airglow waits until CPU + GPU
//!    power shows a load, then holds every curve-controlled fan at a series of speeds until the
//!    curve's temperature settles. The "knee" is the lowest speed above which another +10 %
//!    buys less than [`KNEE_GAIN_C`].
//!
//! The proposed curve runs at the floor when idle, reaches the knee at the temperature measured
//! there under load, and ramps to 100 % before the 90 °C safety override. Nothing here touches
//! the config: the engine only overrides fan targets while a run is active, so stopping a run
//! (finished, cancelled or aborted) releases its test targets. Physical RPM cannot be
//! confirmed when the controller is offline.
//!
//! The run stops by itself at [`ABORT_TEMP_C`], when sensor readings stop, or when a tested fan
//! stops spinning during the thermal stage. If the load goes away mid-run it pauses and gives up
//! after [`PAUSE_MAX`].

use std::time::{Duration, Instant};

use crate::config::{CurvePoint, MIN_FAN_DUTY};

/// Duties of the RPM sweep, high to low.
pub const SWEEP_STEPS: [u8; 9] = [100, 80, 60, 50, 40, 35, 30, 25, 20];
/// Duties of the thermal stage, high to low (the measured floor is appended when lower).
pub const THERMAL_STEPS: [u8; 5] = [100, 80, 65, 50, 40];
/// Core CPU/GPU temperature (°C) at which a run stops: 3 °C below the 95 °C core emergency override.
pub const ABORT_TEMP_C: f32 = 92.0;
/// GPU hotspot temperature (°C) at which a run stops: 5 °C below the 108 °C hotspot override.
pub const ABORT_HOTSPOT_TEMP_C: f32 = 103.0;
/// Coolant temperature (°C) at which a run stops: 5 °C below the 55 °C liquid override.
pub const ABORT_LIQUID_TEMP_C: f32 = 50.0;
/// A step of +10 % fan speed must lower the load temperature by at least this much to count.
pub const KNEE_GAIN_C: f32 = 1.0;
/// Speed a fan is parked at once its stall and restart points are known.
const PARK_DUTY: u8 = 60;
/// Idle measurement before anything changes.
const BASELINE: Duration = Duration::from_secs(10);
/// Ignore RPM samples taken immediately after a duty change so in-flight polls from the previous
/// duty cannot contaminate the new step's settling window.
const SWEEP_SAMPLE_DELAY: Duration = Duration::from_secs(2);
const SWEEP_MIN_SETTLE: Duration = Duration::from_secs(5);
const SWEEP_MAX_SETTLE: Duration = Duration::from_secs(14);
/// RPM counts as settled when the last readings are within this fraction of their mean.
const RPM_STABLE_FRAC: f32 = 0.04;
const RPM_SETTLE_READINGS: usize = 3;
const THERMAL_MIN_SETTLE: Duration = Duration::from_secs(90);
const THERMAL_MAX_SETTLE: Duration = Duration::from_secs(240);
/// The temperature is steady when it moved less than this over [`THERMAL_WINDOW`].
const THERMAL_STEADY_C_PER_MIN: f32 = 0.5;
const THERMAL_WINDOW: Duration = Duration::from_secs(60);
/// The recorded temperature of a step is the mean over this final stretch.
const THERMAL_RECORD: Duration = Duration::from_secs(30);
/// Load must hold (or be gone) this long before Airglow acts on it.
const LOAD_CONFIRM: Duration = Duration::from_secs(10);
/// Extra CPU + GPU power over idle that counts as "under load".
const LOAD_DELTA_W: f32 = 40.0;
/// Extra CPU/GPU utilisation (%) over idle that counts as load when power is not reported.
const LOAD_DELTA_PCT: f32 = 30.0;
const LOAD_WAIT_MAX: Duration = Duration::from_secs(10 * 60);
pub const PAUSE_MAX: Duration = Duration::from_secs(5 * 60);

/// A fan channel the sweep can test: it reports RPM, so a stall is visible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TuneChannelSpec {
    pub id: String,
    pub name: String,
}

/// What the engine measured this tick.
#[derive(Debug, Clone, Default)]
pub struct TuneInputs {
    /// New sensor data arrived this tick (only then are readings sampled).
    pub fresh: bool,
    /// Sensors are connected and current.
    pub sensors_ok: bool,
    /// The temperature the fan curve follows.
    pub fan_temp: Option<f32>,
    /// Hottest of CPU, GPU and GPU hotspot.
    pub hottest: Option<f32>,
    /// CPU + GPU package power.
    pub power_w: Option<f32>,
    /// Higher of CPU and GPU utilisation (%).
    pub load_pct: Option<f32>,
    /// RPM per tested channel id (`None` = no reading this tick).
    pub rpms: Vec<(String, Option<u16>)>,
}

/// Fan targets a running tune imposes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TuneDuties {
    /// Stage 1: a duty per tested channel id.
    pub per_channel: Vec<(String, u8)>,
    /// Stage 2: one duty for every curve-controlled fan.
    pub all_curve: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FanTuneStage {
    #[default]
    Idle,
    Baseline,
    Sweep,
    WaitLoad,
    Thermal,
    Paused,
    Done,
    Stopped,
}

impl FanTuneStage {
    pub fn is_running(self) -> bool {
        !matches!(self, Self::Idle | Self::Done | Self::Stopped)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChannelTuneResult {
    pub id: String,
    pub name: String,
    /// Settled RPM at each tested duty, in test order (high to low).
    pub rpm_by_duty: Vec<(u8, u16)>,
    /// Highest duty at which the fan stopped.
    pub stall_duty: Option<u8>,
    /// Lowest duty at which it started again after stopping.
    pub restart_duty: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalPoint {
    pub duty: u8,
    pub temp: f32,
    pub power_w: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FanTuneResult {
    pub channels: Vec<ChannelTuneResult>,
    /// Lowest speed the curve may use.
    pub floor: u8,
    pub thermal: Vec<ThermalPoint>,
    /// Speed above which more airflow barely lowers the temperature under load.
    pub knee: u8,
    pub idle_temp: Option<f32>,
    pub curve: Vec<CurvePoint>,
    /// Why the run ended before every step was measured, if it did.
    pub partial: Option<String>,
    /// Curve-controlled channels without RPM readings (not stall-tested).
    pub untested_channels: usize,
}

/// Everything the UI shows about a run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FanTuneStatus {
    pub stage: FanTuneStage,
    /// 0-based step within the stage, and the number of steps.
    pub step: usize,
    pub steps: usize,
    /// Speed the tested fans are held at right now.
    pub duty: Option<u8>,
    /// One line describing what is happening.
    pub detail: String,
    pub elapsed_s: f32,
    pub step_elapsed_s: f32,
    pub temp: Option<f32>,
    pub power_w: Option<f32>,
    pub live_rpms: Vec<(String, Option<u16>)>,
    pub channels: Vec<ChannelTuneResult>,
    pub thermal: Vec<ThermalPoint>,
    pub result: Option<FanTuneResult>,
    /// Why the run stopped early (Stopped stage).
    pub error: Option<String>,
    /// The result was saved as the "tuned" curve.
    pub saved_curve: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChanState {
    Sweeping,
    /// Stalled; trying this duty to see whether it starts again.
    Restarting(u8),
    Parked,
}

#[derive(Debug, Clone)]
struct Chan {
    res: ChannelTuneResult,
    state: ChanState,
    duty: u8,
    readings: Vec<u16>,
    last_rpm: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Baseline,
    Sweep { idx: usize },
    WaitLoad { since: Instant },
    Thermal { idx: usize },
    Paused { idx: usize, since: Instant },
    Done,
    Stopped,
}

/// One auto-tune run. Create with [`FanTune::start`], then call [`FanTune::tick`] every engine
/// tick and apply [`FanTune::duties`] while [`FanTune::is_running`].
#[derive(Debug, Clone)]
pub struct FanTune {
    phase: Phase,
    started: Instant,
    phase_started: Instant,
    step_started: Instant,
    chans: Vec<Chan>,
    untested: usize,
    temp_source: crate::config::TempSource,
    idle_temps: Vec<f32>,
    idle_power_samples: Vec<f32>,
    idle_pct_samples: Vec<f32>,
    idle_temp: Option<f32>,
    idle_power: Option<f32>,
    idle_pct: Option<f32>,
    /// Idle and reference (under load) values of the active load meter (power or utilisation).
    idle_level: Option<f32>,
    ref_level: Option<f32>,
    uses_power: bool,
    forced_start: bool,
    /// Since when the load condition (present in WaitLoad, gone in Thermal) has held.
    load_edge: Option<Instant>,
    min_duty: u8,
    sweep_steps: Vec<u8>,
    floor: u8,
    thermal_steps: Vec<u8>,
    window: Vec<(Instant, f32, Option<f32>)>,
    thermal: Vec<ThermalPoint>,
    result: Option<FanTuneResult>,
    error: Option<String>,
    last_temp: Option<f32>,
    last_power: Option<f32>,
    last_load_pct: Option<f32>,
    now: Instant,
    pub saved_curve: bool,
}

fn mean(v: &[f32]) -> Option<f32> {
    (!v.is_empty()).then(|| v.iter().sum::<f32>() / v.len() as f32)
}

fn median(v: &[f32]) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_by(f32::total_cmp);
    Some(s[s.len() / 2])
}

fn round_up_5(v: u8) -> u8 {
    (v.div_ceil(5) * 5).min(100)
}

fn sweep_steps_for_floor(min_duty: u8) -> Vec<u8> {
    let floor = min_duty.min(MIN_FAN_DUTY);
    let mut steps = SWEEP_STEPS.to_vec();
    for &extra in &[15u8, 10, 5] {
        if extra >= floor {
            steps.push(extra);
        }
    }
    let min_spinning = floor.max(5);
    if steps.last().copied().is_none_or(|last| last > min_spinning) {
        steps.push(min_spinning);
    }
    steps
}

/// Checks per-component thermal abort limits on a full sensor snapshot.
/// Returns `Some((measured_temp, limit_temp, component_label))` when a component exceeds its limit.
pub fn check_thermal_abort(
    sensors: &crate::sensors::SensorSnapshot,
) -> Option<(f32, f32, &'static str)> {
    if let Some(t) = sensors.cpu_temp
        && t >= ABORT_TEMP_C
    {
        return Some((t, ABORT_TEMP_C, "CPU"));
    }
    if let Some(t) = sensors.gpu_temp
        && t >= ABORT_TEMP_C
    {
        return Some((t, ABORT_TEMP_C, "GPU"));
    }
    if let Some(t) = sensors.gpu_hotspot
        && t >= ABORT_HOTSPOT_TEMP_C
    {
        return Some((t, ABORT_HOTSPOT_TEMP_C, "GPU hotspot"));
    }
    if let Some(t) = sensors.liquid_temp
        && t >= ABORT_LIQUID_TEMP_C
    {
        return Some((t, ABORT_LIQUID_TEMP_C, "Coolant"));
    }
    None
}

/// Pre-flight check before starting an auto-tune run.
pub fn can_start(
    fan_temp: Option<f32>,
    tested_count: usize,
    untested_count: usize,
) -> Result<(), &'static str> {
    if tested_count == 0 && untested_count == 0 {
        return Err(
            "No curve-controlled fan channels found. Set at least one fan to Curve mode first.",
        );
    }
    if fan_temp.is_none() {
        return Err(
            "The selected temperature sensor is unavailable. Choose an active sensor before auto-tuning.",
        );
    }
    Ok(())
}

/// Computes the minimum RPM across all expected fans on a multi-channel hub (e.g. NZXT RGB & Fan
/// Controller) for stall detection.
///
/// A measured zero is a stall. Missing feedback from any expected fan
/// invalidates the whole sample, even if another port also reports zero.
pub fn hub_min_rpm(expected_fans: &[String], live_rpms: &[(String, u16)]) -> Option<u16> {
    if expected_fans.is_empty() {
        return live_rpms.iter().map(|(_, rpm)| *rpm).min();
    }
    expected_fans.iter().try_fold(u16::MAX, |lowest, name| {
        let (_, rpm) = live_rpms.iter().find(|(n, _)| n == name)?;
        Some(lowest.min(*rpm))
    })
}

impl FanTune {
    /// Starts a run. `tested` are the curve-controlled channels that report RPM; `untested`
    /// counts the curve-controlled ones that do not (they join the thermal stage only).
    pub fn start(tested: Vec<TuneChannelSpec>, untested: usize, now: Instant) -> Self {
        Self::start_with_source(tested, untested, crate::config::TempSource::Max, now)
    }

    /// Starts a run aware of the active [`TempSource`] so coolant-based curves stay safely below
    /// the 55 °C liquid thermal ceiling instead of clamping to CPU/GPU temperatures (80–89 °C).
    pub fn start_with_source(
        tested: Vec<TuneChannelSpec>,
        untested: usize,
        temp_source: crate::config::TempSource,
        now: Instant,
    ) -> Self {
        Self::start_with_source_and_floor(tested, untested, temp_source, MIN_FAN_DUTY, now)
    }

    /// Starts a run aware of both [`TempSource`] and the user's configured `min_duty` (`0..=20%`).
    pub fn start_with_source_and_floor(
        tested: Vec<TuneChannelSpec>,
        untested: usize,
        temp_source: crate::config::TempSource,
        min_duty: u8,
        now: Instant,
    ) -> Self {
        let min_duty = min_duty.min(MIN_FAN_DUTY);
        let sweep_steps = sweep_steps_for_floor(min_duty);
        let initial_duty = sweep_steps.first().copied().unwrap_or(100);
        let chans = tested
            .into_iter()
            .map(|c| Chan {
                res: ChannelTuneResult {
                    id: c.id,
                    name: c.name,
                    ..ChannelTuneResult::default()
                },
                state: ChanState::Sweeping,
                duty: initial_duty,
                readings: Vec::new(),
                last_rpm: None,
            })
            .collect();
        Self {
            phase: Phase::Baseline,
            started: now,
            phase_started: now,
            step_started: now,
            chans,
            untested,
            temp_source,
            idle_temps: Vec::new(),
            idle_power_samples: Vec::new(),
            idle_pct_samples: Vec::new(),
            idle_temp: None,
            idle_power: None,
            idle_pct: None,
            idle_level: None,
            ref_level: None,
            uses_power: true,
            forced_start: false,
            load_edge: None,
            min_duty,
            sweep_steps,
            floor: min_duty.max(5),
            thermal_steps: Vec::new(),
            window: Vec::new(),
            thermal: Vec::new(),
            result: None,
            error: None,
            last_temp: None,
            last_power: None,
            last_load_pct: None,
            now,
            saved_curve: false,
        }
    }

    pub fn is_running(&self) -> bool {
        self.stage().is_running()
    }

    pub fn result(&self) -> Option<&FanTuneResult> {
        self.result.as_ref()
    }

    pub fn stage(&self) -> FanTuneStage {
        match self.phase {
            Phase::Baseline => FanTuneStage::Baseline,
            Phase::Sweep { .. } => FanTuneStage::Sweep,
            Phase::WaitLoad { .. } => FanTuneStage::WaitLoad,
            Phase::Thermal { .. } => FanTuneStage::Thermal,
            Phase::Paused { .. } => FanTuneStage::Paused,
            Phase::Done => FanTuneStage::Done,
            Phase::Stopped => FanTuneStage::Stopped,
        }
    }

    /// Fan targets to apply this tick (empty when the tune does not override anything).
    pub fn duties(&self) -> TuneDuties {
        match self.phase {
            Phase::Sweep { .. } => TuneDuties {
                per_channel: self
                    .chans
                    .iter()
                    .map(|c| (c.res.id.clone(), c.duty))
                    .collect(),
                all_curve: None,
            },
            Phase::Thermal { idx } | Phase::Paused { idx, .. } => TuneDuties {
                per_channel: Vec::new(),
                all_curve: self.thermal_steps.get(idx).copied(),
            },
            _ => TuneDuties::default(),
        }
    }

    /// Zero-allocation duty lookup for a single channel id (or hub), matching [`Self::duties`].
    pub fn duty_for(&self, id: &str) -> Option<u8> {
        match self.phase {
            Phase::Sweep { .. } => self
                .chans
                .iter()
                .find(|c| c.res.id == id)
                .map(|c| c.duty),
            Phase::Thermal { idx } | Phase::Paused { idx, .. } => {
                self.thermal_steps.get(idx).copied()
            }
            _ => None,
        }
    }

    pub fn cancel(&mut self, reason: &str) {
        if self.is_running() {
            self.stop(reason.to_string());
        }
    }

    /// Starts the thermal stage now instead of waiting for the load to be detected.
    pub fn start_load_now(&mut self, now: Instant) {
        if let Phase::WaitLoad { .. } = self.phase {
            self.forced_start = true;
            self.ref_level = self.current_level().or(self.idle_level);
            self.enter_thermal(now);
        }
    }

    fn stop(&mut self, reason: String) {
        self.phase = Phase::Stopped;
        self.error = Some(reason);
    }

    fn current_level(&self) -> Option<f32> {
        if self.uses_power {
            self.last_power
        } else {
            self.last_load_pct
        }
    }

    /// Advances the run. Returns `true` when the status changed (new readings or a new step).
    pub fn tick(&mut self, inp: &TuneInputs, now: Instant) -> bool {
        let abort = inp
            .hottest
            .filter(|&t| t >= ABORT_TEMP_C)
            .map(|t| (t, ABORT_TEMP_C, None));
        self.tick_inner(inp, abort, now)
    }

    /// Advances the run using per-component thermal abort limits from the full [`SensorSnapshot`]
    /// (92 °C CPU/GPU core, 103 °C GPU hotspot, 50 °C coolant) instead of a flat single ceiling.
    pub fn tick_with_sensors(
        &mut self,
        inp: &TuneInputs,
        sensors: &crate::sensors::SensorSnapshot,
        now: Instant,
    ) -> bool {
        let abort = check_thermal_abort(sensors).map(|(t, lim, lbl)| (t, lim, Some(lbl)));
        self.tick_inner(inp, abort, now)
    }

    fn tick_inner(
        &mut self,
        inp: &TuneInputs,
        abort: Option<(f32, f32, Option<&'static str>)>,
        now: Instant,
    ) -> bool {
        self.now = now;
        if !self.is_running() {
            return false;
        }
        if !inp.sensors_ok {
            self.stop(
                "Sensor readings stopped. Check fan speed and reconnect the sensor service before retrying."
                    .into(),
            );
            return true;
        }
        if let Some((t, limit, label)) = abort {
            let msg = match label {
                Some(comp) => format!(
                    "{comp} reached {t:.0} °C (limit {limit:.0} °C). Check cooling before retrying."
                ),
                None => format!(
                    "Stopped at {t:.0} °C (limit {limit:.0} °C). Check cooling before retrying."
                ),
            };
            self.stop(msg);
            self.finish_partial_if_possible();
            return true;
        }
        if !inp.fresh {
            return false;
        }
        if inp.fan_temp.is_none() {
            self.stop(
                "The selected temperature sensor is unavailable. Check fan speed and select a live sensor."
                    .into(),
            );
            self.finish_partial_if_possible();
            return true;
        }
        // Only channels that reported RPM at enrollment are in `chans`.
        // Require a new reading for each one, including during load pauses.
        // Untested headers can still join the thermal stage without a tachometer.
        if let Some(chan) = self.chans.iter().find(|c| {
            !inp.rpms.iter().any(|(id, rpm)| id == &c.res.id && rpm.is_some())
        }) {
            self.stop(format!(
                "Lost RPM feedback from {}. Check the fan before tuning again.",
                chan.res.name
            ));
            return true;
        }
        self.last_temp = inp.fan_temp;
        self.last_power = inp.power_w;
        self.last_load_pct = inp.load_pct;
        let elapsed = now.duration_since(self.step_started);
        let sweeping = matches!(self.phase, Phase::Sweep { .. });
        for (id, rpm) in &inp.rpms {
            if let Some(c) = self.chans.iter_mut().find(|c| &c.res.id == id) {
                c.last_rpm = *rpm;
                let parked = sweeping && c.state == ChanState::Parked;
                if (!sweeping || parked || elapsed >= SWEEP_SAMPLE_DELAY)
                    && let Some(r) = rpm
                {
                    if c.readings.len() == RPM_SETTLE_READINGS {
                        c.readings.remove(0);
                    }
                    c.readings.push(*r);
                }
                // A pause leaves the thermal duty in effect. A parked fan
                // also keeps its duty while another fan changes steps.
                let held_duty = match self.phase {
                    Phase::Sweep { .. } if parked => Some(c.duty),
                    Phase::Thermal { idx } | Phase::Paused { idx, .. }
                        if elapsed >= SWEEP_MAX_SETTLE => self.thermal_steps.get(idx).copied(),
                    _ => None,
                };
                if let Some(duty) = held_duty
                    && c.readings == [0; RPM_SETTLE_READINGS]
                {
                    let msg = format!(
                        "{} stopped spinning at {duty} %. Check that the fan has restarted.",
                        c.res.name
                    );
                    self.stop(msg);
                    return true;
                }
            }
        }
        match self.phase {
            Phase::Baseline => self.tick_baseline(inp, now),
            Phase::Sweep { idx } => self.tick_sweep(idx, inp, now),
            Phase::WaitLoad { since } => self.tick_wait_load(since, inp, now),
            Phase::Thermal { idx } => self.tick_thermal(idx, inp, now),
            Phase::Paused { idx, since } => self.tick_paused(idx, since, inp, now),
            Phase::Done | Phase::Stopped => {}
        }
        true
    }

    fn load_value(&self, inp: &TuneInputs) -> Option<f32> {
        if self.uses_power {
            inp.power_w
        } else {
            inp.load_pct
        }
    }

    fn tick_baseline(&mut self, inp: &TuneInputs, now: Instant) {
        if let Some(t) = inp.fan_temp {
            self.idle_temps.push(t);
        }
        if let Some(p) = inp.power_w {
            self.idle_power_samples.push(p);
        }
        if let Some(pct) = inp.load_pct {
            self.idle_pct_samples.push(pct);
        }
        if now.duration_since(self.phase_started) < BASELINE {
            return;
        }
        self.idle_temp = mean(&self.idle_temps);
        self.idle_power = (self.idle_power_samples.len() >= 3)
            .then(|| median(&self.idle_power_samples))
            .flatten();
        self.idle_pct = median(&self.idle_pct_samples);
        self.uses_power = self.idle_power.is_some();
        self.idle_level = if self.uses_power {
            self.idle_power
        } else {
            self.idle_pct
        };
        self.idle_power_samples.clear();
        self.idle_pct_samples.clear();
        if self.chans.is_empty() {
            // Nothing reports RPM: no stall test is possible, so keep a conservative floor.
            self.floor = 30;
            self.enter_wait_load(now);
        } else {
            for c in &mut self.chans {
                c.readings.clear();
            }
            self.phase = Phase::Sweep { idx: 0 };
            self.phase_started = now;
            self.step_started = now;
        }
    }

    fn tick_sweep(&mut self, idx: usize, _inp: &TuneInputs, now: Instant) {
        let elapsed = now.duration_since(self.step_started);
        if elapsed < SWEEP_MIN_SETTLE {
            return;
        }
        let settled = self.chans.iter().all(|c| {
            if c.state == ChanState::Parked {
                return true;
            }
            let n = c.readings.len();
            if n < RPM_SETTLE_READINGS {
                return false;
            }
            let last = &c.readings[n - RPM_SETTLE_READINGS..];
            let m = last.iter().map(|&r| r as f32).sum::<f32>() / last.len() as f32;
            m < 1.0 || last.iter().all(|&r| (r as f32 - m).abs() <= m * RPM_STABLE_FRAC)
        });
        if !settled && elapsed < SWEEP_MAX_SETTLE {
            return;
        }
        let next_sweep = self.sweep_steps.get(idx + 1).copied();
        for c in &mut self.chans {
            if c.state == ChanState::Parked {
                // Keep its stall history across the other channels' steps.
                continue;
            }
            let n = c.readings.len();
            let last = &c.readings[n.saturating_sub(RPM_SETTLE_READINGS)..];
            let rpm = if last.is_empty() {
                None
            } else {
                Some((last.iter().map(|&r| r as f32).sum::<f32>() / last.len() as f32).round() as u16)
            };
            c.readings.clear();
            match c.state {
                ChanState::Sweeping => {
                    let Some(rpm) = rpm else {
                        self.error = Some(format!("No RPM reading from {}.", c.res.name));
                        continue;
                    };
                    c.res.rpm_by_duty.push((c.duty, rpm));
                    if rpm == 0 {
                        c.res.stall_duty = Some(c.duty);
                        let d = (c.duty + 5).min(100);
                        c.state = ChanState::Restarting(d);
                        c.duty = d;
                    } else if let Some(d) = next_sweep {
                        c.duty = d;
                    } else {
                        c.state = ChanState::Parked;
                        c.duty = PARK_DUTY;
                    }
                }
                ChanState::Restarting(d) => {
                    if rpm.is_some_and(|r| r > 0) {
                        c.res.restart_duty = Some(d);
                        c.state = ChanState::Parked;
                        // Other channels can still be sweeping. Keep this fan
                        // at least at the duty that actually restarted it.
                        c.duty = PARK_DUTY.max(d);
                    } else if d >= 100 {
                        self.error = Some(format!(
                            "{} did not start again even at 100 %. Check the fan.",
                            c.res.name
                        ));
                    } else {
                        let nd = (d + 5).min(100);
                        c.state = ChanState::Restarting(nd);
                        c.duty = nd;
                    }
                }
                ChanState::Parked => {}
            }
        }
        if let Some(err) = self.error.take() {
            self.stop(err);
            return;
        }
        self.step_started = now;
        let next_idx = idx + 1;
        if self.chans.iter().all(|c| c.state == ChanState::Parked) {
            self.floor = self.compute_floor();
            self.enter_wait_load(now);
        } else {
            self.phase = Phase::Sweep {
                idx: next_idx.min(self.sweep_steps.len()),
            };
        }
    }

    fn compute_floor(&self) -> u8 {
        let lowest_tested = self
            .sweep_steps
            .last()
            .copied()
            .unwrap_or(MIN_FAN_DUTY)
            .max(self.min_duty);
        let mut stalled_floor: Option<u8> = None;
        for c in &self.chans {
            if let Some(s) = c.res.stall_duty {
                let f = s.saturating_add(10);
                stalled_floor = Some(stalled_floor.map_or(f, |cur| cur.max(f)));
            }
            if let Some(r) = c.res.restart_duty {
                let f = r.saturating_add(5);
                stalled_floor = Some(stalled_floor.map_or(f, |cur| cur.max(f)));
            }
        }
        match stalled_floor {
            Some(f) => round_up_5(f).max(lowest_tested),
            None => lowest_tested,
        }
    }

    fn enter_wait_load(&mut self, now: Instant) {
        let mut steps: Vec<u8> = THERMAL_STEPS
            .iter()
            .copied()
            .filter(|&d| d > self.floor)
            .collect();
        steps.push(self.floor);
        self.thermal_steps = steps;
        self.phase = Phase::WaitLoad { since: now };
        self.phase_started = now;
        self.load_edge = None;
        self.window.clear();
    }

    fn power_threshold_start(&self) -> Option<f32> {
        let idle_p = self.idle_power?;
        // Desktops (idle >= 35 W) require +40 W; low-TDP laptops/APUs scale down to +15 W.
        let delta = if idle_p < 35.0 {
            idle_p.clamp(15.0, LOAD_DELTA_W)
        } else {
            LOAD_DELTA_W
        };
        Some(idle_p + delta)
    }

    fn pct_threshold_start(&self) -> Option<f32> {
        let idle_pct = self.idle_pct?;
        if idle_pct < 65.0 {
            Some((idle_pct + LOAD_DELTA_PCT).min(85.0))
        } else {
            Some((idle_pct + 15.0).min(95.0))
        }
    }

    fn tick_wait_load(&mut self, since: Instant, inp: &TuneInputs, now: Instant) {
        let power_loaded = match (inp.power_w, self.power_threshold_start()) {
            (Some(p), Some(th)) => p >= th,
            _ => false,
        };
        let pct_loaded = match (inp.load_pct, self.pct_threshold_start()) {
            (Some(pct), Some(th)) => {
                if self.idle_power.is_some() {
                    // When power telemetry is available, require sustained heavy utilisation
                    // (>= 70 %) so desktops don't false-trigger on background spikes while
                    // ultra-low-TDP laptops/APUs still advance cleanly.
                    pct >= th.max(70.0)
                } else {
                    pct >= th
                }
            }
            _ => false,
        };

        let candidate = if power_loaded {
            inp.power_w.map(|v| (true, v))
        } else if pct_loaded {
            inp.load_pct.map(|v| (false, v))
        } else {
            None
        };

        if let Some((use_pwr, level)) = candidate {
            if self.load_edge.is_some() && self.uses_power != use_pwr {
                self.load_edge = None;
                self.window.clear();
            }
            self.uses_power = use_pwr;
            self.idle_level = if use_pwr {
                self.idle_power
            } else {
                self.idle_pct
            };
            let edge = *self.load_edge.get_or_insert(now);
            self.window.push((now, level, None));
            if now.duration_since(edge) >= LOAD_CONFIRM {
                self.ref_level = (!self.window.is_empty())
                    .then(|| self.window.iter().map(|w| w.1).sum::<f32>() / self.window.len() as f32);
                self.enter_thermal(now);
            }
        } else {
            self.load_edge = None;
            self.window.clear();
            if now.duration_since(since) >= LOAD_WAIT_MAX {
                self.stop("No load was detected for 10 minutes. Auto-tune ended.".into());
            }
        }
    }

    fn enter_thermal(&mut self, now: Instant) {
        self.window.clear();
        self.load_edge = None;
        self.phase = Phase::Thermal { idx: 0 };
        self.phase_started = now;
        self.step_started = now;
        for c in &mut self.chans {
            c.readings.clear();
        }
    }

    /// Load counts as gone below the midpoint between idle and the load measured at the start.
    fn load_gone(&self, inp: &TuneInputs) -> bool {
        if self.forced_start {
            return false;
        }
        match (self.load_value(inp), self.idle_level, self.ref_level) {
            (Some(l), Some(idle), Some(r)) if r > idle => l < idle + (r - idle) * 0.5,
            _ => false,
        }
    }

    fn tick_thermal(&mut self, idx: usize, inp: &TuneInputs, now: Instant) {
        if self.load_gone(inp) {
            let edge = *self.load_edge.get_or_insert(now);
            if now.duration_since(edge) >= LOAD_CONFIRM {
                self.phase = Phase::Paused { idx, since: now };
                self.load_edge = None;
                self.window.clear();
                return;
            }
        } else {
            self.load_edge = None;
        }
        if let Some(t) = inp.fan_temp {
            self.window.push((now, t, inp.power_w));
        }
        let keep_from = now.checked_sub(THERMAL_WINDOW + Duration::from_secs(5));
        if let Some(from) = keep_from {
            self.window.retain(|w| w.0 >= from);
        }
        let elapsed = now.duration_since(self.step_started);
        if elapsed < THERMAL_MIN_SETTLE {
            return;
        }
        let steady = self.window_slope_c_per_min().is_some_and(|s| s.abs() < THERMAL_STEADY_C_PER_MIN);
        if !steady && elapsed < THERMAL_MAX_SETTLE {
            return;
        }
        let record_from = now.checked_sub(THERMAL_RECORD);
        let (mut t_sum, mut t_cnt, mut p_sum, mut p_cnt) = (0.0f32, 0usize, 0.0f32, 0usize);
        for w in &self.window {
            if record_from.is_none_or(|f| w.0 >= f) {
                t_sum += w.1;
                t_cnt += 1;
                if let Some(p) = w.2 {
                    p_sum += p;
                    p_cnt += 1;
                }
            }
        }
        if t_cnt > 0
            && let Some(&duty) = self.thermal_steps.get(idx)
        {
            self.thermal.push(ThermalPoint {
                duty,
                temp: t_sum / t_cnt as f32,
                power_w: if p_cnt > 0 {
                    Some(p_sum / p_cnt as f32)
                } else {
                    None
                },
            });
        }
        self.window.clear();
        self.step_started = now;
        if idx + 1 < self.thermal_steps.len() {
            self.phase = Phase::Thermal { idx: idx + 1 };
        } else {
            self.finish(None);
        }
    }

    fn tick_paused(&mut self, idx: usize, since: Instant, inp: &TuneInputs, now: Instant) {
        if self.load_gone(inp) {
            self.load_edge = None;
            if now.duration_since(since) >= PAUSE_MAX {
                self.stop("The load stopped for 5 minutes. Auto-tune ended.".into());
                self.finish_partial_if_possible();
            }
            return;
        }
        let edge = *self.load_edge.get_or_insert(now);
        if now.duration_since(edge) >= LOAD_CONFIRM {
            // Load is back: measure this step again from the start.
            self.load_edge = None;
            self.window.clear();
            self.phase = Phase::Thermal { idx };
            self.step_started = now;
        }
    }

    /// Linear-regression slope of the steady-state window, in °C per minute.
    fn window_slope_c_per_min(&self) -> Option<f32> {
        let first = self.window.first()?.0;
        let last = self.window.last()?.0;
        if last.duration_since(first) < THERMAL_WINDOW - Duration::from_secs(5) {
            return None;
        }
        let mut count = 0usize;
        let mut sum_x = 0.0f32;
        let mut sum_y = 0.0f32;
        for w in &self.window {
            if last.duration_since(w.0) <= THERMAL_WINDOW {
                sum_x += w.0.duration_since(first).as_secs_f32();
                sum_y += w.1;
                count += 1;
            }
        }
        if count < 3 {
            return None;
        }
        let n = count as f32;
        let mx = sum_x / n;
        let my = sum_y / n;
        let mut sxx = 0.0f32;
        let mut sxy = 0.0f32;
        for w in &self.window {
            if last.duration_since(w.0) <= THERMAL_WINDOW {
                let dx = w.0.duration_since(first).as_secs_f32() - mx;
                let dy = w.1 - my;
                sxx += dx * dx;
                sxy += dx * dy;
            }
        }
        if sxx <= f32::EPSILON {
            return None;
        }
        Some(sxy / sxx * 60.0)
    }

    /// After a stop under load, keep a result if at least two thermal steps were measured.
    fn finish_partial_if_possible(&mut self) {
        if self.thermal.len() >= 2 {
            let reason = self.error.clone();
            self.result = Some(self.build_result(reason, true));
        }
    }

    fn finish(&mut self, partial: Option<String>) {
        self.result = Some(self.build_result(partial, false));
        self.phase = Phase::Done;
    }

    fn build_result(&self, partial: Option<String>, stopped_hot: bool) -> FanTuneResult {
        let (knee, knee_temp) = find_knee(&self.thermal, stopped_hot);
        let knee = knee.max(self.floor);
        let curve = build_curve_with_floor(
            self.floor,
            knee,
            knee_temp,
            self.idle_temp,
            self.temp_source,
            self.min_duty,
        );
        FanTuneResult {
            channels: self.chans.iter().map(|c| c.res.clone()).collect(),
            floor: self.floor,
            thermal: self.thermal.clone(),
            knee,
            idle_temp: self.idle_temp,
            curve,
            partial,
            untested_channels: self.untested,
        }
    }

    pub fn status(&self) -> FanTuneStatus {
        let now = self.now;
        let (step, steps, detail) = match self.phase {
            Phase::Baseline => (0, 1, "Measuring idle temperature and power".to_string()),
            Phase::Sweep { idx } => {
                let restart_duty = self.chans.iter().find_map(|c| match c.state {
                    ChanState::Restarting(d) => Some(d),
                    _ => None,
                });
                let sweep_duty = self.sweep_steps.get(idx).copied();
                let d = sweep_duty.or(restart_duty).unwrap_or(self.min_duty);
                let text = match (sweep_duty, restart_duty) {
                    (None, Some(rd)) => {
                        format!("Checking restart speed ({rd} %) for stopped fan")
                    }
                    (Some(_), Some(_)) => {
                        format!("Sweeping fan speed ({d} %) — checking where a stopped fan starts again")
                    }
                    _ => {
                        format!("Sweeping fan speed: {d} %, waiting for RPM to settle")
                    }
                };
                (
                    idx.min(self.sweep_steps.len().saturating_sub(1)),
                    self.sweep_steps.len(),
                    text,
                )
            }
            Phase::WaitLoad { .. } => (
                0,
                1,
                "Start your game or benchmark now. The test continues when the load is detected."
                    .to_string(),
            ),
            Phase::Thermal { idx } => (
                idx,
                self.thermal_steps.len(),
                format!(
                    "Holding fans at {} % until the temperature settles",
                    self.thermal_steps.get(idx).copied().unwrap_or(0)
                ),
            ),
            Phase::Paused { idx, .. } => (
                idx,
                self.thermal_steps.len(),
                "Paused: the load stopped. Start it again to continue (gives up after 5 minutes)."
                    .to_string(),
            ),
            Phase::Done => (0, 0, "Finished".to_string()),
            Phase::Stopped => (0, 0, "Stopped".to_string()),
        };
        let duty = match self.phase {
            Phase::Sweep { idx } => self.sweep_steps.get(idx).copied().or_else(|| {
                self.chans.iter().find_map(|c| match c.state {
                    ChanState::Restarting(d) => Some(d),
                    _ => None,
                })
            }),
            Phase::Thermal { idx } | Phase::Paused { idx, .. } => self.thermal_steps.get(idx).copied(),
            _ => None,
        };
        FanTuneStatus {
            stage: self.stage(),
            step,
            steps,
            duty,
            detail,
            elapsed_s: now.duration_since(self.started).as_secs_f32(),
            step_elapsed_s: now.duration_since(self.step_started).as_secs_f32(),
            temp: self.last_temp,
            power_w: self.last_power,
            live_rpms: self
                .chans
                .iter()
                .map(|c| (c.res.name.clone(), c.last_rpm))
                .collect(),
            channels: self.chans.iter().map(|c| c.res.clone()).collect(),
            thermal: self.thermal.clone(),
            result: self.result.clone(),
            error: self.error.clone(),
            saved_curve: self.saved_curve,
        }
    }
}

/// Walks the thermal steps from the fastest speed down and returns the lowest speed reached
/// while each further step down cost less than [`KNEE_GAIN_C`] per 10 % of speed, with the
/// temperature measured there. After a run stopped for heat, one step of margin is kept.
fn find_knee(points: &[ThermalPoint], stopped_hot: bool) -> (u8, Option<f32>) {
    let mut pts: Vec<ThermalPoint> = points.to_vec();
    pts.sort_by_key(|p| std::cmp::Reverse(p.duty));
    let Some(first) = pts.first() else {
        return (100, None);
    };
    let mut knee_idx = 0;
    for i in 1..pts.len() {
        let hi = pts[i - 1];
        let lo = pts[i];
        let span = (hi.duty.saturating_sub(lo.duty)).max(1) as f32 / 10.0;
        let gain = (lo.temp - hi.temp) / span;
        if gain < KNEE_GAIN_C {
            knee_idx = i;
        } else {
            break;
        }
    }
    if stopped_hot && knee_idx + 1 == pts.len() && knee_idx > 0 {
        knee_idx -= 1;
    }
    let k = pts.get(knee_idx).copied().unwrap_or(*first);
    (k.duty, Some(k.temp))
}

/// Floor at idle, the knee at the load temperature measured there, 100 % before the override.
#[cfg(test)]
fn build_curve(
    floor: u8,
    knee: u8,
    knee_temp: Option<f32>,
    idle_temp: Option<f32>,
    temp_source: crate::config::TempSource,
) -> Vec<CurvePoint> {
    build_curve_with_floor(
        floor,
        knee,
        knee_temp,
        idle_temp,
        temp_source,
        MIN_FAN_DUTY,
    )
}

fn build_curve_with_floor(
    floor: u8,
    knee: u8,
    knee_temp: Option<f32>,
    idle_temp: Option<f32>,
    temp_source: crate::config::TempSource,
    min_duty: u8,
) -> Vec<CurvePoint> {
    let (idle_t, knee_t, top_t) = if temp_source == crate::config::TempSource::Liquid {
        // Coolant safety ceiling is 55 °C (and auto-tune aborts at 50 °C), so keep the
        // liquid curve well inside 20..=50 °C instead of CPU/GPU 40..=89 °C bounds.
        let knee_raw = knee_temp.map_or(38, |t| t.round().clamp(28.0, 45.0) as u8);
        let idle_t = idle_temp
            .map_or(28, |t| (t.round() + 2.0).clamp(22.0, 36.0) as u8)
            .min(knee_raw.saturating_sub(4))
            .max(20);
        let knee_t = knee_raw.max(idle_t + 4).min(45);
        let top_t = (knee_t + 5).clamp(44, 50).max(knee_t + 1);
        (idle_t, knee_t, top_t)
    } else {
        let knee_t = knee_temp.map_or(70, |t| t.round().clamp(40.0, 84.0) as u8);
        let idle_t = idle_temp
            .map_or(40, |t| (t.round() + 3.0).clamp(30.0, 60.0) as u8)
            .min(knee_t.saturating_sub(5))
            .max(25);
        let knee_t = knee_t.max(idle_t + 5);
        let top_t = (knee_t + 5).clamp(80, 89).max(knee_t + 1);
        (idle_t, knee_t, top_t)
    };
    let floor = floor.max(min_duty.min(MIN_FAN_DUTY));
    vec![
        CurvePoint {
            temp: idle_t,
            duty: floor,
        },
        CurvePoint {
            temp: knee_t,
            duty: knee.max(floor),
        },
        CurvePoint {
            temp: top_t,
            duty: 100,
        },
    ]
}


/// A simulated fan and rig, used by the tests and by debug builds to preview the Fans page.
#[cfg(any(test, debug_assertions))]
pub mod sim {
    use super::*;

    /// A fan that stalls below `stall`, restarts from standstill only at `restart` or above,
    /// and a rig whose load temperature drops with airflow until `knee` duty.
    pub struct Rig {
        pub stall: u8,
        pub restart: u8,
        pub spinning: bool,
        pub temp: f32,
        pub idle: bool,
        pub power: f32,
        pub knee: u8,
        pub base_load_temp: f32,
    }

    impl Rig {
        pub fn rpm(&mut self, duty: u8) -> u16 {
            if self.spinning && duty < self.stall {
                self.spinning = false;
            }
            if !self.spinning && duty >= self.restart {
                self.spinning = true;
            }
            if self.spinning {
                (duty as u16) * 15
            } else {
                0
            }
        }

        pub fn target_temp(&self, duty: u8) -> f32 {
            if self.idle {
                return 38.0;
            }
            // 3 °C per 10 % below the knee, 0.3 °C per 10 % above it.
            let d = duty as f32;
            let k = self.knee as f32;
            if d >= k {
                self.base_load_temp + (100.0 - d) / 10.0 * 0.3
            } else {
                self.base_load_temp + (100.0 - k) / 10.0 * 0.3 + (k - d) / 10.0 * 3.0
            }
        }
    }

    impl Default for Rig {
        fn default() -> Self {
            Self {
                stall: 30,
                restart: 40,
                spinning: true,
                temp: 38.0,
                idle: true,
                power: 250.0,
                knee: 50,
                base_load_temp: 66.0,
            }
        }
    }

    /// Runs a whole tune against [`Rig::default`], second by second, with the load starting
    /// after three minutes. Returns the finished run (for UI previews).
    pub fn finished_run(start: Instant) -> FanTune {
        let mut rig = Rig::default();
        let mut tune = FanTune::start(
            vec![TuneChannelSpec {
                id: "fan".into(),
                name: "Fan #2".into(),
            }],
            6,
            start,
        );
        let mut now = start;
        for s in 0..60 * 40 {
            if s == 180 {
                rig.idle = false;
            }
            let d = tune.duties();
            let duty = d
                .all_curve
                .or_else(|| d.per_channel.first().map(|x| x.1))
                .unwrap_or(50);
            let rpm = rig.rpm(duty);
            let target = rig.target_temp(duty);
            rig.temp += (target - rig.temp) * 0.05;
            let inp = TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: Some(rig.temp),
                hottest: Some(rig.temp),
                power_w: Some(if rig.idle { 60.0 } else { rig.power }),
                load_pct: None,
                rpms: vec![("fan".into(), Some(rpm))],
            };
            tune.tick(&inp, now);
            if !tune.is_running() {
                break;
            }
            now += Duration::from_secs(1);
        }
        tune
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::sim::Rig;

    fn run(rig: &mut Rig, tune: &mut FanTune, t0: Instant, secs: u64, mut each: impl FnMut(u64, &mut Rig)) -> Instant {
        let mut now = t0;
        for s in 0..secs {
            each(s, rig);
            let duties = tune.duties();
            let duty = duties
                .all_curve
                .or_else(|| duties.per_channel.first().map(|d| d.1))
                .unwrap_or(50);
            let rpm = rig.rpm(duty);
            let target = rig.target_temp(duty);
            rig.temp += (target - rig.temp) * 0.05;
            let inp = TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: Some(rig.temp),
                hottest: Some(rig.temp),
                power_w: Some(if rig.idle { 60.0 } else { rig.power }),
                load_pct: Some(if rig.idle { 5.0 } else { 90.0 }),
                rpms: vec![("fan".into(), Some(rpm))],
            };
            tune.tick(&inp, now);
            if !tune.is_running() {
                break;
            }
            now += Duration::from_secs(1);
        }
        now
    }

    fn rig() -> Rig {
        Rig::default()
    }

    fn chan() -> Vec<TuneChannelSpec> {
        vec![TuneChannelSpec {
            id: "fan".into(),
            name: "Fan #2".into(),
        }]
    }

    #[test]
    fn full_run_finds_stall_restart_floor_knee_and_builds_a_valid_curve() {
        let mut r = rig();
        let t0 = Instant::now();
        let mut tune = FanTune::start(chan(), 2, t0);
        // Idle for the sweep, then the user starts a game after 3 minutes.
        let end = run(&mut r, &mut tune, t0, 60 * 40, |s, rig| {
            if s == 180 {
                rig.idle = false;
            }
        });
        assert_eq!(tune.stage(), FanTuneStage::Done, "status: {:?}", tune.status());
        let res = tune.result().expect("result");
        let ch = &res.channels[0];
        assert_eq!(ch.stall_duty, Some(25));
        assert_eq!(ch.restart_duty, Some(40));
        assert_eq!(res.floor, 45);
        assert_eq!(res.knee, 50);
        assert_eq!(res.untested_channels, 2);
        let c = &res.curve;
        assert!(c.windows(2).all(|w| w[0].temp < w[1].temp && w[0].duty <= w[1].duty), "{c:?}");
        assert_eq!(c[0].duty, 45);
        assert_eq!(c.last().unwrap().duty, 100);
        assert!(c.last().unwrap().temp < 90);
        assert!(end.duration_since(t0) < Duration::from_secs(40 * 60));
        assert!(tune.duties() == TuneDuties::default(), "finished tune releases the fans");
    }

    #[test]
    fn parked_fan_holds_its_restart_duty_while_another_channel_sweeps() {
        let start = Instant::now();
        let mut channels = chan();
        channels.push(TuneChannelSpec { id: "hub".into(), name: "Hub fans".into() });
        let mut tune = FanTune::start(channels, 0, start);
        let mut fan = Rig { stall: 65, restart: 70, ..rig() };
        let mut hub = rig();
        let mut parked = false;
        for second in 0..120 {
            let duty = tune.duty_for("fan").unwrap_or(100);
            let hub_duty = tune.duty_for("hub").unwrap_or(100);
            let rpm = fan.rpm(duty);
            if tune.chans[0].res.restart_duty.is_some() && tune.stage() == FanTuneStage::Sweep {
                parked = true;
                assert_eq!(duty, 70);
                assert!(rpm > 0);
            }
            let input = TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: Some(40.0),
                hottest: Some(40.0),
                power_w: Some(60.0),
                load_pct: None,
                rpms: vec![("fan".into(), Some(rpm)), ("hub".into(), Some(hub.rpm(hub_duty)))],
            };
            tune.tick(&input, start + Duration::from_secs(second));
            if tune.stage() == FanTuneStage::WaitLoad {
                break;
            }
        }
        assert!(parked);
        assert_eq!(tune.stage(), FanTuneStage::WaitLoad);
        assert_eq!(tune.chans[0].res.stall_duty, Some(60));
        assert_eq!(tune.chans[0].res.restart_duty, Some(70));
        assert_eq!(tune.chans[1].res.restart_duty, Some(40));
    }

    #[test]
    fn stops_at_the_temperature_limit_and_keeps_a_partial_result() {
        let mut r = rig();
        r.base_load_temp = 83.0;
        r.knee = 100; // every step down costs 3 °C: the run will reach 92 °C
        r.stall = 20;
        let t0 = Instant::now();
        let mut tune = FanTune::start(chan(), 0, t0);
        run(&mut r, &mut tune, t0, 60 * 40, |s, rig| {
            if s == 150 {
                rig.idle = false;
            }
        });
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        let st = tune.status();
        assert!(st.error.as_deref().is_some_and(|e| e.contains("92")), "{:?}", st.error);
        let res = tune.result().expect("partial result after two or more steps");
        assert!(res.partial.is_some());
        assert_eq!(res.knee, 100, "no step down was worth it, and one step of margin is kept");
    }

    #[test]
    fn pauses_when_the_load_stops_and_gives_up_after_five_minutes() {
        let mut r = rig();
        let t0 = Instant::now();
        let mut tune = FanTune::start(chan(), 0, t0);
        let mut paused_seen = false;
        run(&mut r, &mut tune, t0, 60 * 30, |s, rig| {
            if s == 150 {
                rig.idle = false;
            }
            if s == 400 {
                rig.idle = true;
            }
        });
        // Re-run to observe the pause explicitly.
        let mut r2 = rig();
        let mut tune2 = FanTune::start(chan(), 0, t0);
        let mut now = t0;
        for s in 0..(60 * 30) {
            if s == 150 {
                r2.idle = false;
            }
            if s == 400 {
                r2.idle = true;
            }
            let d = tune2.duties();
            let duty = d.all_curve.or_else(|| d.per_channel.first().map(|x| x.1)).unwrap_or(50);
            let rpm = r2.rpm(duty);
            let inp = TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: Some(50.0),
                hottest: Some(50.0),
                power_w: Some(if r2.idle { 60.0 } else { 250.0 }),
                load_pct: None,
                rpms: vec![("fan".into(), Some(rpm))],
            };
            tune2.tick(&inp, now);
            paused_seen |= tune2.stage() == FanTuneStage::Paused;
            if !tune2.is_running() {
                break;
            }
            now += Duration::from_secs(1);
        }
        assert!(paused_seen);
        assert_eq!(tune2.stage(), FanTuneStage::Stopped);
        assert!(tune2.status().error.unwrap().contains("5 minutes"));
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
    }

    #[test]
    fn paused_thermal_step_still_stops_on_a_stalled_fan() {
        let start = Instant::now();
        let mut tune = FanTune::start(chan(), 0, start);
        tune.idle_level = Some(50.0);
        tune.ref_level = Some(250.0);
        tune.thermal_steps = vec![65];
        tune.enter_thermal(start);
        let input = TuneInputs {
            fresh: true,
            sensors_ok: true,
            fan_temp: Some(44.0),
            power_w: Some(50.0),
            rpms: vec![("fan".into(), Some(0))],
            ..Default::default()
        };
        // Load vanishes before the step's initial spin-up allowance expires.
        for second in [0, 5, 10] {
            tune.tick(&input, start + Duration::from_secs(second));
        }
        assert_eq!(tune.stage(), FanTuneStage::Paused);
        assert_eq!(tune.duty_for("fan"), Some(65));
        tune.tick(&input, start + SWEEP_MAX_SETTLE);
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert_eq!(tune.duties(), TuneDuties::default());
        assert!(tune.status().error.unwrap().contains("Fan #2 stopped spinning at 65"));
    }

    #[test]
    fn parked_fan_stall_is_detected_across_another_channels_step_change() {
        let start = Instant::now();
        let mut channels = chan();
        channels.push(TuneChannelSpec { id: "hub".into(), name: "Hub fans".into() });
        let mut tune = FanTune::start(channels, 0, start);
        tune.phase = Phase::Sweep { idx: 3 };
        tune.chans[0].state = ChanState::Parked;
        tune.chans[0].duty = 70;
        tune.chans[1].duty = 50;
        let mut input = TuneInputs {
            fresh: true,
            sensors_ok: true,
            fan_temp: Some(44.0),
            rpms: vec![("fan".into(), Some(900)), ("hub".into(), Some(800))],
            ..Default::default()
        };
        tune.tick(&input, start + Duration::from_secs(2));
        input.rpms[0].1 = Some(0);
        for second in [4, 6] {
            tune.tick(&input, start + Duration::from_secs(second));
        }
        assert_eq!(tune.duty_for("hub"), Some(40));
        assert_eq!(tune.duty_for("fan"), Some(70));
        tune.tick(&input, start + Duration::from_secs(8));
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert_eq!(tune.duties(), TuneDuties::default());
        assert!(tune.status().error.unwrap().contains("Fan #2 stopped spinning at 70"));
    }

    #[test]
    fn enrolled_fan_feedback_is_required_through_every_tuning_phase() {
        let start = Instant::now();
        for phase in [
            Phase::Baseline,
            Phase::Sweep { idx: 0 },
            Phase::WaitLoad { since: start },
            Phase::Thermal { idx: 0 },
            Phase::Paused { idx: 0, since: start },
        ] {
            for missing in [None, Some(("fan".to_owned(), None))] {
                let mut tune = FanTune::start(chan(), 1, start);
                tune.phase = phase;
                tune.thermal_steps = vec![65];
                let mut inp = TuneInputs {
                    sensors_ok: true,
                    fan_temp: Some(44.0),
                    rpms: vec![("other".into(), Some(920)), ("untested".into(), None)],
                    ..Default::default()
                };
                // A render tick between polls carries no RPM sample.
                assert!(!tune.tick(&inp, start));
                inp.fresh = true;
                inp.rpms.push(("fan".into(), Some(0)));
                assert!(tune.tick(&inp, start));
                assert!(tune.is_running(), "measured zero in {phase:?}");
                inp.rpms.pop();
                inp.rpms.extend(missing);
                assert!(tune.tick(&inp, start + Duration::from_secs(2)));
                assert_eq!(tune.stage(), FanTuneStage::Stopped, "missing in {phase:?}");
                assert_eq!(tune.duties(), TuneDuties::default());
                assert!(tune.result().is_none());
                let reason = tune.status().error.unwrap();
                assert!(reason.contains("RPM") && reason.contains("Fan #2"));
            }
        }
    }

    #[test]
    fn sensor_loss_and_cancel_stop_the_run_and_release_the_fans() {
        let t0 = Instant::now();
        let mut tune = FanTune::start(chan(), 0, t0);
        let lost = TuneInputs {
            fresh: true,
            sensors_ok: false,
            ..TuneInputs::default()
        };
        tune.tick(&lost, t0);
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert_eq!(tune.duties(), TuneDuties::default());
        assert!(tune.status().error.unwrap().contains("Check fan speed"));

        let mut tune = FanTune::start(chan(), 0, t0);
        tune.cancel("Cancelled.");
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert_eq!(tune.duties(), TuneDuties::default());
    }

    #[test]
    fn knee_and_curve_edge_cases() {
        let p = |duty, temp| ThermalPoint {
            duty,
            temp,
            power_w: None,
        };
        // Airflow barely matters: the knee is the lowest step.
        let flat = [p(100, 60.0), p(80, 60.3), p(65, 60.6), p(50, 61.0), p(40, 61.4)];
        assert_eq!(find_knee(&flat, false).0, 40);
        // Every step matters: stay at full speed.
        let steep = [p(100, 60.0), p(80, 64.0), p(65, 68.0)];
        assert_eq!(find_knee(&steep, false).0, 100);
        let curve = build_curve(20, 100, Some(84.0), Some(70.0), crate::config::TempSource::Max);
        assert!(curve.windows(2).all(|w| w[0].temp < w[1].temp), "{curve:?}");
        assert!(curve.iter().all(|pt| pt.duty >= MIN_FAN_DUTY && pt.temp < 90));
        let no_data = build_curve(30, 30, None, None, crate::config::TempSource::Max);
        assert!(no_data.windows(2).all(|w| w[0].temp < w[1].temp));

        // Coolant-sourced curve must stay strictly below the 55 °C liquid safety override.
        let liquid = build_curve(
            25,
            60,
            Some(37.0),
            Some(29.0),
            crate::config::TempSource::Liquid,
        );
        assert!(liquid.windows(2).all(|w| w[0].temp < w[1].temp), "{liquid:?}");
        assert!(
            liquid.last().unwrap().temp <= 50,
            "liquid curve top temp must stay below 55 C safety limit: {liquid:?}"
        );
        assert!(liquid[0].temp <= 36, "liquid idle temp too high: {liquid:?}");
    }

    #[test]
    fn no_rpm_channels_skip_the_sweep_with_a_conservative_floor() {
        let t0 = Instant::now();
        let mut tune = FanTune::start(Vec::new(), 3, t0);
        let mut now = t0;
        for _ in 0..15 {
            tune.tick(
                &TuneInputs {
                    fresh: true,
                    sensors_ok: true,
                    fan_temp: Some(40.0),
                    hottest: Some(40.0),
                    power_w: Some(50.0),
                    ..TuneInputs::default()
                },
                now,
            );
            now += Duration::from_secs(1);
        }
        assert_eq!(tune.stage(), FanTuneStage::WaitLoad);
        tune.start_load_now(now);
        assert_eq!(tune.stage(), FanTuneStage::Thermal);
        assert_eq!(tune.duties().all_curve, Some(100));
        assert_eq!(tune.thermal_steps.last(), Some(&30));
    }

    #[test]
    fn tick_with_sensors_allows_normal_gpu_hotspot_and_aborts_on_per_component_limits() {
        use crate::sensors::SensorSnapshot;

        let t0 = Instant::now();
        let mut tune = FanTune::start(Vec::new(), 1, t0);
        let inp = TuneInputs {
            fresh: true,
            sensors_ok: true,
            fan_temp: Some(88.0),
            hottest: Some(98.0),
            power_w: Some(180.0),
            load_pct: Some(90.0),
            rpms: Vec::new(),
        };

        // 89 °C CPU + 98 °C GPU hotspot + 42 °C coolant is normal under load and must NOT abort.
        let normal_snap = SensorSnapshot {
            cpu_temp: Some(89.0),
            gpu_temp: Some(78.0),
            gpu_hotspot: Some(98.0),
            liquid_temp: Some(42.0),
            ..Default::default()
        };
        tune.tick_with_sensors(&inp, &normal_snap, t0);
        assert_eq!(tune.stage(), FanTuneStage::Baseline);

        // 103 °C GPU hotspot DOES abort with component label.
        let hotspot_snap = SensorSnapshot {
            cpu_temp: Some(75.0),
            gpu_temp: Some(82.0),
            gpu_hotspot: Some(103.5),
            ..Default::default()
        };
        tune.tick_with_sensors(&inp, &hotspot_snap, t0 + Duration::from_secs(1));
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert!(
            tune.status()
                .error
                .as_deref()
                .is_some_and(|e| e.contains("GPU hotspot") && e.contains("103")),
            "error: {:?}",
            tune.status().error
        );

        // 50 °C coolant aborts even when CPU/GPU are cool.
        let mut tune2 = FanTune::start(Vec::new(), 1, t0);
        let coolant_snap = SensorSnapshot {
            cpu_temp: Some(62.0),
            liquid_temp: Some(50.2),
            ..Default::default()
        };
        tune2.tick_with_sensors(&inp, &coolant_snap, t0);
        assert_eq!(tune2.stage(), FanTuneStage::Stopped);
        assert!(
            tune2
                .status()
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Coolant") && e.contains("50")),
            "error: {:?}",
            tune2.status().error
        );
    }

    #[test]
    fn adaptive_load_detection_handles_low_tdp_laptops_and_baseline_utilization_spikes() {
        let t0 = Instant::now();
        // Scenario 1: 15 W ultrabook (idle 8 W, load 24 W => +16 W swing, well under 40 W desktop threshold)
        let mut laptop = FanTune::start(Vec::new(), 1, t0);
        let mut now = t0;
        for _ in 0..11 {
            laptop.tick(
                &TuneInputs {
                    fresh: true,
                    sensors_ok: true,
                    fan_temp: Some(42.0),
                    hottest: Some(42.0),
                    power_w: Some(8.0),
                    load_pct: Some(6.0),
                    rpms: Vec::new(),
                },
                now,
            );
            now += Duration::from_secs(1);
        }
        assert_eq!(laptop.stage(), FanTuneStage::WaitLoad);
        for _ in 0..12 {
            laptop.tick(
                &TuneInputs {
                    fresh: true,
                    sensors_ok: true,
                    fan_temp: Some(68.0),
                    hottest: Some(68.0),
                    power_w: Some(24.0),
                    load_pct: Some(85.0),
                    rpms: Vec::new(),
                },
                now,
            );
            now += Duration::from_secs(1);
        }
        assert_eq!(laptop.stage(), FanTuneStage::Thermal);

        // Scenario 2: No power sensor + a single 88 % utilization spike on the final baseline tick.
        // Median baseline must stay near 8 % instead of latching 88 % (which made threshold 118 %).
        let mut no_pwr = FanTune::start(Vec::new(), 1, t0);
        now = t0;
        for s in 0..11 {
            let pct = if s == 10 { 88.0 } else { 8.0 };
            no_pwr.tick(
                &TuneInputs {
                    fresh: true,
                    sensors_ok: true,
                    fan_temp: Some(40.0),
                    hottest: Some(40.0),
                    power_w: None,
                    load_pct: Some(pct),
                    rpms: Vec::new(),
                },
                now,
            );
            now += Duration::from_secs(1);
        }
        assert_eq!(no_pwr.stage(), FanTuneStage::WaitLoad);
        for _ in 0..12 {
            no_pwr.tick(
                &TuneInputs {
                    fresh: true,
                    sensors_ok: true,
                    fan_temp: Some(65.0),
                    hottest: Some(65.0),
                    power_w: None,
                    load_pct: Some(75.0),
                    rpms: Vec::new(),
                },
                now,
            );
            now += Duration::from_secs(1);
        }
        assert_eq!(no_pwr.stage(), FanTuneStage::Thermal);
    }

    #[test]
    fn missing_fan_temp_aborts_and_hub_min_rpm_detects_stalled_fans() {
        assert!(can_start(None, 1, 0).is_err());
        assert!(can_start(Some(45.0), 0, 0).is_err());
        assert!(can_start(Some(45.0), 1, 0).is_ok());

        let t0 = Instant::now();
        let mut tune = FanTune::start(chan(), 0, t0);
        tune.tick(
            &TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: None,
                hottest: Some(45.0),
                ..TuneInputs::default()
            },
            t0,
        );
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
        assert!(tune
            .status()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("temperature sensor")));

        let expected = vec!["Fan 1".to_string(), "Fan 2".to_string(), "Fan 3".to_string()];
        // All spinning: returns the minimum non-zero RPM.
        assert_eq!(
            hub_min_rpm(
                &expected,
                &[
                    ("Fan 1".into(), 1200),
                    ("Fan 2".into(), 950),
                    ("Fan 3".into(), 1100),
                ]
            ),
            Some(950)
        );
        // One fan stalls and explicitly reports 0 RPM -> must report Some(0), NOT 1100!
        assert_eq!(
            hub_min_rpm(
                &expected,
                &[
                    ("Fan 1".into(), 1200),
                    ("Fan 2".into(), 0),
                    ("Fan 3".into(), 1100),
                ]
            ),
            Some(0)
        );
        // A missing report is loss of feedback, even if a different fan stopped.
        assert_eq!(
            hub_min_rpm(
                &expected,
                &[("Fan 1".into(), 0), ("Fan 3".into(), 1100)]
            ),
            None
        );
        assert_eq!(hub_min_rpm(&expected, &[]), None);
    }

    #[test]
    fn liquid_source_requires_real_coolant_sensor_and_ignores_cached_fallback_ticks() {
        use crate::config::TempSource;
        use crate::fans::source_temp;
        use crate::sensors::SensorSnapshot;

        // With TempSource::Liquid, missing liquid_temp must fail can_start even if CPU/GPU are present.
        let no_liquid = SensorSnapshot {
            cpu_temp: Some(62.0),
            gpu_temp: Some(54.0),
            liquid_temp: None,
            ..Default::default()
        };
        assert_eq!(source_temp(&no_liquid, TempSource::Liquid), None);
        assert!(can_start(source_temp(&no_liquid, TempSource::Liquid), 1, 0).is_err());

        let t0 = Instant::now();
        let mut tune = FanTune::start(Vec::new(), 1, t0);
        // Cached grace-window fallback ticks (fresh = false) must not advance baseline samples.
        for i in 0..5 {
            tune.tick(
                &TuneInputs {
                    fresh: false,
                    sensors_ok: true,
                    fan_temp: Some(32.0),
                    hottest: Some(55.0),
                    power_w: Some(65.0),
                    load_pct: Some(20.0),
                    rpms: Vec::new(),
                },
                t0 + Duration::from_secs(i),
            );
        }
        assert_eq!(tune.stage(), FanTuneStage::Baseline);

        // If coolant sensor drops mid-tune (fan_temp = None on a fresh tick), tune stops safely.
        tune.tick(
            &TuneInputs {
                fresh: true,
                sensors_ok: true,
                fan_temp: source_temp(&no_liquid, TempSource::Liquid),
                hottest: Some(62.0),
                power_w: Some(65.0),
                load_pct: Some(20.0),
                rpms: Vec::new(),
            },
            t0 + Duration::from_secs(6),
        );
        assert_eq!(tune.stage(), FanTuneStage::Stopped);
    }

    #[test]
    fn custom_sub_20_floor_extends_sweep_steps_and_allows_low_idle_curve() {
        assert_eq!(
            sweep_steps_for_floor(MIN_FAN_DUTY),
            SWEEP_STEPS.to_vec()
        );
        assert_eq!(
            sweep_steps_for_floor(0),
            vec![100, 80, 60, 50, 40, 35, 30, 25, 20, 15, 10, 5]
        );
        assert_eq!(
            sweep_steps_for_floor(12),
            vec![100, 80, 60, 50, 40, 35, 30, 25, 20, 15, 12]
        );
        let curve = build_curve_with_floor(
            10,
            50,
            Some(68.0),
            Some(36.0),
            crate::config::TempSource::Max,
            0,
        );
        assert_eq!(curve[0].duty, 10);
    }
}
