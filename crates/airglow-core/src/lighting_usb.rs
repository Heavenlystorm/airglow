//! Controller-specific, local sessions for additional USB products.
//!
//! Scanning sees only OS metadata. No supported PID is automatically opened.
//! The existing fan actuator list, settings files and IPC do not start a
//! session. A live target and an explicit Devices action are both required.

#[cfg(windows)]
mod arrival;
mod bridge;
mod descriptor;
#[cfg(any(windows, test))]
mod dynamic;
#[cfg(any(test, target_os = "linux"))]
mod eruption;
mod family0c70;
mod fans;
mod glorious;
pub(crate) mod hwmon;
mod hyperx;
mod katana;
mod kraken;
mod lhm;
mod lianli;
#[cfg(any(test, target_os = "linux"))]
mod lianli_monitor;
mod nzxt;
#[cfg(any(test, target_os = "linux"))]
mod openrazer;
mod output;
mod psu;
mod scan;
mod service;
mod steelseries;
mod thermaltake;
mod transport;
#[cfg(any(test, target_os = "linux"))]
mod void;

pub use bridge::setup_help;
pub(crate) use scan::Target;
pub(crate) use service::{Environment, Service};
use std::sync::Arc;

type Pair = (u16, u16);
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Copy)]
struct Interface<'a> {
    vid: u16,
    pid: u16,
    release_number: u16,
    manufacturer: &'a str,
    product: &'a str,
    usage_page: u16,
    usage: u16,
    interface: i32,
    output_bytes: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub label: &'static str,
    pub value: f32,
    pub unit: &'static str,
}

/// An ephemeral selection, never a serial-derived ID or an OS path. It
/// expires on disconnect, suspend, manual rescan or a changed interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    Identify,
    Bridge,
    Passive,
    Query,
    Kernel,
    LocalMonitor,
    CachedBattery,
    MouseCharge,
    Battery,
    Headset,
    NzxtHeaders,
    SlFans,
    RivalZones,
    SwafanEx,
    ProfileSwitch,
    FanSnapshot,
    WindowsLighting,
    Chroma,
}

impl Capability {
    pub fn controls_lighting(self) -> bool {
        self.ports() > 0 || self == Self::ProfileSwitch
    }

    pub fn ports(self) -> u8 {
        match self {
            Self::WindowsLighting | Self::Chroma => 1,
            Self::RivalZones => steelseries::PORTS,
            Self::NzxtHeaders => nzxt::PORTS,
            Self::SlFans => lianli::PORTS,
            Self::SwafanEx => thermaltake::PORTS,
            _ => 0,
        }
    }

    pub fn max_per_port(self) -> u8 {
        match self {
            Self::NzxtHeaders | Self::WindowsLighting | Self::RivalZones | Self::Chroma => 1,
            Self::SlFans => lianli::MAX_FANS,
            Self::SwafanEx => (thermaltake::MAX_LEDS / thermaltake::LEDS_PER_FAN) as u8,
            _ => 0,
        }
    }

