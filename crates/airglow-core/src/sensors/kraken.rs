//! Model-specific, display-only projection of an existing local owner.
//! Neither this module nor the view opens HID, starts liquidctl, links
//! lighting to cooling, adds fan targets, or changes the temperature policy.
//! See docs/KRAKEN_TELEMETRY.md for the two exact layouts and limitations.
use super::{SensorReading, SensorSnapshot, lhm_is_local};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Kernel,
    LibreHardwareMonitor,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Kernel => "Linux hwmon",
            Self::LibreHardwareMonitor => "LibreHardwareMonitor",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Reading {
    pub pid: u16,
    pub source: Source,
    pub pump_rpm: Option<u16>,
    pub coolant_c: Option<f32>,
}

fn kraken_pid(vid: &str, pid: &str) -> Option<u16> {
    if !vid.eq_ignore_ascii_case("1E71") {
        return None;
    }
    match pid {
        "2007" => Some(0x2007),
        "2014" => Some(0x2014),
        _ => None,
    }
}

/// The kernel uses the same "x53" hwmon name for X53, X63 and X73.
/// Require a USB HID identity in the physical sysfs location as well.
#[cfg(any(target_os = "linux", test))]
pub(super) fn kernel_pid(driver: &str, location: &str) -> Option<u16> {
    if driver != "x53" {
        return None;
    }
    let (tuple, instance) = location.rsplit('/').next()?.split_once('.')?;
    if instance.len() != 4 || !instance.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut fields = tuple.split(':');
    if fields.next()? != "0003" {
        return None;
    }
    let pid = kraken_pid(fields.next()?, fields.next()?)?;
    fields.next().is_none().then_some(pid)
}

fn lhm_pid(id: &str) -> Option<u16> {
    let mut fields = id.split('/');
    if !fields.next()?.is_empty() || !fields.next()?.eq_ignore_ascii_case("usbhid") {
        return None;
    }
    let pid = kraken_pid(fields.next()?, fields.next()?)?;
    // The pinned LHM layout escapes each component. A fallback HID path
    // without exact identity fields never authorizes model recognition.
    if fields.next()?.is_empty() || fields.next().is_some() {
        return None;
    }
    Some(pid)
}

#[derive(Clone, Copy)]
enum Field {
    Pump,
    Temperature,
}

fn identify(source: Source, sensor: &SensorReading) -> Option<(&str, u16, Field)> {
    let id = sensor.id.as_str();
    let kind = sensor.sensor_type.as_ref();
    match source {
        Source::Kernel => {
            #[cfg(any(target_os = "linux", test))]
            {
                let (stem, attr) = id.rsplit_once('/')?;
                let (driver, location) = stem.strip_prefix("/linux/hwmon/")?.split_once('/')?;
                let pid = kernel_pid(driver, location)?;
                match (attr, kind) {
                    ("fan1_input", "fan") => Some((stem, pid, Field::Pump)),
                    ("temp1_input", "temperature") => Some((stem, pid, Field::Temperature)),
                    _ => None,
                }
            }
            #[cfg(not(any(target_os = "linux", test)))]
            {
                None
            }
        }
        Source::LibreHardwareMonitor => {
            let (path, index) = id.rsplit_once('/')?;
            if index != "0" {
                return None;
            }
            let (stem, group) = path.rsplit_once('/')?;
            let pid = lhm_pid(stem)?;
            if group.eq_ignore_ascii_case("fan") && kind == "fan" {
                Some((stem, pid, Field::Pump))
            } else if group.eq_ignore_ascii_case("temperature") && kind == "temperature" {
                Some((stem, pid, Field::Temperature))
            } else {
                None
            }
        }
    }
}

#[derive(Default)]
struct Group {
    seen: u8,
    pump: Option<u16>,
    temperature: Option<f32>,
    duplicate: bool,
}

