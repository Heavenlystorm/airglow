//! Offline interpretation of the bundled OpenRGB network adapters. No LAN
//! requests, new routes, settings changes, address display or reachability
//! claims. The existing SDK owner remains responsible for configured output.

use super::{OpenRgbControllerMeta, OpenRgbZoneInfo, OpenRgbZoneType};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenRgbNetworkProvider {
    Govee,
    /// DDP also has receivers other than WLED. No product identity on the wire.
    Ddp,
}

impl OpenRgbNetworkProvider {
    pub fn label(self) -> &'static str {
        match self {
            Self::Govee => "Govee LAN",
            Self::Ddp => "DDP",
        }
    }

    /// Help for the owner of the OpenRGB instance. Airglow does not add
    /// entries to the managed backend or enable the vendor's LAN switch.
    pub fn setup(self) -> &'static str {
        match self {
            Self::Govee => {
                "On a trusted network, enable LAN Control for a supported light in Govee Home. Use one OpenRGB instance with a manual Govee entry. Close competing lighting apps."
            }
            Self::Ddp => {
                "Use one DDP sender on a trusted network. For WLED, check realtime reception and the LED count in WLED, then match the count in one OpenRGB DDP entry on port 4048."
            }
        }
    }
}

/// All text is chosen locally. Do not copy controller names, locations or
/// route IDs into network status or reports. They can contain addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenRgbNetworkLighting {
    pub provider: OpenRgbNetworkProvider,
    /// SDK color slots. This is not a measurement of the attached LEDs.
    pub positions: usize,
    pub layout: &'static str,
    pub guidance: &'static str,
    /// A remote SDK peer. A local connection alone does not establish ownership.
    pub external: bool,
}

impl OpenRgbControllerMeta {
    /// Recognize only the pinned layouts, without a probe or device command.
    /// Returning None leaves existing user-configured SDK routing unchanged.
    pub fn network_lighting(&self) -> Option<OpenRgbNetworkLighting> {
        if !self.link.valid
            || !self.link.setup_valid
            || !(5..=6).contains(&self.link.protocol)
            || self.link.flags != 1
            || self.link.native_owned
            || self.usb_vid_pid.is_some()
            || !self.serial.is_empty()
            || !self.has_direct_mode
            || self.link.direct_flags != ((1 << 4) | (1 << 5))
            || self.led_count == 0
            || self.zones.is_empty()
        {
            return None;
        }
        let (provider, layout, guidance) = match self.description.as_str() {
            "Govee Device" => self.govee_layout()?,
            "Distributed Display Protocol Device" => self.ddp_layout()?,
            _ => return None,
        };
        Some(OpenRgbNetworkLighting {
            provider,
            positions: self.led_count,
            layout,
            guidance: if self.link.ambiguous {
                "More than one OpenRGB entry uses this destination. Keep one entry and one sender to prevent competing updates."
            } else {
                guidance
            },
            external: self.remote_sdk,
        })
    }

