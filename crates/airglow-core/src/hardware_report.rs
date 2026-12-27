//! Opt-in, local owner observations. A draft freezes only the fields allowed in
//! the preview. It owns no hardware handles, clipboard, filesystem or transport.

use crate::devices::DiscoveredDevice;
use crate::engine::{self, EngineSnapshot};
use crate::lighting_usb::{Capability, Controller};
use crate::openrgb::{OpenRgbControllerMeta, OpenRgbModeStatus};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;

mod identity;

pub const MAX_DEVICES: usize = 256;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

macro_rules! options {
    ($name:ident, $($item:ident => $label:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($item),+ }

        impl $name {
            pub const ALL: [Self; [$($label),+].len()] = [$(Self::$item),+];

            pub fn label(self) -> &'static str {
                match self { $(Self::$item => $label),+ }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.label())
            }
        }
    };
}

options! {
    Feature,
    Detection => "Detection",
    StaticColor => "Solid colours",
    LiveEffects => "Live effects",
    Zones => "Zone control",
    Rpm => "RPM readings",
    FanControl => "Fan control",
    Sensors => "Sensor readings",
    Lcd => "LCD",
    Wake => "Wake from sleep",
    Reconnect => "Reconnect",
    Restore => "Restore on exit",
}

options! {
    Outcome,
    Untested => "Untested",
    Requested => "Requested",
    Works => "Works",
    Failed => "Failed",
    Partial => "Partly works",
    NotApplicable => "Not applicable",
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Backend {
    Native,
    Openrgb,
    LibreHardwareMonitor,
    Hwmon,
    Unknown,
}

impl Backend {
    fn label(self) -> &'static str {
        match self {
            Self::Native => "Native USB",
            Self::Openrgb => "OpenRGB",
            Self::LibreHardwareMonitor => "LibreHardwareMonitor",
            Self::Hwmon => "Linux hardware monitoring",
            Self::Unknown => "Manual ID",
        }
    }
}

/// No arbitrary names, error messages, serial-derived keys, addresses or paths.
/// Only the filtered view in HardwareReport::to_json can be serialized.
#[derive(Debug, Clone)]
pub struct ReportDevice {
    pub included: bool,
    usb_features: Option<&'static [Feature]>,
    entry: Entry,
}

#[derive(Debug, Clone, Serialize)]
struct Entry {
    hardware_id: Option<String>,
    model: Option<&'static str>,
    backend: Backend,
    backend_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    accessible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rgb_channels: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fan_ports: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    led_count: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    zone_count: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    empty_zones: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    direct_advertised: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sdk_protocol: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mode: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_owned: Option<bool>,
    results: BTreeMap<Feature, Outcome>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    seconds: BTreeMap<Feature, u32>,
}

impl ReportDevice {
    fn new(backend: Backend, hardware_id: Option<String>) -> Self {
        Self {
            included: false,
            usb_features: None,
            entry: Entry {
                model: hardware_id.as_deref().and_then(identity::model),
                hardware_id,
                backend,
                backend_version: (backend == Backend::Native).then(|| APP_VERSION.to_owned()),
                accessible: None,
                rgb_channels: None,
                fan_ports: None,
                led_count: None,
                zone_count: None,
                empty_zones: None,
                direct_advertised: None,
                sdk_protocol: None,
                mode: None,
                native_owned: None,
                results: BTreeMap::new(),
                seconds: BTreeMap::new(),
            },
        }
    }

    // The existing v1 format has no field for a session source. Report only
    // the same non-unique product ID an owner can enter manually. Never
    // transmit the session key, status, endpoint, live data or inferred success.
    fn from_usb(device: &Controller) -> Self {
        use Feature::*;
        let mut row = Self::new(Backend::Unknown, Some(device.id()));
        row.usb_features = Some(match device.capability {
            Capability::Identify | Capability::Bridge => &[Detection],
            Capability::ProfileSwitch => &[Detection, Wake, Reconnect, Restore],
            Capability::FanSnapshot => &[Detection, Rpm, Reconnect],
            Capability::RivalZones | Capability::NzxtHeaders | Capability::SlFans | Capability::SwafanEx =>
                &[Detection, StaticColor, Zones, Wake, Reconnect, Restore],
            Capability::Chroma if device.has_charge() => &[Detection, StaticColor, Sensors, Wake, Reconnect, Restore],
            Capability::Chroma | Capability::WindowsLighting => &[Detection, StaticColor, Wake, Reconnect, Restore],
            _ if matches!(device.usb, (0x3904, 0xf001) | (0x1532, 0x0f3c)) =>
                &[Detection, Rpm, Wake, Reconnect],
            _ if matches!(device.usb, (0x0c70, 0xf00e) | (0x1e71, 0x3008 | 0x300c | 0x300e | 0x3014)
                    | (0x0b05, 0x1988 | 0x1aa2) | (0x1044,0x7a4d) | (0x264a,0x2329)) => &[Detection, Rpm, Sensors, Wake, Reconnect],
            _ => &[Detection, Sensors, Wake, Reconnect],
        });
        row
    }

