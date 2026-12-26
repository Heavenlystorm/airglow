//! Fan curve math: linear interpolation, source temperature selection, acoustic hysteresis,
//! failsafe, and ramp limiting.

use crate::config::{CurvePoint, MIN_FAN_DUTY, TempSource};
use crate::sensors::SensorSnapshot;

/// Per-component emergency 100% fan override thresholds (°C).
/// Modern AMD/Intel CPUs routinely boost to 90–93 °C and AMD/NVIDIA GPU hotspots
/// sit 15–20 °C above core, so component-specific limits prevent false 100% blasts
/// while catching genuine thermal emergencies (including coolant overheat).
pub const SAFETY_CORE_TEMP_C: f32 = 95.0;
pub const SAFETY_HOTSPOT_TEMP_C: f32 = 108.0;
pub const SAFETY_LIQUID_TEMP_C: f32 = 55.0;

/// Acoustic hysteresis filter for smooth, whisper-quiet fan control.
///
/// - Heating up or reaching [`SAFETY_CORE_TEMP_C`] (≥ 95 °C) responds immediately with zero lag.
/// - Cooling down holds the latched effective temperature until the measured temperature
///   drops at least `hysteresis_c` °C below the latched value, preventing annoying fan hunting.
#[derive(Debug, Clone, Default)]
pub struct FanHysteresis {
    effective_temp: Option<f32>,
}

impl FanHysteresis {
    pub fn new() -> Self {
        Self {
            effective_temp: None,
        }
    }

    pub fn update(&mut self, raw_temp: Option<f32>, hysteresis_c: f32) -> Option<f32> {
        let Some(temp) = raw_temp.filter(|t| t.is_finite()) else {
            self.effective_temp = None;
            return None;
        };
        let hyst = if hysteresis_c.is_finite() {
            hysteresis_c.clamp(0.0, 15.0)
        } else {
            0.0
        };
        if temp >= SAFETY_CORE_TEMP_C || hyst <= 0.0 {
            self.effective_temp = Some(temp);
            return Some(temp);
        }
        match self.effective_temp {
            None => {
                self.effective_temp = Some(temp);
                Some(temp)
            }
            Some(prev) => {
                if temp >= prev || prev - temp >= hyst {
                    self.effective_temp = Some(temp);
                    Some(temp)
                } else {
                    Some(prev)
                }
            }
        }
    }

    pub fn current(&self) -> Option<f32> {
        self.effective_temp
    }

    pub fn reset(&mut self) {
        self.effective_temp = None;
    }
}

const LIQUID_REMAP_MIN_C: f32 = 28.0;
const LIQUID_REMAP_MAX_C: f32 = 48.0;

#[inline]
fn remap_temp_for_source(sorted: &[CurvePoint], temp: f32, source: TempSource) -> f32 {
    if source == TempSource::Liquid
        && sorted.len() >= 2
        && (sorted[0].temp as f32) >= 35.0
        && (sorted[sorted.len() - 1].temp as f32) > 60.0
        && sorted[sorted.len() - 1].temp > sorted[0].temp
    {
        let first_t = sorted[0].temp as f32;
        let last_t = sorted[sorted.len() - 1].temp as f32;
        let frac = ((temp - LIQUID_REMAP_MIN_C) / (LIQUID_REMAP_MAX_C - LIQUID_REMAP_MIN_C))
            .clamp(0.0, 1.0);
        first_t + frac * (last_t - first_t)
    } else {
        temp
    }
}

#[inline]
fn curve_duty_sorted(sorted: &[CurvePoint], temp: f32, min_duty: u8) -> f32 {
    let min_duty = min_duty.min(MIN_FAN_DUTY) as f32;
    if temp <= sorted[0].temp as f32 {
        return (sorted[0].duty as f32).clamp(min_duty, 100.0);
    }
    for win in sorted.windows(2) {
        let (a, b) = (win[0], win[1]);
        if temp <= b.temp as f32 {
            let span = (b.temp as f32 - a.temp as f32).max(1.0);
            let t = (temp - a.temp as f32) / span;
            let raw = a.duty as f32 + (b.duty as f32 - a.duty as f32) * t;
            return raw.clamp(min_duty, 100.0);
        }
    }
    sorted
        .last()
        .map(|p| p.duty as f32)
        .unwrap_or(100.0)
        .clamp(min_duty, 100.0)
}

