//! Controller facts and the narrowly audited setup policy. A descriptor can
//! be displayed even when it cannot safely receive a configuration request.
use super::{
    OpenRgbControllerMeta, OpenRgbZoneInfo, OpenRgbZoneType, ZONE_SIZE_EFFECTS_ONLY, hid_location,
    is_placeholder_serial, parse_vid_pid_from_location, parse_zone_id, slugify,
};
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const MANUAL_SIZE: u32 = 1 << 1;
pub(super) const CONFIGURED_SIZE: u32 = 1 << 12;
const LOCAL_CONTROLLER: u32 = 1;
const PER_LED_COLOR: u32 = 1 << 5;
const ENTIRE_DEVICE: u32 = 1 << 10;
const BRIGHTNESS: u32 = 1 << 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbSegment {
    pub name: String,
    pub zone_type: OpenRgbZoneType,
    pub start_led: usize,
    pub led_count: usize,
    pub flags: u32,
    pub matrix_rows: usize,
    pub matrix_cols: usize,
    pub matrix_map: Vec<i32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRgbZoneSetup {
    /// Physical count in the descriptor. May exceed the streaming length
    /// on a channel whose size affects only firmware effects.
    pub configured_leds: usize,
    pub flags: u32,
    pub segments: Vec<OpenRgbSegment>,
    pub raw_type: u32,
    pub has_matrix: bool,
}

impl OpenRgbZoneInfo {
    pub fn effects_only(&self) -> bool {
        self.setup.flags & ZONE_SIZE_EFFECTS_ONLY != 0
    }

    /// The SDK reports a manually configured count, including deliberate zero.
    pub fn manually_configured(&self) -> bool {
        self.setup.flags & CONFIGURED_SIZE != 0
    }

    /// A manual size is recorded in the descriptor. This cannot attest that
    /// OpenRGB successfully wrote its configuration to disk.
    pub fn manual_save(&self) -> bool {
        self.manually_configured()
    }

    pub fn is_resizable(&self) -> bool {
        self.setup.flags & MANUAL_SIZE != 0 && !self.effects_only() && self.leds_min < self.leds_max
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OpenRgbModeStatus {
    #[default]
    Unknown,
    DirectAvailable,
    DirectActive,
    DirectRequested,
    CustomActive,
    CustomRequested,
    NoDirect,
}

impl OpenRgbModeStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Mode unknown",
            Self::DirectAvailable => "Direct available",
            Self::DirectActive => "Direct active in OpenRGB",
            Self::DirectRequested => "Direct requested",
            Self::CustomActive => "Custom active in OpenRGB",
            Self::CustomRequested => "Custom requested, unverified",
            Self::NoDirect => "No Direct mode advertised",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenRgbLink {
    /// Negotiated streaming protocol and the server's advertised maximum.
    pub protocol: u32,
    pub server_protocol: u32,
    pub flags: u32,
    /// Ephemeral, per-inventory token. Never persist as a physical identity.
    pub session_id: u64,
    /// Path-based key captured by discovery for older routes and dismissals.
    /// Keep it out of public reports just like the raw controller location.
    pub location_alias: Option<String>,
    pub mode: OpenRgbModeStatus,
    pub direct_flags: u32,
    pub ambiguous: bool,
    pub native_owned: bool,
    pub valid: bool,
    /// Strict identity and buffer checks for configuration writes. Ordinary
    /// legacy description parsing is deliberately more permissive.
    pub setup_valid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRgbResizeRequest {
    /// Snapshot from discovery, including the then-current inventory token.
    pub controller: OpenRgbControllerMeta,
    pub zone_index: usize,
    pub led_count: usize,
    pub confirmed: bool,
}

pub(super) fn mark_inventory(metas: &mut [OpenRgbControllerMeta]) {
    use std::collections::HashMap;
    static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);
    let id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    // OpenRGB's saved HID configuration matches the serial, ignoring location.
    // Count keys once so this stays linear even for long SDK identity strings.
    let mut serials = HashMap::new();
    let mut paths = HashMap::new();
    let mut destinations = HashMap::new();
    let mut paired_razers = 0;
    for meta in &*metas {
        let serial = slugify(&meta.serial);
        if !is_placeholder_serial(&serial) {
            *serials.entry(serial).or_insert(0) += 1;
        }
        if let Some(path) = hid_location(&meta.location) {
            *paths
                .entry(crate::devices::physical_hid_key(path))
                .or_insert(0) += 1;
        }
        if meta.location.starts_with("DDP: ") || meta.location.starts_with("IP: ") {
            *destinations.entry(meta.location.clone()).or_insert(0) += 1;
        }
        if meta.name == "Razer Chroma Addressable RGB Controller" {
            paired_razers += 1;
        }
    }
    for meta in metas {
        meta.link.session_id = id;
        meta.link.ambiguous = serials.get(&slugify(&meta.serial)) > Some(&1)
            || destinations.get(&meta.location) > Some(&1)
            || hid_location(&meta.location)
                .is_some_and(|p| paths.get(&crate::devices::physical_hid_key(p)) > Some(&1))
            // The ARGB detector pairs two interfaces. The descriptor only
            // identifies the first, so multiple such controllers are unsafe.
            || (paired_razers > 1 && meta.name == "Razer Chroma Addressable RGB Controller");
    }
}

// OpenRGB pairs two interfaces on the Razer controller. Its SDK path must
// identify interface zero, the same interface as the Windows mi_00 key.
// Don't read interface attributes for products that don't need them.
#[cfg(any(test, target_os = "linux"))]
fn sysfs_usb_id(hid: &str, interface: impl FnOnce() -> Option<String>) -> Option<(u16, u16)> {
    let pair = parse_vid_pid_from_location(hid)?;
    if pair == (0x1532, 0x0f1f) && !matches!(interface()?.as_str(), "00" | "00\n") {
        return None;
    }
    Some(pair)
}

#[test]
fn linux_razer_requires_interface_zero_without_opening_a_device() {
    let node = "0003:1532:0F1F.0007";
    assert_eq!(
        sysfs_usb_id(node, || Some("00\n".into())),
        Some((0x1532, 0x0f1f))
    );
    for interface in [
        None,
        Some("01\n"),
        Some("0"),
        Some("00\n01"),
        Some("00\n\n"),
        Some("unknown"),
    ] {
        assert_eq!(sysfs_usb_id(node, || interface.map(str::to_owned)), None);
    }
    assert_eq!(
        sysfs_usb_id("0003:1B1C:0C0B.0001", || panic!("unexpected lookup")),
        Some((0x1b1c, 0x0c0b))
    );
    assert_eq!(
        sysfs_usb_id("0005:1532:0F1F.0007", || panic!("not USB")),
        None
    );
}

/// A local Linux HID descriptor carries /dev/hidrawN, not a VID/PID. Resolve
/// only a numeric node through sysfs. Never open the HID device here.
pub(super) fn local_usb_id(location: &str) -> Option<(u16, u16)> {
    #[cfg(all(target_os = "linux", not(test)))]
    if let Some(number) = hid_location(location)?.strip_prefix("/dev/hidraw") {
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let file =
            std::fs::canonicalize(format!("/sys/class/hidraw/hidraw{number}/device")).ok()?;
        return sysfs_usb_id(file.file_name()?.to_str()?, || {
            std::fs::read_to_string(file.parent()?.join("bInterfaceNumber")).ok()
        });
    }
    parse_vid_pid_from_location(location)
}

struct Model {
    channels: usize,
    limit: usize,
    prefix: &'static str,
    usable: usize,
    total_limit: usize,
}

fn supported_hid_path(location: &str, vid_pid: (u16, u16)) -> bool {
    let Some(path) = location.strip_prefix("HID: ") else {
        return false;
    };
    if let Some(index) = path.strip_prefix("/dev/hidraw") {
        return !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit());
    }
    let path = path.to_ascii_lowercase();
    let Some((device, instance)) = path
        .strip_prefix(r"\\?\hid#")
        .and_then(|s| s.split_once('#'))
    else {
        return false;
    };
    let ids = format!("vid_{:04x}&pid_{:04x}", vid_pid.0, vid_pid.1);
    !instance.starts_with('#')
        && !instance.is_empty()
        && device
            .strip_prefix(&ids)
            .is_some_and(|tail| tail.is_empty() || tail.starts_with('&'))
        && (vid_pid != (0x1532, 0x0f1f)
            || device
                .split('&')
                .filter_map(|s| s.strip_prefix("mi_"))
                .eq(["00"]))
}

fn firmware_shape(version: &str, count: usize) -> bool {
    let mut parts = version.split('.');
    // Both reviewed drivers format raw bytes with std::to_string. A
    // zero-filled version can also mean the firmware query had no reply.
    let mut nonzero = false;
    for _ in 0..count {
        let Some(part) = parts.next() else {
            return false;
        };
        let Ok(value) = part.parse::<u8>() else {
            return false;
        };
        if part.starts_with('+') || (part.len() > 1 && part.starts_with('0')) {
            return false;
        }
        nonzero |= value != 0;
    }
    nonzero && parts.next().is_none()
}

impl OpenRgbControllerMeta {
    // Older profiles used just a model slug. Identical units with a shared
    // serial can instead have previous path-qualified or serial-only keys.
    pub(super) fn matches_route_key(&self, slug: &str, key: Option<&str>) -> bool {
        if self.slug != slug {
            return false;
        }
        let Some(key) = key else { return true };
        if key == self.location_key || Some(key) == self.link.location_alias.as_deref() {
            return true;
        }
        let serial = slugify(&self.serial);
        !is_placeholder_serial(&serial) && key == serial
    }

    /// Same identity test used by the SDK router, including model-only and
    /// historical path dismissals. Does not resolve filesystem paths here.
    pub fn matches_zone_dismissal(&self, zone_index: usize, id: &str) -> bool {
        parse_zone_id(id).is_some_and(|(slug, key, index)| {
            index as usize == zone_index && self.matches_route_key(slug, key)
        })
    }

    /// Return all and only the recorded exclusions for this output. Removing
    /// a model-wide exclusion must not also restore an identical sibling,
    /// including an offline unit still represented by saved layout keys.
    pub fn restorable_dismissals(
        &self,
        zone_index: usize,
        dismissed_ids: &[String],
        controllers: &[Self],
        active_zone_ids: &[String],
    ) -> Result<Vec<String>, String> {
        if self.link.ambiguous
            || self
                .zones
                .get(zone_index)
                .is_none_or(|z| z.index != zone_index)
            || !controllers.contains(self)
        {
            return Err(
                "The output identity changed or is ambiguous. Rescan before restoring it.".into(),
            );
        }
        let mut restore = Vec::new();
        for id in dismissed_ids {
            let Some((slug, key, index)) = parse_zone_id(id) else {
                continue;
            };
            if zone_index != index as usize || !self.matches_route_key(slug, key) {
                continue;
            }
            if controllers
                .iter()
                .filter(|c| c.matches_route_key(slug, key))
                .count()
                != 1
                || (key.is_none()
                    && (self.remote_sdk
                        || active_zone_ids
                            .iter()
                            .chain(dismissed_ids)
                            .filter_map(|s| parse_zone_id(s))
                            .any(|(other, loc, _)| {
                                other == slug && !self.matches_route_key(other, loc)
                            })))
            {
                return Err("This older removal can also affect another controller. Airglow cannot restore this output separately.".into());
            }
            restore.push(id.clone());
        }
        if restore.is_empty() {
            return Err("This output has no matching removal to restore.".into());
        }
        Ok(restore)
    }

    fn audited_model(&self) -> Option<Model> {
        let vid_pid = self.usb_vid_pid?;
        if !supported_hid_path(&self.location, vid_pid) {
            return None;
        }
        let flags = match self.vendor.as_str() {
            "Corsair" if firmware_shape(&self.version, 3) => PER_LED_COLOR | ENTIRE_DEVICE,
            "Nollie" if self.version.is_empty() => PER_LED_COLOR,
            "Razer"
                if self
                    .version
                    .strip_prefix('v')
                    .is_some_and(|s| firmware_shape(s, 2)) =>
            {
                PER_LED_COLOR | BRIGHTNESS
            }
            _ => return None,
        };
        if self.link.direct_flags != flags {
            return None;
        }
        self.reviewed_driver()
    }

    /// These drivers use controller-wide buffers, activation or latch
    /// packets. This restriction on streaming is independent of permission
    /// to resize, including on an external server or older firmware.
    pub fn requires_full_frame(&self) -> bool {
        self.reviewed_driver().is_some()
    }

    fn reviewed_driver(&self) -> Option<Model> {
        if self.device_type != 4 {
            return None;
        }
        let (vid_pid, channels, limit, prefix, usable, total_limit) = match (
            self.vendor.as_str(),
            self.name.as_str(),
            self.description.as_str(),
        ) {
            ("Corsair", "Corsair Lighting Node Pro", "Corsair Lighting Node Device") => {
                ((0x1b1c, 0x0c0b), 2, 204, "Corsair RGB Header ", 2, 408)
            }
            // The common driver enumerates two even on the single-port Core.
            ("Corsair", "Corsair Lighting Node Core", "Corsair Lighting Node Device") => {
                ((0x1b1c, 0x0c1a), 2, 204, "Corsair RGB Header ", 1, 204)
            }
            ("Nollie", "Nollie 8CH", "Nollie Controller Device") => {
                ((0x16d2, 0x1f01), 8, 126, "Channel ", 8, 8 * 126)
            }
            ("Nollie", "Nollie 16CH", "Nollie Controller Device") => {
                ((0x3061, 0x4716), 16, 256, "Channel ", 16, 16 * 256)
            }
            ("Razer", "Razer Chroma Addressable RGB Controller", "Razer Addressable Device") => {
                ((0x1532, 0x0f1f), 6, 80, "Channel ", 6, 240)
            }
            _ => return None,
        };
        // A remote Linux descriptor can carry only a hidraw path. Apply
        // the conservative streaming restriction to that exact driver
        // shape, but never infer a USB ID for configuration or ownership.
        if !self.usb_vid_pid.map_or_else(
            || supported_hid_path(&self.location, vid_pid),
            |id| id == vid_pid,
        ) {
            return None;
        }
        Some(Model {
            channels,
            limit,
            prefix,
            usable,
            total_limit,
        })
    }

    /// Descriptor-only policy. The worker must also confirm ownership of the
    /// actual stream, current inventory, dismissal state and requested size.
    pub fn resize_support(&self, zone_index: usize) -> Result<(), String> {
        let zone = self
            .zones
            .get(zone_index)
            .ok_or("Channel no longer present. Rescan.")?;
        if self.remote_sdk || self.link.flags != LOCAL_CONTROLLER {
            return Err("Only a local physical OpenRGB controller can be configured.".into());
        }
        if self.link.native_owned {
            return Err("Airglow already controls this device over USB.".into());
        }
        if !self.link.valid
            || !self.link.setup_valid
            || !(5..=6).contains(&self.link.protocol)
            || self.link.server_protocol != 6
        {
            return Err("Setup needs the managed OpenRGB SDK 6 service.".into());
        }
        if zone.effects_only() {
            return Err("This count only affects firmware effects.".into());
        }
        if !zone.is_resizable() {
            return Err("OpenRGB does not advertise an adjustable per-LED count.".into());
        }
        let serial = slugify(&self.serial);
        if self.link.ambiguous
            || is_placeholder_serial(&serial)
            || serial != self.location_key
            || self.location.contains('\u{fffd}')
            || self.serial.contains('\u{fffd}')
            || !self.location.starts_with("HID: ")
            || self.usb_vid_pid.is_none()
        {
            return Err("The controller needs a unique hardware identity. Rescan.".into());
        }
        let model = self
            .audited_model()
            .ok_or("Use the OpenRGB zone editor for this model.")?;
        if self.device_type != 4
            || self.direct_mode_index != Some(0)
            || !self.has_direct_mode
            || self.zones.len() != model.channels
            || zone_index >= model.usable
        {
            return Err(
                "This controller or output does not match the reviewed hardware layout.".into(),
            );
        }
        let mut total = 0;
        for (i, z) in self.zones.iter().enumerate() {
            // The pinned drivers all expose the five editable properties
            // (bits 1..5). Refuse renamed, segmented or remapped layouts.
            if z.index != i
                || z.name != format!("{}{}", model.prefix, i + 1)
                || z.setup.raw_type != 1
                || z.zone_type != OpenRgbZoneType::Linear
                || z.leds_min != 0
                || z.leds_max != model.limit
                || z.led_count > model.limit
                || z.setup.configured_leds != z.led_count
                || z.start_led != total
                || (i >= model.usable && z.led_count > 0)
                || z.setup.flags & !CONFIGURED_SIZE != 0x3e
                || !z.setup.segments.is_empty()
                || z.setup.has_matrix
                || !z.matrix_map.is_empty()
                || (z.led_count != 0 && !z.manually_configured())
            {
                return Err(
                    "The channel layout has changed or uses custom settings. Use OpenRGB.".into(),
                );
            }
            total += z.led_count;
        }
        if total != self.led_count || total > model.total_limit {
            return Err("The configured output lengths do not match this controller.".into());
        }
        Ok(())
    }

    pub fn resize_limit(&self, zone_index: usize) -> Result<usize, String> {
        self.resize_support(zone_index)?;
        let zone = &self.zones[zone_index];
        let model = self.audited_model().ok_or("Unrecognized OpenRGB device.")?;
        let limit = zone
            .leds_max
            .min(crate::geometry::MAX_ZONE_STRIP_LEDS)
            .min(model.total_limit - (self.led_count - zone.led_count));
        if limit == 0 {
            return Err("The other channels already use the full LED allowance.".into());
        }
        Ok(limit)
    }
}