    fn govee_layout(&self) -> Option<Layout> {
        let [zone] = self.zones.as_slice() else {
            return None;
        };
        if self.vendor != "Govee"
            || self.device_type != 11
            || self.direct_mode_index != Some(1)
            || !private_address(self.location.strip_prefix("IP: ")?)
            || !govee_version(&self.version)
            || !fixed_zone(zone, 0, 0, 0)
            || zone.led_count != self.led_count
        {
            return None;
        }
        let sku = if self.name == "Govee" {
            ""
        } else {
            self.name.strip_prefix("Govee ")?
        };
        let provider = OpenRgbNetworkProvider::Govee;
        // Exact 8e16de2 SKU table. The driver also advertises Direct when it
        // has fallen back to a single SetColor, even with no scan response.
        let (positions, layout) = match sku {
            "H6022" if govee_matrix(zone) => (132, "H6022 · 12 × 11 matrix"),
            "H6046" if govee_bars(zone) => (20, "H6046 · Two 10-position bars"),
            "H6022" | "H6046" => return None,
            _ if !linear(zone) || zone.name != "Govee Strip" => return None,
            "H612F" => (12, "H612F · Linear"),
            "H619A" => (20, "H619A · Linear"),
            "H70B1" => (20, "H70B1 · Linear"),
            "H607C" => (174, "H607C · Linear"),
            "" if self.led_count == 1 => {
                return Some((
                    provider,
                    "No model reply",
                    "OpenRGB has a single color slot and no model ID. Check Wi-Fi and LAN Control in Govee Home before using this entry.",
                ));
            }
            _ if self.led_count == 1
                && sku.len() == 5
                && sku.starts_with('H')
                && sku
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) =>
            {
                return Some((
                    provider,
                    "One color",
                    "OpenRGB uses one color for this model, even in Direct mode. Check LAN Control in Govee Home and use one sender.",
                ));
            }
            _ => return None,
        };
        (self.led_count == positions).then_some((provider, layout, "This layout uses OpenRGB’s Razer-compatible stream. Check LAN Control in Govee Home and stop other senders. Verify the colors on the light."))
    }

    fn ddp_layout(&self) -> Option<Layout> {
        let ip = self.location.strip_prefix("DDP: ")?.strip_suffix(":4048")?;
        if self.device_type != 4
            || !self.vendor.is_empty()
            || !self.version.is_empty()
            || self.direct_mode_index != Some(0)
            || !private_address(ip)
        {
            return None;
        }
        let mut start = 0;
        for (i, zone) in self.zones.iter().enumerate() {
            if !fixed_zone(zone, i, start, 0x3c) || !linear(zone) {
                return None;
            }
            start = start.checked_add(zone.led_count)?;
        }
        if start != self.led_count {
            return None;
        }
        let provider = OpenRgbNetworkProvider::Ddp;
        if self.zones.len() > 1 {
            if self.name != format!("DDP Device Group ({ip})") {
                return None;
            }
            return Some((
                provider,
                "Shared DDP receiver",
                "Multiple entries share one destination. Their output can overlap. Use one OpenRGB entry per receiver and verify its LED count.",
            ));
        }
        if self.name != self.zones[0].name {
            return None;
        }
        Some((
            provider,
            "RGB stream",
            "DDP does not identify its receiver. For WLED, check realtime reception and match its LED count in OpenRGB. Use only one sender.",
        ))
    }
}

type Layout = (OpenRgbNetworkProvider, &'static str, &'static str);

fn private_address(s: &str) -> bool {
    s.parse::<Ipv4Addr>()
        .is_ok_and(|ip| ip.is_private() && !matches!(ip.octets()[3], 0 | 255))
}

fn govee_version(version: &str) -> bool {
    let labels = [
        "BLE Hardware Version:",
        "BLE Software Version:",
        "WiFi Hardware Version:",
        "WiFI Software Version:",
    ];
    let mut fields = version.lines();
    labels
        .iter()
        .all(|label| fields.next().is_some_and(|s| s.starts_with(label)))
        && fields.next().is_none()
}

fn fixed_zone(z: &OpenRgbZoneInfo, index: usize, start: usize, flags: u32) -> bool {
    z.index == index
        && z.start_led == start
        && z.led_count != 0
        && z.led_count == z.setup.configured_leds
        && z.leds_min == z.led_count
        && z.leds_max == z.led_count
        && z.setup.flags == flags
        && z.setup.segments.is_empty()
}

fn linear(z: &OpenRgbZoneInfo) -> bool {
    z.zone_type == OpenRgbZoneType::Linear && z.setup.raw_type == 1 && !z.setup.has_matrix
}

fn matrix(z: &OpenRgbZoneInfo, rows: usize) -> bool {
    z.zone_type == OpenRgbZoneType::Matrix
        && z.setup.raw_type == 2
        && z.setup.has_matrix
        && z.matrix_cols == 12
        && z.matrix_rows == rows
        && z.matrix_map.len() == rows * 12
}

fn govee_matrix(z: &OpenRgbZoneInfo) -> bool {
    z.name == "Govee Matrix"
        && matrix(z, 11)
        && z.matrix_map.iter().enumerate().all(|(i, &v)| {
            let row = 10 - i / 12;
            let col = if row % 2 == 0 { 11 - i % 12 } else { i % 12 };
            v == (row * 12 + col) as i32
        })
}

fn govee_bars(z: &OpenRgbZoneInfo) -> bool {
    z.name == "Light Bars"
        && matrix(z, 10)
        && z.matrix_map
            .as_chunks::<12>()
            .0
            .iter()
            .enumerate()
            .all(|(y, row)| {
                row[0] == 10 + y as i32
                    && row[11] == y as i32
                    && row[1..11].iter().all(|&v| v == -1)
            })
}

#[cfg(test)]
mod tests;
