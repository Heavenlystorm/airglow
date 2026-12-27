//! Read-only Linux sensor discovery. See the kernel's hwmon/sysfs-interface
//! and driver-api/thermal/sysfs-api documentation. Only measured inputs are
//! read. Driver limits, PWM settings and writable fan channels are excluded.

use super::{
    NativeSensorStatus, SILICON_TEMP_SANITY_RANGE_C, SensorReading, SensorSnapshot, sensor_unit,
};
use crate::fans::{SAFETY_CORE_TEMP_C, SAFETY_HOTSPOT_TEMP_C, SAFETY_LIQUID_TEMP_C};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) struct Sampler {
    root: PathBuf,
    online_once: bool,
    cpu: Expected,
    gpu: Expected,
    hotspot: Expected,
    liquid: Expected,
}

impl Sampler {
    pub(super) fn new(root: PathBuf) -> Self {
        Self {
            root,
            online_once: false,
            cpu: Expected::default(),
            gpu: Expected::default(),
            hotspot: Expected::default(),
            liquid: Expected::default(),
        }
    }

    pub(super) fn ever_online(&self) -> bool {
        self.online_once
    }

    pub(super) fn sample(&mut self) -> SensorSnapshot {
        // Re-enumerate on each poll. Keep channel identities for loss detection,
        // never old temperatures or open descriptors to hot-unplugged devices.
        let mut scan = Scan::default();
        for path in numbered_dirs(&self.root.join("class/hwmon"), "hwmon") {
            scan.hwmon(&self.root, &path, &self.cpu);
        }
        for path in numbered_dirs(&self.root.join("class/thermal"), "thermal_zone") {
            scan.zone(&path, &self.cpu, &self.gpu);
        }
        let readings = &scan.readings;
        let gpu_load = scan.gpu_load.value(readings);
        let cpu_peer_hot = scan.cpu.indices.iter().any(|pick| {
            pick.rank < scan.cpu.rank
                && pick.selected(scan.cpu.rank)
                && readings[pick.index].value >= SAFETY_CORE_TEMP_C
        });
        let native = NativeSensorStatus {
            cpu_peer_hot,
            cpu_missing: scan
                .cpu
                .incomplete(readings, &mut self.cpu, SAFETY_CORE_TEMP_C),
            gpu_missing: scan
                .gpu
                .incomplete(readings, &mut self.gpu, SAFETY_CORE_TEMP_C),
            hotspot_missing: scan.hotspot.incomplete(
                readings,
                &mut self.hotspot,
                SAFETY_HOTSPOT_TEMP_C,
            ),
            liquid_missing: scan.liquid.incomplete(
                readings,
                &mut self.liquid,
                SAFETY_LIQUID_TEMP_C,
            ),
            gpu_load_available: gpu_load.is_some(),
        };
        let cpu = scan.cpu.core_reading(readings, &self.cpu);
        let gpu = scan.gpu.core_reading(readings, &self.gpu);
        let gpu_name = gpu
            .or_else(|| scan.hotspot.best(readings))
            .or_else(|| readings.iter().find(|r| r.hw_kind == "gpu"))
            .map(|r| r.hardware.to_string())
            .unwrap_or_else(|| "Graphics".into());
        self.online_once |= !readings.is_empty();
        SensorSnapshot {
            online: !readings.is_empty(),
            native: Some(native),
            cpu_temp: cpu.map(|r| r.value),
            gpu_temp: gpu.map(|r| r.value),
            gpu_hotspot: scan.hotspot.value(readings),
            liquid_temp: scan.liquid.value(readings),
            ssd_temp: scan.storage.value(readings),
            cpu_power_w: scan.cpu_power.value(readings),
            gpu_power_w: scan.gpu_power.value(readings),
            // Do not infer total system power from CPU and GPU rails. For
            // example, AMD APU power can already include the CPU.
            gpu_load: gpu_load.unwrap_or_default(),
            gpu_name,
            readings: scan.readings,
            ..SensorSnapshot::default()
        }
    }
}

/// Each tracked sensor must return at its own previous priority or better.
type Expected = HashMap<String, u8>;

fn remember(expected: &mut Expected, reading: &SensorReading, rank: u8) {
    expected
        .entry(reading.id.clone())
        .and_modify(|old| *old = (*old).max(rank))
        .or_insert(rank);
}

/// A socket may expose only core readings while another has a working
/// package sensor. Compare the best inputs on each socket, and track any
/// previously available higher-priority input on that same socket.
#[derive(Clone, Copy)]
struct SocketRanks {
    current: u8,
    expected: u8,
}