    pub fn usb_features(&self) -> Option<&'static [Feature]> {
        self.usb_features
    }

    fn from_hid(device: &DiscoveredDevice) -> Self {
        let mut row = Self::new(Backend::Native, identity::native_id(&device.id));
        row.entry.accessible = Some(device.online);
        row.entry.rgb_channels = Some(device.rgb_channels);
        row.entry.fan_ports = Some(device.fan_ports);
        row
    }

    fn from_sdk(controller: &OpenRgbControllerMeta) -> Option<Self> {
        // A remote server cannot establish the platform of the attached device.
        if controller.remote_sdk || controller.zones.len() > 4096 {
            return None;
        }
        let id = controller.usb_vid_pid.and_then(identity::usb_id);
        let mut row = Self::new(Backend::Openrgb, id);
        row.entry.model = if controller.link.ambiguous {
            None
        } else {
            row.entry
                .hardware_id
                .as_deref()
                .and_then(|id| identity::sdk_model(id, &controller.name))
        };
        row.entry.led_count = Some(u32::try_from(controller.led_count).ok()?);
        row.entry.zone_count = u16::try_from(controller.zones.len()).ok();
        row.entry.empty_zones =
            u16::try_from(controller.zones.iter().filter(|z| z.led_count == 0).count()).ok();
        row.entry.direct_advertised = Some(controller.has_direct_mode);
        if controller.link.valid
            && let Ok(protocol) = u8::try_from(controller.link.protocol)
        {
            row.entry.sdk_protocol = Some(protocol);
            row.entry.native_owned = Some(controller.link.native_owned);
            row.entry.mode = Some(match controller.link.mode {
                OpenRgbModeStatus::Unknown => "unknown",
                OpenRgbModeStatus::DirectAvailable => "direct_available",
                OpenRgbModeStatus::DirectActive => "direct_active",
                OpenRgbModeStatus::DirectRequested => "direct_requested",
                OpenRgbModeStatus::CustomActive => "custom_active",
                OpenRgbModeStatus::CustomRequested => "custom_requested",
                OpenRgbModeStatus::NoDirect => "no_direct",
            });
        }
        Some(row)
    }

    pub fn label(&self) -> String {
        let d = &self.entry;
        let backend = if self.usb_features.is_some() { "USB product ID" } else { d.backend.label() };
        match (d.model, &d.hardware_id) {
            (Some(model), Some(id)) => format!("{model} · {id} · {backend}"),
            (_, Some(id)) => format!("{id} · {backend}"),
            _ => match d.led_count {
                Some(leds) => format!("{backend} · {leds} LEDs · ID unavailable"),
                None => backend.to_owned(),
            },
        }
    }

    pub fn result(&self, feature: Feature) -> Outcome {
        self.entry
            .results
            .get(&feature)
            .copied()
            .unwrap_or(Outcome::Untested)
    }

    pub fn is_kraken_telemetry(&self) -> bool {
        matches!(
            self.entry.backend,
            Backend::LibreHardwareMonitor | Backend::Hwmon
        ) && matches!(
            self.entry.hardware_id.as_deref(),
            Some("1E71:2007" | "1E71:2014")
        )
    }

    pub fn set_result(&mut self, feature: Feature, outcome: Outcome) {
        if self.usb_features.is_some_and(|available| !available.contains(&feature)) {
            return;
        }
        if self.is_kraken_telemetry()
            && !matches!(
                feature,
                Feature::Detection | Feature::Rpm | Feature::Sensors
            )
        {
            return;
        }
        if self.result(feature) != outcome {
            // A timeout and a successful recovery measure different things.
            self.entry.seconds.remove(&feature);
        }
        if outcome == Outcome::Untested {
            self.entry.results.remove(&feature);
        } else {
            self.entry.results.insert(feature, outcome);
        }
    }

    fn can_time(&self, feature: Feature) -> bool {
        matches!(feature, Feature::Wake | Feature::Reconnect)
            && matches!(
                self.result(feature),
                Outcome::Works | Outcome::Partial | Outcome::Failed
            )
    }

    /// Time until recovery, or time waited for an unsuccessful test.
    pub fn seconds(&self, feature: Feature) -> Option<u32> {
        self.entry.seconds.get(&feature).copied()
    }

    pub fn set_seconds(&mut self, feature: Feature, value: Option<u32>) {
        if let Some(seconds) = value.filter(|s| *s <= 86_400 && self.can_time(feature)) {
            self.entry.seconds.insert(feature, seconds);
        } else {
            self.entry.seconds.remove(&feature);
        }
    }
}

#[derive(Debug, Clone)]
pub struct HardwareReport {
    pub devices: Vec<ReportDevice>,
    preview: bool,
    os_version: Option<String>,
}