/// Evaluates `points` at `temp` for `source`, clamping to `[min_duty..=100]` (where `min_duty`
/// is capped at [`MIN_FAN_DUTY`], allowing `0%..=20%` floors). When `source == TempSource::Liquid`
/// and `points` is a silicon-domain curve (`first.temp >= 35` and `last.temp > 60`), smoothly
/// remaps coolant temperatures `[28..48 °C]` across `[first.temp..last.temp]` so built-in curves
/// ramp radiator fans smoothly before the `55 °C` coolant emergency ceiling.
pub fn interpolate_curve_with_floor(
    points: &[CurvePoint],
    temp: f32,
    source: TempSource,
    min_duty: u8,
) -> f32 {
    if points.is_empty() {
        return 50.0;
    }
    if points.windows(2).all(|w| w[0].temp <= w[1].temp) {
        let eff = remap_temp_for_source(points, temp, source);
        return curve_duty_sorted(points, eff, min_duty);
    }
    if points.len() <= 16 {
        let mut stack = [CurvePoint { temp: 0, duty: 0 }; 16];
        let slice = &mut stack[..points.len()];
        slice.copy_from_slice(points);
        slice.sort_unstable_by_key(|p| p.temp);
        let eff = remap_temp_for_source(slice, temp, source);
        return curve_duty_sorted(slice, eff, min_duty);
    }
    let mut sorted = points.to_vec();
    sorted.sort_unstable_by_key(|p| p.temp);
    let eff = remap_temp_for_source(&sorted, temp, source);
    curve_duty_sorted(&sorted, eff, min_duty)
}

pub fn interpolate_curve(points: &[CurvePoint], temp: f32, source: TempSource) -> f32 {
    interpolate_curve_with_floor(points, temp, source, MIN_FAN_DUTY)
}

pub fn curve_duty_with_floor(points: &[CurvePoint], temp: f32, min_duty: u8) -> f32 {
    interpolate_curve_with_floor(points, temp, TempSource::Max, min_duty)
}

pub fn curve_duty(points: &[CurvePoint], temp: f32) -> f32 {
    interpolate_curve_with_floor(points, temp, TempSource::Max, MIN_FAN_DUTY)
}

pub fn source_temp(sensors: &SensorSnapshot, source: TempSource) -> Option<f32> {
    let missing = sensors.thermal_status();
    let incomplete = match source {
        TempSource::Cpu => missing.cpu_missing,
        TempSource::Gpu => missing.gpu_missing,
        TempSource::Liquid => missing.liquid_missing,
        TempSource::Max => missing.cpu_missing || missing.gpu_missing,
    };
    if incomplete {
        return None;
    }
    remaining_temp(sensors, source)
}

fn remaining_temp(s: &SensorSnapshot, source: TempSource) -> Option<f32> {
    match source {
        TempSource::Cpu => s.cpu_temp,
        TempSource::Gpu => s.gpu_temp,
        TempSource::Liquid => s.liquid_temp,
        TempSource::Max => [s.cpu_temp, s.gpu_temp]
            .into_iter()
            .flatten()
            .filter(|t| t.is_finite())
            .reduce(f32::max),
    }
    .filter(|t| t.is_finite())
}