struct Pick {
    index: usize,
    rank: u8,
    socket: Option<SocketRanks>,
}

impl Pick {
    fn selected(&self, global: u8) -> bool {
        self.rank == self.socket.map_or(global, |s| s.current)
    }

    fn preferred(&self, global: u8) -> bool {
        self.rank == self.socket.map_or(global, |s| s.expected)
    }
}

#[derive(Default)]
struct Picks {
    rank: u8,
    indices: Vec<Pick>,
}

impl Picks {
    fn add(&mut self, index: usize, rank: u8) {
        self.rank = self.rank.max(rank);
        self.indices.push(Pick {
            index,
            rank,
            socket: None,
        });
    }

    fn best<'a>(&self, readings: &'a [SensorReading]) -> Option<&'a SensorReading> {
        self.indices
            .iter()
            .filter(|pick| pick.selected(self.rank))
            .map(|pick| &readings[pick.index])
            .max_by(|a, b| a.value.total_cmp(&b.value))
    }

    fn core_reading<'a>(
        &self,
        readings: &'a [SensorReading],
        expected: &Expected,
    ) -> Option<&'a SensorReading> {
        // A zone can first cross its limit on the same poll that a preferred
        // driver loads. Still surface that trip until the tracked zone cools.
        // Do not mix in lower-ranked inputs on the same socket (e.g. Tctl).
        self.indices
            .iter()
            .filter(|pick| {
                let r = &readings[pick.index];
                pick.selected(self.rank)
                    || (pick.socket.is_none()
                        && r.value >= SAFETY_CORE_TEMP_C
                        && expected.contains_key(&r.id))
            })
            .map(|pick| &readings[pick.index])
            .max_by(|a, b| a.value.total_cmp(&b.value))
    }

    fn value(&self, readings: &[SensorReading]) -> Option<f32> {
        self.best(readings).map(|r| r.value)
    }

    fn incomplete(&self, readings: &[SensorReading], expected: &mut Expected, limit: f32) -> bool {
        let preferred = expected.values().copied().max().unwrap_or(0).max(self.rank);
        let mut missing = false;
        // A new driver cannot retire a lost or still-hot channel. Once a
        // lower-priority source is seen cool it can safely leave the guard.
        expected.retain(|id, previous| {
            let current = self
                .indices
                .iter()
                .find(|pick| &readings[pick.index].id == id && pick.rank >= *previous);
            match current {
                Some(pick) if pick.preferred(preferred) => true,
                Some(pick) if readings[pick.index].value < limit => false,
                _ => {
                    missing = true;
                    true
                }
            }
        });
        // A fallback (e.g. core readings after package loss) can itself
        // trigger the emergency latch. Remember any such trip independently.
        for pick in &self.indices {
            let r = &readings[pick.index];
            if pick.selected(self.rank) && (pick.preferred(preferred) || r.value >= limit) {
                remember(expected, r, pick.rank);
            }
        }
        missing
    }
}

#[derive(Default)]
struct Scan {
    readings: Vec<SensorReading>,
    chips: HashSet<String>,
    hwmon_zones: HashSet<String>,
    cpu: Picks,
    gpu: Picks,
    hotspot: Picks,
    liquid: Picks,
    storage: Picks,
    cpu_power: Picks,
    gpu_power: Picks,
    gpu_load: Picks,
}

fn numbered_dirs(path: &Path, prefix: &str) -> Vec<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let suffix = name.to_str()?.strip_prefix(prefix)?;
            let n = suffix.parse::<u32>().ok()?;
            (suffix == n.to_string()).then(|| (n, entry.path()))
        })
        .collect();
    entries.sort_unstable_by_key(|(n, _)| *n);
    entries.into_iter().map(|(_, p)| p).collect()
}

/// Each kernel attribute contains one short string. Keep invalid, unreadable
/// and absent flags distinct so a broken fault indicator fails closed.
fn attribute(path: &Path) -> io::Result<String> {
    let mut text = String::new();
    File::open(path)?.take(257).read_to_string(&mut text)?;
    let line = text.trim();
    if text.len() > 256 || line.is_empty() || line.chars().any(char::is_control) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(line.to_string())
}