    pub fn max_total(self) -> u8 {
        if self == Self::SwafanEx {
            (thermaltake::MAX_TOTAL_LEDS / thermaltake::LEDS_PER_FAN) as u8
        } else {
            self.ports() * self.max_per_port()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Available,
    Connecting,
    Monitoring,
    KeepingColor,
    Foreground,
    BatterySample,
    CachedBatterySample,
    HeadsetSample,
    FanSample,
    Switched(bool),
    Sent,
    Stopped,
    Blocked(&'static str),
    Failed(&'static str),
}

impl Status {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Connecting | Self::Monitoring | Self::KeepingColor | Self::Foreground
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Controller {
    pub key: Key,
    pub usb: Pair,
    pub name: &'static str,
    pub capability: Capability,
    pub status: Status,
    pub readings: Arc<[Reading]>,
    pub charge_ready: bool,
    /// Discovery holds off new requests without discarding a draft.
    pub checking_owner: bool,
}

impl Controller {
    #[cfg(test)]
    pub(crate) fn fixture(pair: Pair) -> Self {
        Product::lookup(pair).unwrap().controller(Key(0))
    }

    pub fn has_charge(&self) -> bool {
        #[cfg(target_os = "linux")]
        if self.capability == Capability::Chroma {
            return self.usb.0 == 0x1532 && openrazer::PIDS.contains(&self.usb.1);
        }
        matches!(
            self.capability,
            Capability::Battery | Capability::CachedBattery | Capability::MouseCharge
        )
    }

    pub fn id(&self) -> String {
        format!("{:04X}:{:04X}", self.usb.0, self.usb.1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Light {
    /// Zero-based physical port. The Devices view numbers these from one.
    pub port: u8,
    /// Number of fans on this chain. Always 1 for an NZXT header.
    pub fans: u8,
    pub rgb: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Read(Key),
    Apply(Key, Vec<Light>),
    Switch(Key, bool),
    Stop(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protocol {
    Aqua,
    Arctic,
    Razer,
    Kraken,
    N7,
    LianLi,
    Thermal,
    SteelSeries,
    HyperX,
    Glorious,
    Psu,
    Katana,
    #[cfg(target_os = "linux")]
    Galahad,
    Bridge,
    Held,
    #[cfg(windows)]
    Lamp,
    #[cfg(target_os = "linux")]
    Battery,
    #[cfg(target_os = "linux")]
    Headset,
    #[cfg(target_os = "linux")]
    Chroma,
    #[cfg(target_os = "linux")]
    Eruption,
    #[cfg(target_os = "linux")]
    Ryujin,
    #[cfg(target_os = "linux")]
    Waterforce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Product {
    pair: Pair,
    name: &'static str,
    protocol: Protocol,
}

// Keep the installer, discovery and offline coverage receipt on one bounded
// list. Recognition alone grants no permission or transport.
const REVIEWED: &[Pair] = &[
    (0x03f0, hyperx::PIDS[0]),
    (0x03f0, hyperx::PIDS[1]),
    katana::ID,
    (0x0c70, 0xf00e),
    (0x0c70, 0xf00f),
    (0x0c70, 0xf010),
    (0x0c70, 0xf012),
    lianli::ID,
    steelseries::ID,
    fans::RAZER,
    (0x1e71, 0x200c),
    (0x1e71, 0x2016),
    (0x1e71, 0x201d),
    (0x1e71, 0x3008),
    (0x1e71, 0x300c),
    (0x1e71, 0x300e),
    (0x1e71, 0x3014),
    glorious::ID,
    psu::ID,
    (0x264a, 0x232c),
    (0x264a, 0x232d),
    (0x264a, 0x232e),
    (0x264a, 0x233a),
    fans::ARCTIC,
];

impl Product {
    fn lookup(pair: Pair) -> Option<Self> {
        use Protocol::*;
        if let Some(review) = bridge_product(pair) {
            return Some(Self {
                pair,
                name: review.model,
                protocol: Bridge,
            });
        }
        #[cfg(windows)]
        if let Some(name) = dynamic::model(pair) {
            return Some(Self {
                pair,
                name,
                protocol: Lamp,
            });
        }
        #[cfg(target_os = "linux")]
        if pair.0 == 0x1e7d && eruption::PIDS.contains(&pair.1) {
            return Some(Self {
                pair,
                name: eruption::model(pair.1)?,
                protocol: Eruption,
            });
        }
        #[cfg(target_os = "linux")]
        if pair.0 == 0x1532 && openrazer::LIGHTING_PIDS.contains(&pair.1) {
            return Some(Self {
                pair,
                name: openrazer::model(pair.1)?,
                protocol: Chroma,
            });
        }
        #[cfg(target_os = "linux")]
        if pair.0 == 0x1532 && openrazer::PIDS.contains(&pair.1) {
            return Some(Self {
                pair,
                name: openrazer::model(pair.1)?,
                protocol: Battery,
            });
        }
        #[cfg(target_os = "linux")]
        if pair.0 == 0x1b1c && void::PIDS.contains(&pair.1) {
            return Some(Self {
                pair,
                name: void::model(pair.1)?,
                protocol: Headset,
            });
        }
        #[cfg(target_os = "linux")]
        if let (0x0b05, pid @ (0x1988 | 0x1aa2)) = pair {
            let name = if pid == 0x1988 {
                "ASUS ROG Ryujin II"
            } else {
                "ASUS ROG Ryujin III"
            };
            return Some(Self {
                pair,
                name,
                protocol: Ryujin,
            });
        }
        #[cfg(target_os = "linux")]
        if pair == (0x1044, 0x7a4d) {
            return Some(Self {
                pair,
                name: "Gigabyte AORUS Waterforce X",
                protocol: Waterforce,
            });
        }
        #[cfg(target_os = "linux")]
        if pair == (0x0416, 0x7395) {
            return Some(Self {
                pair,
                name: "Lian Li Galahad II Vision",
                protocol: Galahad,
            });
        }
        if !REVIEWED.contains(&pair) {
            return None;
        }
        let (name, protocol) = match pair {
            katana::ID => ("Creative Sound BlasterX Katana", Katana),
            glorious::ID => ("Glorious Model O- Wireless (receiver)", Glorious),
            psu::ID => ("Thermaltake Toughpower (TTI)", Psu),
            steelseries::ID => (steelseries::name(pair.1)?, SteelSeries),
            (0x03f0, pid) => (hyperx::model(pid)?, HyperX),
            fans::ARCTIC => ("ARCTIC Fan Controller", Arctic),
            fans::RAZER => ("Razer PWM PC Fan Controller", Razer),
            lianli::ID => ("Lian Li UNI FAN SL Redragon", LianLi),
            (0x0c70, pid) => (
                family0c70::name(pid)?,
                if family0c70::input_len(pid).is_some() {
                    Aqua
                } else {
                    Held
                },
            ),
            (0x1e71, pid) if kraken::name(pid).is_some() => (kraken::name(pid)?, Kraken),
            (0x1e71, pid) => (nzxt::name(pid)?, if pid == 0x201d { N7 } else { Held }),
            (0x264a, pid) => (thermaltake::name(pid)?, Thermal),
            _ => return None,
        };
        Some(Self {
            pair,
            name,
            protocol,
        })
    }

    fn capability(self) -> Capability {
        match self.protocol {
            Protocol::Aqua | Protocol::Arctic => Capability::Passive,
            Protocol::Razer | Protocol::Kraken | Protocol::Psu => Capability::Query,
            Protocol::N7 => Capability::NzxtHeaders,
            Protocol::Katana => Capability::ProfileSwitch,
            #[cfg(target_os = "linux")]
            Protocol::Galahad => Capability::FanSnapshot,
            Protocol::LianLi => Capability::SlFans,
            Protocol::Thermal => Capability::SwafanEx,
            Protocol::SteelSeries => Capability::RivalZones,
            Protocol::HyperX | Protocol::Glorious => Capability::MouseCharge,
            Protocol::Held => Capability::Identify,
            Protocol::Bridge => Capability::Bridge,
            #[cfg(windows)]
            Protocol::Lamp => Capability::WindowsLighting,
            #[cfg(target_os = "linux")]
            Protocol::Battery => Capability::Battery,
            #[cfg(target_os = "linux")]
            Protocol::Headset => Capability::Headset,
            #[cfg(target_os = "linux")]
            Protocol::Ryujin | Protocol::Waterforce => Capability::Kernel,
            #[cfg(target_os = "linux")]
            Protocol::Eruption => Capability::CachedBattery,
            #[cfg(target_os = "linux")]
            Protocol::Chroma => Capability::Chroma,
        }
    }

    fn controller(self, key: Key) -> Controller {
        Controller {
            key,
            usb: self.pair,
            name: self.name,
            capability: self.capability(),
            status: Status::Available,
            readings: Arc::default(),
            charge_ready: true,
            checking_owner: false,
        }
    }
}

pub fn bridge_product(pair: Pair) -> Option<&'static crate::catalog::BridgeUsb> {
    crate::catalog::BRIDGE_USB
        .iter()
        .find(|p| pair == (p.vid, p.pid))
}

impl Protocol {
    // Shared by discovery and the Linux installer. Other USB interfaces
    // of composite controllers never inherit these new grants.
    fn interface(self) -> Option<i32> {
        match self {
            Self::SteelSeries => Some(3),
            Self::Katana => Some(4),
            #[cfg(target_os = "linux")]
            Self::Galahad => Some(1),
            Self::HyperX | Self::Glorious => Some(2),
            Self::LianLi | Self::Kraken => Some(1),
            Self::Razer | Self::N7 | Self::Thermal | Self::Psu => Some(0),
            _ => None,
        }
    }
}

/// Additional *hidraw only* installer grants. The Linux Razer fan driver
/// owns interface 0. Never grant the keyboard collection for this product.
pub fn hidraw_products() -> impl Iterator<Item = (u16, u16)> {
    REVIEWED
        .iter()
        .copied()
        .filter_map(Product::lookup)
        .filter(|p| !matches!(p.protocol, Protocol::Held | Protocol::Razer))
        .map(|p| p.pair)
}

/// Compiled capabilities for offline review. A profile still needs the
/// selected interface, report layout, ownership and consent checks.
pub fn reviewed_products() -> impl Iterator<Item = ((u16, u16), &'static str, Capability)> {
    let base = REVIEWED.iter().copied();
    #[cfg(windows)]
    let base = base.chain(dynamic::MODELS.iter().map(|&(pair, _)| pair));
    #[cfg(target_os = "linux")]
    let base = base
        .chain(
            openrazer::PIDS
                .iter()
                .chain(
                    openrazer::LIGHTING_PIDS
                        .iter()
                        .filter(|pid| !openrazer::PIDS.contains(pid)),
                )
                .map(|&pid| (0x1532, pid)),
        )
        .chain(eruption::PIDS.iter().map(|&pid| (0x1e7d, pid)))
        .chain(void::PIDS.iter().map(|&pid| (0x1b1c, pid)))
        .chain([
            (0x0416, 0x7395),
            (0x0b05, 0x1988),
            (0x0b05, 0x1aa2),
            (0x1044, 0x7a4d),
        ]);
    base.filter_map(Product::lookup)
        .map(|p| (p.pair, p.name, p.capability()))
}

/// Bounded, machine-readable receipt. This path cannot enumerate host devices.
pub fn review_json() -> String {
    use serde_json::json;
    let access: std::collections::BTreeSet<_> = hidraw_products().collect();
    let mut rows = Vec::new();
    for (pair, name, kind) in reviewed_products() {
        let path = match kind {
            Capability::Identify => "identity-only",
            Capability::Bridge => "openrgb-feature-probe",
            Capability::NzxtHeaders | Capability::SlFans => "fixed-color",
            Capability::SwafanEx => "direct-color",
            Capability::RivalZones => "volatile-zones",
            Capability::WindowsLighting => "windows-dynamic-lighting",
            Capability::Passive => "passive-telemetry",
            Capability::Query if cfg!(target_os = "linux") && pair == fans::RAZER => "hwmon",
            Capability::Query => "status-query",
            Capability::ProfileSwitch => "profile-light-switch",
            Capability::FanSnapshot => "lianli-fan-snapshot",
            Capability::Kernel => "hwmon",
            Capability::LocalMonitor => "librehardwaremonitor",
            Capability::Battery => "openrazer-battery",
            Capability::MouseCharge => "battery-query",
            Capability::Chroma if pair.1 == 0x0096 => "openrazer-scroll-color",
            Capability::Chroma => "openrazer-static",
            Capability::CachedBattery => "eruption-battery-broadcast",
            Capability::Headset => "headset-sysfs",
        };
        let product = Product::lookup(pair).expect("reviewed product");
        rows.push(
            json!({"id":format!("{:04X}:{:04X}",pair.0,pair.1), "model":name,
            "interface": product.protocol.interface(),
            "path":path, "ports":kind.ports(), "hidraw":access.contains(&pair),
            "local_lhm": lhm::supported(pair), "charge": product.controller(Key(0)).has_charge()}),
        );
    }
    for p in crate::catalog::BRIDGE_USB {
        rows.push(json!({"id":format!("{:04X}:{:04X}",p.vid,p.pid), "model":p.model,
            "path":"openrgb-feature-probe", "detector":p.detector, "requirement":p.requirement, "hidraw":false,
            "linux_access":"optional-per-product"}));
    }
    json!({"schema":"airglow.usb-review.v1", "platform":std::env::consts::OS,
        "app_version":env!("CARGO_PKG_VERSION"), "physical_tests_inferred":false, "devices":rows})
    .to_string()
}

pub(crate) fn discover(api: Option<&hidapi::HidApi>) -> Vec<Target> {
    api.map(scan::enumerate).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn coverage_counts_are_derived_from_the_routes_not_permission_rules() {
        let all: BTreeSet<_> = reviewed_products().map(|(pair, _, _)| pair).collect();
        assert_eq!(
            all.len(),
            REVIEWED.len()
                + if cfg!(target_os = "linux") {
                    openrazer::PIDS.len() + openrazer::LIGHTING_PIDS.len() - 2
                        + eruption::PIDS.len()
                        + void::PIDS.len()
                        + 4
                } else if cfg!(windows) {
                    dynamic::MODELS.len()
                } else {
                    0
                }
        );
        let access: BTreeSet<_> = hidraw_products().collect();
        let existing: BTreeSet<_> = crate::devices::native_usb_products().collect();
        assert!(all.is_disjoint(&existing));
        let bridge: BTreeSet<_> = crate::catalog::BRIDGE_USB
            .iter()
            .map(|p| (p.vid, p.pid))
            .collect();
        assert_eq!(bridge.len(), crate::catalog::BRIDGE_USB.len());
        assert!(bridge.is_disjoint(&all));
        assert!(bridge.is_disjoint(&existing));
        assert!(bridge.is_disjoint(&access));
        assert!(access.is_subset(&all));
        for &pair in &bridge {
            assert_eq!(
                Product::lookup(pair).unwrap().capability(),
                Capability::Bridge
            );
        }
        assert_eq!(access.len(), hidraw_products().count());
        let report: serde_json::Value = serde_json::from_str(&review_json()).unwrap();
        assert_eq!(
            report["devices"].as_array().unwrap().len(),
            all.len() + bridge.len()
        );
        assert_eq!(report["physical_tests_inferred"], false);
        for (pair, _, capability) in reviewed_products() {
            assert_eq!(
                access.contains(&pair),
                !matches!(
                    capability,
                    Capability::Identify
                        | Capability::Chroma
                        | Capability::CachedBattery
                        | Capability::Battery
                        | Capability::Headset
                        | Capability::FanSnapshot
                        | Capability::Kernel
                        | Capability::WindowsLighting
                ) && pair != fans::RAZER
            );
        }
        assert_eq!(
            reviewed_products()
                .filter(|(_, _, c)| c.ports() > 0
                    && !matches!(c, Capability::WindowsLighting | Capability::Chroma))
                .count(),
            7
        );
        for id in [(0x0c70, 0xf00f), (0x1e71, 0x200c), (0x1e71, 0x2016)] {
            assert_eq!(
                Product::lookup(id).unwrap().capability(),
                Capability::Identify
            );
        }
        for id in [
            (0x264a, 0x232b),
            (0x264a, 0x232f),
            (0x1e71, 0x2022),
            (0x0cf2, 0xa105),
            (0x1532, 0x0f3d),
            (0x0c70, 0xf011),
        ] {
            assert!(Product::lookup(id).is_none());
        }
    }
}