/// Preserve the distinction between a cool reading and an unavailable sensor.
pub(crate) fn thermal_checks(s: &SensorSnapshot) -> [(&'static str, Option<bool>); 4] {
    let missing = s.thermal_status();
    let mut checks = [
        ("CPU", s.cpu_temp, SAFETY_CORE_TEMP_C, missing.cpu_missing),
        ("GPU", s.gpu_temp, SAFETY_CORE_TEMP_C, missing.gpu_missing),
        ("GPU hotspot", s.gpu_hotspot, SAFETY_HOTSPOT_TEMP_C, missing.hotspot_missing),
        ("Coolant", s.liquid_temp, SAFETY_LIQUID_TEMP_C, missing.liquid_missing),
    ]
    .map(|(name, reading, limit, incomplete)| {
        // A hot remaining peer can still trip the emergency override. A cool
        // peer cannot establish that the missing sensor has recovered.
        let hot = reading.filter(|v| v.is_finite()).map(|v| v >= limit);
        (name, hot.filter(|&over_limit| over_limit || !incomplete))
    });
    if s.has_native_sensors() && missing.cpu_peer_hot {
        checks[0].1 = Some(true);
    }
    checks
}

/// Returns the overheating component label if any thermal emergency threshold is reached.
pub fn safety_override_reason(sensors: &SensorSnapshot) -> Option<&'static str> {
    thermal_checks(sensors)
        .into_iter()
        .find_map(|(name, hot)| (hot == Some(true)).then_some(name))
}

/// Returns `true` when any component has reached its emergency 100% fan threshold.
pub fn safety_override_triggered(sensors: &SensorSnapshot) -> bool {
    safety_override_reason(sensors).is_some()
}

pub fn target_duty(points: &[CurvePoint], temp: Option<f32>, failsafe: u8) -> f32 {
    match temp {
        None => (failsafe as f32).clamp(MIN_FAN_DUTY as f32, 100.0),
        Some(t) if t >= SAFETY_CORE_TEMP_C => 100.0,
        Some(t) => curve_duty(points, t),
    }
}

/// Computes target fan duty using an explicit per-component `safety_override` flag
/// (from [`safety_override_triggered`]) instead of a single flat temperature ceiling.
pub fn target_duty_safe(
    points: &[CurvePoint],
    temp: Option<f32>,
    failsafe: u8,
    safety_override: bool,
) -> f32 {
    target_duty_with_temp(points, temp, failsafe, safety_override, TempSource::Max)
}

/// Source-aware target fan duty calculation with configurable minimum duty floor (`0..=20%`).
/// Sensor-loss failsafe (`temp == None`) always enforces at least [`MIN_FAN_DUTY`] (`20%`) so
/// blind fans never stay stopped at `0%`.
pub fn target_duty_with_temp_and_floor(
    points: &[CurvePoint],
    temp: Option<f32>,
    failsafe: u8,
    safety_override: bool,
    source: TempSource,
    min_duty: u8,
) -> f32 {
    if safety_override {
        return 100.0;
    }
    match temp {
        None => (failsafe as f32).clamp(MIN_FAN_DUTY as f32, 100.0),
        Some(t) => interpolate_curve_with_floor(points, t, source, min_duty),
    }
}

/// Source-aware target fan duty calculation (remaps silicon-domain curves onto `[28..48 °C]`
/// when `source == TempSource::Liquid`).
pub fn target_duty_with_temp(
    points: &[CurvePoint],
    temp: Option<f32>,
    failsafe: u8,
    safety_override: bool,
    source: TempSource,
) -> f32 {
    target_duty_with_temp_and_floor(points, temp, failsafe, safety_override, source, MIN_FAN_DUTY)
}

/// What the fans should aim for when the temperature reading is unknown (sensor program
/// crashed, simulated demo data, ...). Never below `target` (the failsafe duty) and never below
/// what the fans are already doing: losing sight of the temperature must not slow them down.
pub fn hold_when_blind(target: f32, temp: Option<f32>, current: Option<u8>) -> f32 {
    if temp.is_some() {
        return target;
    }
    target.max(current.map_or(0.0, f32::from)).min(100.0)
}