impl Default for HardwareReport {
    fn default() -> Self {
        Self {
            devices: Vec::new(),
            preview: engine::preview_mode(),
            os_version: identity::os_version(),
        }
    }
}

impl HardwareReport {
    /// Called only when the owner opens the report. Observed capabilities and
    /// accessibility never imply successful control or a passed physical test.
    pub fn from_snapshot(snapshot: &EngineSnapshot, sdk: &[OpenRgbControllerMeta]) -> Self {
        let mut report = Self::default();
        report.preview |= snapshot.config.settings.demo_mode;
        if report.preview {
            return report;
        }
        report.devices.extend(
            snapshot
                .hid_devices
                .iter()
                .take(MAX_DEVICES)
                .map(ReportDevice::from_hid),
        );
        if snapshot.openrgb.connected && snapshot.openrgb.controller_count as usize == sdk.len() {
            report.devices.extend(
                sdk.iter()
                    .take(MAX_DEVICES - report.devices.len())
                    .filter_map(ReportDevice::from_sdk),
            );
        }
        for usb in snapshot.usb_controllers.iter() {
            if report.devices.len() == MAX_DEVICES { break; }
            let id=usb.id();
            // The product-ID-only report cannot distinguish identical devices.
            // Keep the SDK row when its richer local metadata is available.
            if !report.devices.iter().any(|d| d.entry.hardware_id.as_ref()==Some(&id)) {
                report.devices.push(ReportDevice::from_usb(usb));
            }
        }
        let sensors = &snapshot.sensors;
        if report.devices.len() < MAX_DEVICES && sensors.has_live_sensors() {
            let backend = if sensors.has_native_sensors() {
                Backend::Hwmon
            } else if crate::sensors::lhm_is_local(&snapshot.config.settings.lhm_url) {
                Backend::LibreHardwareMonitor
            } else {
                // The platform of a remote monitoring server is unknown.
                return report;
            };
            // The local sensor owner already separated individual coolers.
            // Preserve each row but retain only its non-unique product pair.
            for reading in sensors.kraken_x3(&snapshot.config.settings.lhm_url) {
                if report.devices.len() == MAX_DEVICES {
                    return report;
                }
                let id = match reading.pid {
                    0x2007 => "1E71:2007",
                    0x2014 => "1E71:2014",
                    _ => continue,
                };
                let mut row = ReportDevice::new(backend, Some(id.into()));
                row.entry.model = identity::pilot_model(id);
                report.devices.push(row);
            }
            if report.devices.len() < MAX_DEVICES {
                report.devices.push(ReportDevice::new(backend, None));
            }
        }
        report
    }

    pub fn is_preview(&self) -> bool {
        self.preview
    }

    /// Only call with installed, managed component versions. A device firmware
    /// string or the advertised SDK protocol is not a backend release number.
    pub fn set_installed_versions(&mut self, openrgb: Option<&str>, lhm: Option<&str>) {
        for device in &mut self.devices {
            let version = match device.entry.backend {
                Backend::Openrgb => openrgb,
                Backend::LibreHardwareMonitor => lhm,
                _ => continue,
            };
            device.entry.backend_version = version.and_then(identity::backend_version);
        }
    }

    /// The owner explicitly identifies a missing device. Never derive identity
    /// from a partial PCI ID, arbitrary product name, path or serial number.
    pub fn add_missing(&mut self, id: &str) -> bool {
        let Some(id) = identity::parse_id(id) else {
            return false;
        };
        if self.preview
            || self.devices.len() >= MAX_DEVICES
            || self
                .devices
                .iter()
                .any(|d| d.entry.hardware_id.as_ref() == Some(&id))
        {
            return false;
        }
        let mut device = ReportDevice::new(Backend::Unknown, Some(id));
        device.included = true;
        device.set_result(Feature::Detection, Outcome::Failed);
        self.devices.push(device);
        true
    }

    fn selected(&self) -> impl Iterator<Item = &Entry> {
        self.devices
            .iter()
            .take(MAX_DEVICES)
            .filter(|d| !self.preview && d.included)
            .map(|d| &d.entry)
    }

    pub fn selected_count(&self) -> usize {
        self.selected().count()
    }

    /// Preview and clipboard must use this exact output. There is deliberately
    /// no owner, machine or persistent device identifier in the shared record.
    pub fn to_json(&self) -> String {
        let devices = self.selected().collect::<Vec<_>>();
        let value = serde_json::json!({
            "schema": "airglow.hardware-report.v1",
            "platform": std::env::consts::OS,
            "os_version": self.os_version,
            "app_version": APP_VERSION,
            "preview": self.preview,
            "devices": devices,
        });
        serde_json::to_string_pretty(&value).expect("fixed report schema is JSON")
    }
}

#[cfg(test)]
mod tests;