impl SensorSnapshot {
    /// Never return a serial, sysfs path, address or an estimated fan duty.
    /// Group by the private device key so readings from two units cannot mix.
    pub fn kraken_x3(&self, lhm_url: &str) -> Vec<Reading> {
        if !self.online || self.is_cached_fallback {
            return Vec::new();
        }
        let source = match (self.native.is_some(), self.lhm_connected) {
            (true, false) => Source::Kernel,
            (false, true) if lhm_is_local(lhm_url) => Source::LibreHardwareMonitor,
            _ => return Vec::new(),
        };
        let mut groups = BTreeMap::<(u16, &str), Group>::new();
        for r in &self.readings {
            let Some((id, pid, field)) = identify(source, r) else {
                continue;
            };
            let group = groups.entry((pid, id)).or_default();
            let mask = match field {
                Field::Pump => 1,
                Field::Temperature => 2,
            };
            if group.seen & mask != 0 {
                group.duplicate = true;
                continue;
            }
            group.seen |= mask;
            match field {
                Field::Pump if (0.0..65535.0).contains(&r.value) && r.value.fract() == 0.0 => {
                    group.pump = Some(r.value as u16)
                }
                Field::Temperature if (0.0..=100.0).contains(&r.value) => {
                    group.temperature = Some(r.value)
                }
                _ => {}
            }
        }
        groups
            .into_iter()
            .filter_map(|((pid, _), g)| {
                if g.duplicate || (g.pump.is_none() && g.temperature.is_none()) {
                    return None;
                }
                Some(Reading {
                    pid,
                    source,
                    pump_rpm: g.pump,
                    coolant_c: g.temperature,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOCAL: &str = "http://127.0.0.1:8085";
    fn from_owner() -> SensorSnapshot {
        let mut sample = super::super::parse_lhm_bytes(br#"{"Text":"PC","Children":[
            {"Text":"NZXT Kraken X3","HardwareId":"/usbhid/1E71/2007/test-unit",
            "Children":[
                {"SensorId":"/usbhid/1E71/2007/test-unit/fan/0","Type":"Fan","Text":"Pump","Value":"1470 RPM"},
                {"SensorId":"/usbhid/1E71/2007/test-unit/temperature/0","Type":"Temperature","Text":"Liquid","Value":"86.0 F"},
                {"SensorId":"/usbhid/1E71/2007/test-unit/control/0","Type":"Control","Text":"Pump Control","Value":"71 %"}
            ]}
        ]}"#).unwrap();
        // These flags belong to the successful polling envelope, not JSON.
        assert!(sample.kraken_x3(LOCAL).is_empty());
        sample.online = true;
        sample.lhm_connected = true;
        sample
    }
    #[test]
    fn exact_owner_reading_preserves_the_original_control_and_thermal_state() {
        let snapshot = from_owner();
        let original = snapshot.clone();
        let reading = snapshot.kraken_x3(LOCAL);
        assert_eq!(
            reading,
            vec![Reading {
                pid: 0x2007,
                source: Source::LibreHardwareMonitor,
                pump_rpm: Some(1470),
                coolant_c: reading[0].coolant_c
            }]
        );
        assert!((reading[0].coolant_c.unwrap() - 30.0).abs() < 0.0001);
        assert!(!format!("{reading:?}").contains("test-unit"));
        assert_eq!(original, snapshot);
        assert!(
            snapshot
                .lhm_fan_channels
                .iter()
                .all(|c| c.is_pump && !crate::lhm_control::can_auto_enroll(&c.name, c.is_pump))
        );
    }
    #[test]
    fn one_cooler_never_borrows_a_sibling_reading_or_a_cached_sample() {
        let mut s = from_owner();
        let mut tach = s
            .readings
            .iter()
            .find(|r| r.sensor_type == "fan")
            .unwrap()
            .clone();
        tach.id = tach.id.replace("/2007/test-unit", "/2014/second");
        tach.value = 0.0;
        s.readings.push(tach.clone());
        let readings = s.kraken_x3(LOCAL);
        assert_eq!(readings.len(), 2);
        assert_eq!(
            readings[1],
            Reading {
                pid: 0x2014,
                source: Source::LibreHardwareMonitor,
                pump_rpm: Some(0),
                coolant_c: None
            }
        );
        s.readings.push(tach);
        assert_eq!(s.kraken_x3(LOCAL).len(), 1);
        assert!(s.kraken_x3("http://192.0.2.1:8085").is_empty());
        s.is_cached_fallback = true;
        assert!(s.kraken_x3(LOCAL).is_empty());
        s.is_cached_fallback = false;
        s.lhm_connected = false;
        assert!(s.kraken_x3(LOCAL).is_empty());
    }
    #[test]
    fn no_name_guessing_or_transfer_to_other_hardware() {
        for wrong in [
            "/usbhid/1E71/3008/123",
            "/usbhid/1E71/2007/",
            "/usbhid/1E71/2007/test/x",
            "/other/1E71/2014/test",
            "/usbhid/FFFF/2007/name",
            "/nzxt/krakenx3/name",
        ] {
            assert!(lhm_pid(wrong).is_none());
        }
        assert_eq!(kernel_pid("x53", "bus/0003:1E71:2014.0022"), Some(0x2014));
        for (driver, path) in [
            ("x53", "hwmon4"),
            ("z53", "0003:1E71:2007.0012"),
            ("x53", "0003:1E71:3008.0012"),
            ("x53", "0005:1E71:2007.0012"),
        ] {
            assert!(kernel_pid(driver, path).is_none());
        }
        let mut s = from_owner();
        for r in &mut s.readings {
            r.value = f32::NAN
        }
        assert!(s.kraken_x3(LOCAL).is_empty());
    }
}
