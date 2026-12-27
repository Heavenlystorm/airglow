//! Public record format shared by the build-time validator and offline readers.
//! Only individual observations are recorded. An omitted feature remains untested.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub schema_version: u8,
    pub tests: Vec<Evidence>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub id: String,
    pub kind: Kind,
    /// USB VID:PID or PCI VEN:DEV:SUBVEN:SUBDEV. Historical reports may lack an ID.
    pub hardware_id: Option<String>,
    pub model: String,
    pub revision: Option<String>,
    pub firmware: Option<String>,
    pub connection: Connection,
    pub usb_interface: Option<u8>,
    pub platform: Platform,
    pub os_version: Option<String>,
    pub app_version: Option<String>,
    pub backend: Backend,
    pub backend_version: Option<String>,
    pub date: Option<String>,
    pub results: Results,
    pub fan_target: Option<FanTarget>,
    pub zones_tested: Option<u16>,
    pub steps: Vec<String>,
    pub limitations: Vec<String>,
    pub source: String,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Historical,
    Physical,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Windows,
    Linux,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    UsbHid,
    Usb,
    Pci,
    WirelessReceiver,
    Bluetooth,
    Unknown,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Native,
    Openrgb,
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FanTarget {
    Shared,
    Independent,
}

#[derive(Debug, Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    #[default]
    Untested,
    Requested,
    Works,
    Failed,
    Partial,
    NotApplicable,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Results {
    pub detection: Outcome,
    pub static_color: Outcome,
    pub live_effects: Outcome,
    pub zones: Outcome,
    pub rpm: Outcome,
    pub fan_control: Outcome,
    pub sensors: Outcome,
    pub lcd: Outcome,
    pub wake: Outcome,
    pub reconnect: Outcome,
    pub restore: Outcome,
}

impl Results {
    pub fn outcomes(&self) -> [Outcome; 11] {
        [
            self.detection,
            self.static_color,
            self.live_effects,
            self.zones,
            self.rpm,
            self.fan_control,
            self.sensors,
            self.lcd,
            self.wake,
            self.reconnect,
            self.restore,
        ]
    }
}