fn optional_flag(path: &Path, enabled: &str) -> bool {
    match attribute(path) {
        Ok(value) => value == enabled,
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

fn key(name: &str) -> String {
    name.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|b| b.to_ascii_lowercase() as char)
        .collect()
}

fn kind(driver: &str) -> &'static str {
    match driver {
        "coretemp" | "k10temp" | "k8temp" | "zenpower" | "fam15hpower" | "x86pkgtemp"
        | "cputhermal" | "cputherm" | "cputemp" | "cpu" => "cpu",
        "amdgpu" | "radeon" | "nouveau" | "nvidia" | "i915" | "xe" | "gputhermal" | "gputherm"
        | "gputemp" | "gpu" => "gpu",
        "nvme" | "drivetemp" | "hddtemp" | "ssd" => "storage",
        "jc42" | "spd5118" => "memory",
        "asuswmisensors" | "asusecsensors" | "gigabytewmi" | "thinkpad" | "dellsmm" | "hpwmi"
        | "acpitz" => "board",
        _ if ["nct", "it8", "w83", "f718", "asus", "msiec"]
            .iter()
            .any(|p| driver.starts_with(p)) =>
        {
            "board"
        }
        _ if ["nzxt", "kraken", "corsair", "aquacomputer", "d5next"]
            .iter()
            .any(|p| driver.starts_with(p)) =>
        {
            "cooler"
        }
        _ if numbered_thermal(driver, "cpu") => "cpu",
        _ if numbered_thermal(driver, "gpu") => "gpu",
        _ => "other",
    }
}

fn numbered_thermal(driver: &str, prefix: &str) -> bool {
    driver
        .strip_prefix(prefix)
        .and_then(|s| {
            s.strip_suffix("thermal")
                .or_else(|| s.strip_suffix("therm"))
        })
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Use the physical bus path rather than hwmonN, which the kernel may
/// reassign when a device is unplugged or drives initialize in a new order.
fn device_key(root: &Path, dir: &Path) -> String {
    let parent = fs::canonicalize(dir.join("device")).ok().or_else(|| {
        let actual = fs::canonicalize(dir).ok()?;
        let hwmon = actual.parent()?;
        if hwmon.file_name()? != "hwmon" {
            return None;
        }
        hwmon.parent().map(Path::to_owned)
    });
    if let Some(relative) = parent
        .as_ref()
        .and_then(|p| p.strip_prefix(root.join("devices")).ok())
        && relative != Path::new("virtual")
    {
        return relative.to_string_lossy().replace('\\', "/");
    }
    dir.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

struct Channel<'a> {
    stem: &'a str,
    index: u16,
    sensor_type: &'static str,
    title: &'static str,
    average: bool,
}

impl<'a> Channel<'a> {
    fn parse(name: &'a str) -> Option<Self> {
        let (stem, attr) = name.split_once('_')?;
        let (kind, digits) = stem.split_at(stem.find(|c: char| c.is_ascii_digit())?);
        let index = digits.parse::<u16>().ok()?;
        if digits != index.to_string() || (index == 0 && kind != "in") {
            return None;
        }
        let average = attr == "average" && kind == "power";
        if !average && attr != "input" {
            return None;
        }
        let (sensor_type, title) = match kind {
            "temp" => ("temperature", "Temperature"),
            "fan" => ("fan", "Fan"),
            "power" => ("power", "Power"),
            "in" => ("voltage", "Voltage"),
            "curr" => ("current", "Current"),
            "freq" => ("clock", "Clock"),
            _ => return None,
        };
        Some(Self {
            stem,
            index,
            sensor_type,
            title,
            average,
        })
    }

    fn value(&self, dir: &Path, name: &str) -> Option<f32> {
        let flag = |suffix| dir.join(format!("{}_{suffix}", self.stem));
        if !optional_flag(&flag("enable"), "1") || !optional_flag(&flag("fault"), "0") {
            return None;
        }
        let raw = attribute(&dir.join(name)).ok()?.parse::<i64>().ok()?;
        let value = match self.sensor_type {
            "temperature" => {
                let celsius = raw as f32 / 1_000.0;
                if !SILICON_TEMP_SANITY_RANGE_C.contains(&celsius) {
                    return None;
                }
                celsius
            }
            "fan" if (0..65_535).contains(&raw) => raw as f32,
            "power" if (0..=10_000_000_000).contains(&raw) => raw as f32 / 1_000_000.0,
            "clock" if (0..=100_000_000_000).contains(&raw) => raw as f32 / 1_000_000.0,
            "current" | "voltage" if (-1_000_000..=1_000_000).contains(&raw) => {
                raw as f32 / 1_000.0
            }
            _ => return None,
        };
        Some(value)
    }
}

fn channels(dir: &Path) -> Vec<String> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| Channel::parse(name).is_some())
        .collect();
    entries.sort_unstable();
    entries
}

fn reading(
    id: String,
    hardware: &Arc<str>,
    hw_kind: &'static str,
    name: String,
    sensor_type: &'static str,
    value: f32,
) -> SensorReading {
    SensorReading {
        id,
        hardware: Arc::clone(hardware),
        hw_kind: hw_kind.into(),
        name,
        sensor_type: sensor_type.into(),
        unit: sensor_unit(sensor_type).into(),
        value,
    }
}