pub(crate) fn curve_target_for_sample(
    points: &[CurvePoint],
    live: Option<&SensorSnapshot>,
    effective_temp: Option<f32>,
    settings: &crate::config::AppSettings,
    safety_override: bool,
    current: Option<u8>,
) -> f32 {
    let target = target_duty_with_temp_and_floor(
        points,
        effective_temp,
        settings.fan_failsafe_duty,
        safety_override,
        settings.temp_source,
        settings.fan_min_duty,
    );
    let held = hold_when_blind(target, effective_temp, current);
    // A sleeping GPU does not prove it has cooled. Keep the floor and any
    // higher running duty, but follow a heating CPU (and vice versa).
    if effective_temp.is_none()
        && let Some(temp) = live.and_then(|s| remaining_temp(s, settings.temp_source))
    {
        return held.max(interpolate_curve_with_floor(
            points,
            temp,
            settings.temp_source,
            settings.fan_min_duty,
        ));
    }
    held
}

pub fn step_toward_with_floor(current: Option<u8>, target: f32, max_step: u8, min_duty: u8) -> u8 {
    let floor = min_duty.min(MIN_FAN_DUTY);
    let target_rounded = target.round().clamp(floor as f32, 100.0) as u8;
    match current {
        None => target_rounded,
        Some(_) if target >= 100.0 => 100,
        Some(cur) => {
            let delta = (target_rounded as i16 - cur as i16)
                .clamp(-(max_step as i16), max_step as i16);
            (cur as i16 + delta).clamp(floor as i16, 100) as u8
        }
    }
}

pub fn step_toward(current: Option<u8>, target: f32, max_step: u8) -> u8 {
    step_toward_with_floor(current, target, max_step, MIN_FAN_DUTY)
}

/// Time-aware fan ramp limiter with configurable minimum duty floor (`0..=20%`).
pub fn step_toward_dt_with_floor(
    current: Option<f32>,
    target: f32,
    max_step_per_sec: f32,
    dt_secs: f32,
    min_duty: u8,
) -> f32 {
    let min_duty = min_duty.min(MIN_FAN_DUTY) as f32;
    if !target.is_finite() {
        return current.unwrap_or(min_duty).clamp(min_duty, 100.0);
    }
    let clamped_target = target.clamp(min_duty, 100.0);
    match current {
        None => clamped_target,
        Some(_) if clamped_target >= 100.0 => 100.0,
        Some(cur) => {
            let rate = if max_step_per_sec.is_finite() {
                max_step_per_sec.max(0.5)
            } else {
                100.0
            };
            let dt = if dt_secs.is_finite() {
                dt_secs.clamp(0.0, 60.0)
            } else {
                0.0
            };
            let max_delta = rate * dt;
            let delta = (clamped_target - cur).clamp(-max_delta, max_delta);
            (cur + delta).clamp(min_duty, 100.0)
        }
    }
}

/// Time-aware fan ramp limiter that steps at most `max_step_per_sec * dt_secs` percentage points
/// per call, keeping acoustic ramp rate independent of engine tick rate (e.g. 30 Hz vs 1 Hz).
/// Emergency 100% targets always jump immediately with zero lag.
pub fn step_toward_dt(
    current: Option<f32>,
    target: f32,
    max_step_per_sec: f32,
    dt_secs: f32,
) -> f32 {
    step_toward_dt_with_floor(current, target, max_step_per_sec, dt_secs, MIN_FAN_DUTY)
}

/// Stateful fractional-duty ramp filter so 30 Hz ticks accumulate smooth `max_step_per_sec`
/// movement without integer-rounding stall or frame-rate-dependent acceleration.
#[derive(Debug, Clone, Default)]
pub struct FanRamp {
    current: Option<f32>,
}

impl FanRamp {
    pub fn new() -> Self {
        Self { current: None }
    }

    pub fn update(&mut self, target: f32, max_step_per_sec: f32, dt_secs: f32) -> u8 {
        self.update_with_floor(target, max_step_per_sec, dt_secs, MIN_FAN_DUTY)
    }