impl Scan {
    fn hwmon(&mut self, root: &Path, dir: &Path, expected_cpu: &Expected) {
        let device = dir.join("device");
        let Ok(name) = attribute(&dir.join("name")).or_else(|_| attribute(&device.join("name")))
        else {
            return;
        };
        let driver = key(&name);
        let hw_kind = kind(&driver);
        if driver.is_empty()
            || (hw_kind == "gpu"
                && attribute(&device.join("power/runtime_status"))
                    .is_ok_and(|s| matches!(s.as_str(), "suspended" | "suspending" | "resuming")))
        {
            return;
        }
        let mut attrs = channels(dir);
        let source = if attrs.is_empty() {
            // Older hwmon drivers expose inputs on the physical device.
            attrs = channels(&device);
            &device
        } else {
            dir
        };
        let location = device_key(root, dir);
        let x3 = super::kraken::kernel_pid(&driver, &location);
        let controller = crate::lighting_usb::hwmon::identity(&driver, &location);
        let mut id = format!("/linux/hwmon/{driver}/{location}");
        let mut suffix = location.rsplit('/').next().unwrap_or(&location);
        if !self.chips.insert(id.clone()) {
            suffix = dir.file_name().and_then(|n| n.to_str()).unwrap_or("hwmon");
            id.push('/');
            id.push_str(suffix);
        }
        let label = attribute(&dir.join("label")).unwrap_or(name);
        let hardware: Arc<str> = match x3 {
            Some(pid) => format!("NZXT Kraken X3 (1E71:{pid:04X})"),
            None => format!("{label} ({suffix})"),
        }.into();
        let cpu_start = self.cpu.indices.len();
        for attr in &attrs {
            let Some(ch) = Channel::parse(attr) else {
                continue;
            };
            let label = match attribute(&source.join(format!("{}_label", ch.stem))) {
                Ok(text) => Some(text),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(_) => continue,
            };
            let Some(value) = ch.value(source, attr) else {
                continue;
            };
            // The Linux driver uses the three fan slots for flow, quality and
            // conductivity. Do not rank them as tachometers or invent a power
            // reading from a missing external temperature probe.
            if driver == "highflownext" && matches!(ch.sensor_type, "fan" | "power") {
                if controller == Some((0x0c70, 0xf012))
                    && let Some((name, kind, value)) = crate::lighting_usb::hwmon::high_flow(attr, value)
                {
                    self.readings.push(reading(
                        format!("{id}/{attr}"), &hardware, hw_kind, name.into(), kind, value,
                    ));
                }
                continue;
            }
            let normalized = label.as_deref().map(key).unwrap_or_default();
            let i = self.readings.len();
            match ch.sensor_type {
                "temperature" if !super::temperature_reference(&normalized) => {
                    self.hwmon_zones.insert(driver.clone());
                    self.temperature(i, &driver, &normalized, ch.index, value);
                }
                "power" => {
                    let rank = if ch.average { 1 } else { 2 };
                    let primary = ch.index == 1 && normalized.is_empty();
                    match hw_kind {
                        "cpu"
                            if primary
                                || matches!(
                                    normalized.as_str(),
                                    "package" | "cpupackage" | "cpu" | "socketpower"
                                ) =>
                        {
                            self.cpu_power.add(i, rank)
                        }
                        "gpu"
                            if primary
                                || matches!(
                                    normalized.as_str(),
                                    "gpu" | "gpupower" | "boardpower" | "ppt" | "package" | "card"
                                ) =>
                        {
                            self.gpu_power.add(i, rank)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            // Keep the labels display-only. The policy above still sees the
            // original kernel label for temperature selection and alarms.
            let mut display = match (x3, attr.as_str()) {
                (Some(_), "fan1_input") => "Pump".to_owned(),
                (Some(_), "temp1_input") => "Coolant".to_owned(),
                _ => label.unwrap_or_else(|| format!("{} {}", ch.title, ch.index)),
            };
            if ch.average {
                display.push_str(" (average)");
            }
            self.readings.push(reading(
                format!("{id}/{attr}"),
                &hardware,
                if x3.is_some() { "cooler" } else { hw_kind },
                display,
                ch.sensor_type,
                value,
            ));
        }
        // Rank within this physical CPU's hwmon directory before comparing
        // sockets. Tctl offsets and individual cores must not override a
        // valid die/package input on the same processor.
        if matches!(
            driver.as_str(),
            "coretemp" | "k10temp" | "k8temp" | "zenpower"
        ) {
            let chip = &mut self.cpu.indices[cpu_start..];
            if let Some(current) = chip.iter().map(|pick| pick.rank).max() {
                let expected = expected_cpu
                    .iter()
                    .filter(|(key, _)| key.rsplit_once('/').is_some_and(|(path, _)| path == id))
                    .map(|(_, &rank)| rank)
                    .fold(current, u8::max);
                for pick in chip {
                    pick.socket = Some(SocketRanks { current, expected });
                }
            }
        }
        if hw_kind == "gpu"
            && let Some(load) = attribute(&device.join("gpu_busy_percent"))
                .ok()
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|v| *v <= 100)
        {
            self.gpu_load.add(self.readings.len(), 1);
            self.readings.push(reading(
                format!("{id}/gpu_busy_percent"),
                &hardware,
                hw_kind,
                "GPU load".into(),
                "load",
                f32::from(load),
            ));
        }
    }

    fn temperature(&mut self, i: usize, driver: &str, label: &str, index: u16, value: f32) {
        let label = label
            .strip_suffix("temperature")
            .filter(|s| !s.is_empty())
            .unwrap_or(label);
        match kind(driver) {
            "cpu" => {
                let rank = match label {
                    "tdie" | "tctltdie" | "coretctltdie" | "cpudie" | "cpupackage" => 5,
                    _ if label.starts_with("package") => 5,
                    "" if driver == "coretemp" && index == 1 => 5,
                    "" if driver == "k10temp" && index == 2 => 5,
                    "tctl" => 4,
                    "" if driver == "k10temp" && index == 1 => 4,
                    _ if matches!(driver, "coretemp" | "k10temp" | "k8temp" | "zenpower")
                        && (label.is_empty()
                            || ["core", "tccd", "ccd"].iter().any(|p| label.starts_with(p))) =>
                    {
                        3
                    }
                    _ if matches!(driver, "x86pkgtemp" | "cpu" | "cputemp" | "cputherm")
                        || numbered_thermal(driver, "cpu")
                        || driver == "cputhermal" =>
                    {
                        2
                    }
                    _ => return,
                };
                self.cpu.add(i, rank);
            }
            "gpu" => match label {
                "junction" | "hotspot" | "gpuhotspot" | "gpujunction" | "tjunction" => {
                    self.hotspot.add(i, 2)
                }
                "edge" | "gpuedge" | "core" | "gpucore" | "gpu" | "gpudie" | "gputemp" | "gt" => {
                    self.gpu.add(i, 2)
                }
                "" if index == 1 => self.gpu.add(i, 2),
                // In particular, never infer a hotspot from temp2 or a
                // 'memory junction' label, and never use either as GPU core.
                _ => {}
            },
            "storage" => self.storage.add(
                i,
                if label == "composite" || index == 1 {
                    2
                } else {
                    1
                },
            ),
            "other" | "board" | "cooler" => {
                if matches!(label, "cpupackage" | "cpudie" | "cputctltdie") {
                    self.cpu.add(i, 1);
                } else if (5.0..=85.0).contains(&value)
                    && ["coolant", "water", "liquid"]
                        .iter()
                        .any(|p| label.contains(p))
                {
                    self.liquid.add(i, 1);
                }
            }
            _ => {}
        }
    }

    fn zone(&mut self, path: &Path, cpu: &Expected, gpu: &Expected) {
        let Ok(name) = attribute(&path.join("type")) else {
            return;
        };
        let driver = key(&name);
        let zone = path.file_name().unwrap_or_default().to_string_lossy();
        let id = format!("/linux/thermal/{driver}/{zone}/temp");
        // A zone that was already driving the guard must be checked during
        // handover, even if hwmon now exposes the same type.
        let duplicate =
            self.hwmon_zones.contains(&driver) && !cpu.contains_key(&id) && !gpu.contains_key(&id);
        if driver.is_empty() || duplicate || !optional_flag(&path.join("mode"), "enabled") {
            return;
        }
        let Some(value) = attribute(&path.join("temp"))
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .map(|v| v as f32 / 1_000.0)
            .filter(|v| SILICON_TEMP_SANITY_RANGE_C.contains(v))
        else {
            return;
        };
        let i = self.readings.len();
        let hw_kind = kind(&driver);
        match hw_kind {
            "cpu" => self.cpu.add(i, 0),
            "gpu" => self.gpu.add(i, 0),
            _ => {}
        }
        self.readings.push(reading(
            id,
            &format!("Thermal zone ({zone})").into(),
            hw_kind,
            name,
            "temperature",
            value,
        ));
    }
}