    pub fn update_with_floor(
        &mut self,
        target: f32,
        max_step_per_sec: f32,
        dt_secs: f32,
        min_duty: u8,
    ) -> u8 {
        let floor = min_duty.min(MIN_FAN_DUTY) as f32;
        let next = step_toward_dt_with_floor(
            self.current,
            target,
            max_step_per_sec,
            dt_secs,
            min_duty,
        );
        self.current = Some(next);
        next.round().clamp(floor, 100.0) as u8
    }

    pub fn set(&mut self, duty: u8) {
        self.set_with_floor(duty, MIN_FAN_DUTY);
    }

    pub fn set_with_floor(&mut self, duty: u8, min_duty: u8) {
        let floor = min_duty.min(MIN_FAN_DUTY) as f32;
        self.current = Some((duty as f32).clamp(floor, 100.0));
    }

    pub fn reset(&mut self) {
        self.current = None;
    }

    pub fn current(&self) -> Option<f32> {
        self.current
    }

    pub fn current_u8(&self) -> Option<u8> {
        self.current_u8_with_floor(MIN_FAN_DUTY)
    }

    pub fn current_u8_with_floor(&self, min_duty: u8) -> Option<u8> {
        let floor = min_duty.min(MIN_FAN_DUTY) as f32;
        self.current
            .map(|v| v.round().clamp(floor, 100.0) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn balanced() -> Vec<CurvePoint> {
        vec![
            CurvePoint { temp: 40, duty: 30 },
            CurvePoint { temp: 60, duty: 50 },
            CurvePoint { temp: 80, duty: 90 },
        ]
    }

    #[test]
    fn interpolates_clamps_and_overrides_at_safety_temp() {
        let pts = balanced();
        assert_eq!(curve_duty(&pts, 30.0), 30.0);
        assert!((curve_duty(&pts, 50.0) - 40.0).abs() < 0.01);
        assert_eq!(target_duty(&pts, None, 35), 35.0);
        assert_eq!(target_duty(&pts, Some(90.0), 35), 90.0);
        assert_eq!(target_duty(&pts, Some(SAFETY_CORE_TEMP_C), 35), 100.0);
    }

    #[test]
    fn ramp_limiting_jumps_immediately_to_100() {
        assert_eq!(step_toward(Some(30), 60.0, 5), 35);
        assert_eq!(step_toward(Some(30), 100.0, 5), 100);
        assert_eq!(step_toward(Some(50), 25.0, 5), 45);
    }

    #[test]
    fn acoustic_hysteresis_holds_on_small_cooldown_and_ramps_instantly() {
        let mut hyst = FanHysteresis::new();
        // Initial latch
        assert_eq!(hyst.update(Some(70.0), 2.0), Some(70.0));
        // Small cool-down within 2°C deadband stays latched at 70°C
        assert_eq!(hyst.update(Some(69.0), 2.0), Some(70.0));
        assert_eq!(hyst.update(Some(68.2), 2.0), Some(70.0));
        // Heating up responds immediately
        assert_eq!(hyst.update(Some(72.5), 2.0), Some(72.5));
        // Drop >= 2.0°C releases to the new cooler temperature
        assert_eq!(hyst.update(Some(70.4), 2.0), Some(70.4));
        // Below SAFETY_CORE_TEMP_C (95°C) hysteresis still holds
        assert_eq!(hyst.update(Some(93.0), 8.0), Some(93.0));
        assert_eq!(hyst.update(Some(90.0), 8.0), Some(93.0));
        // Safety override >= 95°C responds immediately even if hysteresis is large
        assert_eq!(hyst.update(Some(SAFETY_CORE_TEMP_C), 8.0), Some(SAFETY_CORE_TEMP_C));
        // Zero hysteresis passes through directly
        assert_eq!(hyst.update(Some(65.0), 0.0), Some(65.0));
        // Non-finite inputs never poison hysteresis state
        assert_eq!(hyst.update(Some(60.0), f32::NAN), Some(60.0));
        assert_eq!(hyst.update(Some(f32::NAN), 2.0), None);
        assert_eq!(hyst.current(), None);
        assert_eq!(hyst.update(Some(70.0), f32::INFINITY), Some(70.0));
        assert_eq!(hyst.update(Some(68.0), f32::INFINITY), Some(68.0));
        // None clears state
        assert_eq!(hyst.update(None, 2.0), None);
        assert_eq!(hyst.current(), None);
    }

    #[test]
    fn enforces_minimum_fan_duty_floor_on_curve_failsafe_and_ramp() {
        let zero_curve = vec![
            CurvePoint { temp: 30, duty: 0 },
            CurvePoint { temp: 60, duty: 10 },
            CurvePoint { temp: 85, duty: 15 },
        ];
        assert_eq!(curve_duty(&zero_curve, 20.0), MIN_FAN_DUTY as f32);
        assert_eq!(curve_duty(&zero_curve, 45.0), MIN_FAN_DUTY as f32);
        assert_eq!(curve_duty(&zero_curve, 95.0), MIN_FAN_DUTY as f32);
        assert_eq!(target_duty(&zero_curve, None, 0), MIN_FAN_DUTY as f32);
        assert_eq!(target_duty(&zero_curve, Some(30.0), 0), MIN_FAN_DUTY as f32);
        assert_eq!(target_duty(&zero_curve, Some(90.0), 0), MIN_FAN_DUTY as f32);
        assert_eq!(target_duty(&zero_curve, Some(SAFETY_CORE_TEMP_C), 0), 100.0);
        assert_eq!(step_toward(None, 0.0, 5), MIN_FAN_DUTY);
        assert_eq!(step_toward(Some(25), 0.0, 10), MIN_FAN_DUTY);
    }

    #[test]
    fn configurable_zero_rpm_floor_allows_0_percent_while_preserving_blind_failsafe_and_emergency() {
        let zero_curve = vec![
            CurvePoint { temp: 40, duty: 0 },
            CurvePoint { temp: 50, duty: 30 },
            CurvePoint { temp: 80, duty: 90 },
        ];
        assert_eq!(curve_duty_with_floor(&zero_curve, 35.0, 0), 0.0);
        assert!((curve_duty_with_floor(&zero_curve, 45.0, 0) - 15.0).abs() < 0.05);
        assert_eq!(curve_duty_with_floor(&zero_curve, 35.0, 10), 10.0);
        // Sensor loss still enforces MIN_FAN_DUTY (20%) even when min_duty == 0!
        assert_eq!(
            target_duty_with_temp_and_floor(&zero_curve, None, 0, false, TempSource::Max, 0),
            MIN_FAN_DUTY as f32
        );
        // Thermal emergency still jumps straight to 100%.
        assert_eq!(
            target_duty_with_temp_and_floor(&zero_curve, Some(35.0), 30, true, TempSource::Max, 0),
            100.0
        );
        let mut ramp = FanRamp::new();
        ramp.set_with_floor(15, 0);
        assert_eq!(ramp.update_with_floor(0.0, 10.0, 1.0, 0), 5);
        assert_eq!(ramp.update_with_floor(0.0, 10.0, 1.0, 0), 0);
        assert_eq!(ramp.current_u8_with_floor(0), Some(0));
        // Emergency 100% from 0% still jumps immediately.
        assert_eq!(ramp.update_with_floor(100.0, 5.0, 1.0 / 30.0, 0), 100);
    }

    #[test]
    fn losing_the_temperature_never_slows_the_fans() {
        // 85 C game load, fans at 80%, sensors vanish: hold 80, don't drop to the 30% failsafe.
        assert_eq!(hold_when_blind(30.0, None, Some(80)), 80.0);
        // Nothing running yet: use the failsafe.
        assert_eq!(hold_when_blind(30.0, None, None), 30.0);
        // A known temperature is left to the curve.
        assert_eq!(hold_when_blind(35.0, Some(40.0), Some(80)), 35.0);
    }

    #[test]
    fn sleeping_gpu_never_prevents_heating_cpu_from_raising_the_curve() {
        let settings = crate::config::AppSettings {
            temp_source: TempSource::Max,
            fan_failsafe_duty: 35,
            ..Default::default()
        };
        let mut sample = SensorSnapshot {
            online: true,
            cpu_temp: Some(40.0),
            native: Some(crate::sensors::NativeSensorStatus {
                gpu_missing: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let curve = balanced();
        let target = |s: &SensorSnapshot, current| {
            let temp = source_temp(s, settings.temp_source);
            curve_target_for_sample(&curve, Some(s), temp, &settings, false, Some(current))
        };
        assert_eq!(target(&sample, 30), 35.0);
        sample.cpu_temp = Some(88.0);
        assert_eq!(source_temp(&sample, TempSource::Max), None);
        assert_eq!(target(&sample, 35), 90.0);
        // Stale telemetry must not be used, even to walk the curve up.
        assert_eq!(curve_target_for_sample(&curve, None, None, &settings, false, Some(40)), 40.0);
        sample.cpu_temp = Some(40.0);
        assert_eq!(target(&sample, 90), 90.0);
        sample.gpu_temp = Some(45.0);
        sample.native.as_mut().unwrap().gpu_missing = false;
        assert_eq!(target(&sample, 90), 35.0);
    }

    #[test]
    fn incomplete_native_readings_can_trip_but_cannot_clear_a_thermal_guard() {
        use crate::sensors::NativeSensorStatus;

        let mut sample = SensorSnapshot {
            online: true,
            native: Some(NativeSensorStatus::default()),
            cpu_temp: Some(50.0),
            ..Default::default()
        };
        assert_eq!(source_temp(&sample, TempSource::Max), Some(50.0));
        sample.native = Some(NativeSensorStatus {
            gpu_missing: true,
            hotspot_missing: true,
            liquid_missing: true,
            ..Default::default()
        });
        sample.gpu_temp = Some(42.0);
        sample.gpu_hotspot = Some(50.0);
        sample.liquid_temp = Some(30.0);
        assert_eq!(source_temp(&sample, TempSource::Max), None);
        assert_eq!(source_temp(&sample, TempSource::Cpu), Some(50.0));
        assert_eq!(source_temp(&sample, TempSource::Gpu), None);
        assert_eq!(source_temp(&sample, TempSource::Liquid), None);
        assert_eq!(thermal_checks(&sample).map(|p| p.1), [Some(false), None, None, None]);
        sample.gpu_temp = Some(SAFETY_CORE_TEMP_C);
        sample.gpu_hotspot = Some(SAFETY_HOTSPOT_TEMP_C);
        sample.liquid_temp = Some(SAFETY_LIQUID_TEMP_C);
        assert_eq!(thermal_checks(&sample).map(|p| p.1), [Some(false), Some(true), Some(true), Some(true)]);
    }

    #[test]
    fn max_source_ignores_gpu_hotspot_and_safety_override_uses_per_component_limits() {
        let pts = balanced();

        // Normal AMD Ryzen / Radeon gaming load: 92°C CPU, 74°C GPU core, 98°C GPU hotspot, 39°C coolant.
        let normal_load = SensorSnapshot {
            cpu_temp: Some(92.0),
            gpu_temp: Some(74.0),
            gpu_hotspot: Some(98.0),
            liquid_temp: Some(39.0),
            ..Default::default()
        };
        assert_eq!(source_temp(&normal_load, TempSource::Max), Some(92.0));
        assert!(!safety_override_triggered(&normal_load));
        assert_eq!(safety_override_reason(&normal_load), None);
        assert_eq!(
            target_duty_safe(&pts, source_temp(&normal_load, TempSource::Max), 35, false),
            90.0
        );

        // 95°C CPU core triggers emergency override.
        let hot_cpu = SensorSnapshot {
            cpu_temp: Some(95.0),
            ..Default::default()
        };
        assert!(safety_override_triggered(&hot_cpu));
        assert_eq!(safety_override_reason(&hot_cpu), Some("CPU"));
        assert_eq!(
            target_duty_safe(&pts, hot_cpu.cpu_temp, 35, safety_override_triggered(&hot_cpu)),
            100.0
        );

        // 95°C GPU core triggers emergency override.
        let hot_gpu = SensorSnapshot {
            gpu_temp: Some(95.0),
            ..Default::default()
        };
        assert_eq!(safety_override_reason(&hot_gpu), Some("GPU"));

        // 108°C GPU hotspot triggers emergency override even when core is cool.
        let hot_spot = SensorSnapshot {
            gpu_temp: Some(82.0),
            gpu_hotspot: Some(108.0),
            ..Default::default()
        };
        assert_eq!(safety_override_reason(&hot_spot), Some("GPU hotspot"));

        // 55°C AIO coolant triggers emergency override even when CPU/GPU appear cool (pump failure).
        let hot_liquid = SensorSnapshot {
            cpu_temp: Some(70.0),
            liquid_temp: Some(55.0),
            ..Default::default()
        };
        assert_eq!(safety_override_reason(&hot_liquid), Some("Coolant"));
    }

    #[test]
    fn dt_ramp_limits_by_percent_per_second_regardless_of_tick_rate() {
        let mut ramp = FanRamp::new();
        ramp.set(30);

        // 30 frames at 33.33ms (= 1.0 s) with 5%/s max ramp should move 30% -> 35%, not 100%.
        let mut duty = 30;
        for _ in 0..30 {
            duty = ramp.update(80.0, 5.0, 1.0 / 30.0);
        }
        assert_eq!(duty, 35);
        assert!((ramp.current().unwrap() - 35.0).abs() < 0.05);

        // Emergency 100% jumps immediately even over a single 33ms tick.
        assert_eq!(ramp.update(100.0, 5.0, 1.0 / 30.0), 100);

        // Cooling down at 5%/s over 2.0 s moves 100% -> 90%.
        assert_eq!(ramp.update(40.0, 5.0, 2.0), 90);
    }

    #[test]
    fn liquid_source_never_falls_back_to_die_temp_and_remaps_silicon_curves() {
        let missing_liquid = SensorSnapshot {
            cpu_temp: Some(82.0),
            gpu_temp: Some(74.0),
            liquid_temp: None,
            ..Default::default()
        };
        // Missing/dropped coolant sensor must yield None so hold_when_blind engages instead of
        // silently switching to 82 °C CPU die temperature.
        assert_eq!(source_temp(&missing_liquid, TempSource::Liquid), None);
        let pts = balanced(); // [(40, 30), (60, 50), (80, 90)]
        let blind_target = target_duty_with_temp(&pts, None, 40, false, TempSource::Liquid);
        assert_eq!(blind_target, 40.0);
        assert_eq!(hold_when_blind(blind_target, None, Some(75)), 75.0);

        // Silicon-domain curve remaps [28..48 °C] smoothly onto [40..80 °C]:
        assert_eq!(
            target_duty_with_temp(&pts, Some(28.0), 35, false, TempSource::Liquid),
            30.0
        );
        assert!(
            (target_duty_with_temp(&pts, Some(38.0), 35, false, TempSource::Liquid) - 50.0).abs()
                < 0.05
        );
        assert!(
            (target_duty_with_temp(&pts, Some(43.0), 35, false, TempSource::Liquid) - 70.0).abs()
                < 0.05
        );
        assert_eq!(
            target_duty_with_temp(&pts, Some(48.0), 35, false, TempSource::Liquid),
            90.0
        );

        // Native liquid-domain curves (last.temp <= 60) are evaluated directly without remapping.
        let native_liquid = vec![
            CurvePoint { temp: 28, duty: 25 },
            CurvePoint { temp: 38, duty: 55 },
            CurvePoint { temp: 46, duty: 95 },
        ];
        assert!(
            (target_duty_with_temp(&native_liquid, Some(38.0), 35, false, TempSource::Liquid)
                - 55.0)
                .abs()
                < 0.05
        );
    }
}
