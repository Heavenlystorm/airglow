//! Enumeration never opens a device. Session workers recheck the selected
//! endpoint after opening it, including the OS report descriptor.

use super::{
    Interface, Product, Protocol, Result, descriptor::Reports, family0c70, fans, kraken, lianli,
    nzxt, thermaltake,
};
use std::ffi::CString;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub(super) product: Product,
    pub(super) path: CString,
    pub(super) node: String,
    physical: String,
    release: u16,
    manufacturer: String,
    description: String,
    page: u16,
    usage: u16,
    interface: i32,
    ambiguous: bool,
    #[cfg(windows)]
    arrival: Option<u64>,
}

// No OS paths, descriptor strings or derived unique IDs in diagnostics.
impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("product", &self.product)
            .finish_non_exhaustive()
    }
}

fn physical_node(path: &str) -> String {
    #[cfg(target_os = "linux")]
    if let Some(number) = path.strip_prefix("/dev/hidraw")
        && !number.is_empty()
        && number.bytes().all(|n| n.is_ascii_digit())
        && let Ok(node) = std::fs::canonicalize(format!("/sys/class/hidraw/hidraw{number}/device"))
    {
        // Keep the HID allocation number too, so reconnecting to the same USB
        // port and recycled hidraw path does not inherit the old selection.
        return node.to_string_lossy().into_owned();
    }
    crate::devices::physical_hid_key(path)
}

impl Target {
    fn from_hid(info: &hidapi::DeviceInfo) -> Option<Self> {
        if !matches!(info.bus_type(), hidapi::BusType::Usb) {
            return None;
        }
        let product = Product::lookup((info.vendor_id(), info.product_id()))?;
        #[cfg(windows)]
        if product.protocol == Protocol::Lamp
            && !super::dynamic::collection(
                product.pair,
                info.usage_page(),
                info.usage(),
                info.interface_number(),
            )
        {
            return None;
        }
        // HIDAPI can list a separate keyboard, display or system collection
        // for the same product. Do not present it as a second controller.
        let expected = product.protocol.interface();
        if let Some(number) = expected
            && info.interface_number() >= 0
            && info.interface_number() != number
        {
            return None;
        }
        let path = info.path().to_str().ok()?;
        if path.is_empty() {
            return None;
        }
        let node = physical_node(path);
        #[cfg(target_os = "linux")]
        if matches!(
            product.protocol,
            Protocol::Ryujin | Protocol::Waterforce | Protocol::Headset
        ) {
            return None;
        }
        #[cfg(target_os = "linux")]
        let physical = if matches!(
            product.protocol,
            Protocol::Chroma | Protocol::Battery | Protocol::Eruption
        ) {
            // The daemon returns one object per physical device. Multiple HID
            // interfaces of the same mouse are not separate battery targets.
            let actual = std::path::Path::new(&node);
            if !actual.starts_with("/sys/devices") {
                return None;
            }
            actual.parent()?.parent()?.to_str()?.to_owned()
        } else {
            node.clone()
        };
        #[cfg(not(target_os = "linux"))]
        let physical = node.clone();
        Some(Self {
            product,
            path: info.path().to_owned(),
            node,
            physical,
            #[cfg(windows)]
            arrival: if matches!(product.protocol, Protocol::Bridge | Protocol::Held) {
                None
            } else {
                super::arrival::for_interface(path, product.pair)
            },
            release: info.release_number(),
            manufacturer: info.manufacturer_string().unwrap_or_default().into(),
            description: info.product_string().unwrap_or_default().into(),
            page: info.usage_page(),
            usage: info.usage(),
            interface: info.interface_number(),
            ambiguous: false,
        })
    }

    pub(super) fn unique(&self) -> bool {
        !self.ambiguous
    }

    pub(super) fn display_name(&self) -> &'static str {
        if self.product.protocol == Protocol::Thermal && self.description != "LEDFanBox" {
            "Thermaltake controller (shared ID)"
        } else if self.product.protocol == Protocol::Psu && self.description != "TTI" {
            "Thermaltake DPS G (shared ID)"
        } else if self.product.protocol == Protocol::Glorious
            && !super::glorious::eligible(&self.info(0))
        {
            "Wireless mouse receiver (shared ID)"
        } else {
            self.product.name
        }
    }

    pub(super) fn same_location(&self, sdk: &str) -> bool {
        let Some(device) = self.path.to_str().ok().filter(|v| !v.is_empty()) else {
            return false;
        };
        let Some(path) = sdk.strip_prefix("HID:").map(str::trim) else {
            return false;
        };
        crate::devices::physical_hid_key(device) == crate::devices::physical_hid_key(path)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn galahad_port(&self) -> Option<&str> {
        if self.product.protocol != Protocol::Galahad || self.interface != 1 || self.ambiguous {
            return None;
        }
        let path = std::path::Path::new(&self.node);
        if !path.starts_with("/sys/devices") {
            return None;
        }
        let hid = path.file_name()?.to_str()?;
        let (id, index) = hid.split_once('.')?;
        if !id.eq_ignore_ascii_case("0003:0416:7395")
            || index.len() != 4
            || !index.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return None;
        }
        let interface = path.parent()?;
        let port = interface.parent()?.file_name()?.to_str()?;
        let (bus, chain) = port.split_once('-')?;
        let field = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if port.len() > 64
            || !field(bus)
            || !chain.split('.').all(field)
            || interface.file_name()?.to_str()? != format!("{port}:1.1")
        {
            return None;
        }
        Some(port)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn unclaimed(&self) -> bool {
        // A kernel driver can own an interface even when all of its probes
        // are disconnected. It is never safe to infer that a missing reading
        // grants permission to bypass the driver.
        let node = std::path::Path::new(&self.node);
        if !node.starts_with("/sys/devices") {
            return false;
        }
        std::fs::canonicalize(node.join("driver"))
            .is_ok_and(|driver| driver == std::path::Path::new("/sys/bus/hid/drivers/hid-generic"))
    }

    fn info(&self, output_bytes: usize) -> Interface<'_> {
        Interface {
            vid: self.product.pair.0,
            pid: self.product.pair.1,
            release_number: self.release,
            manufacturer: &self.manufacturer,
            product: &self.description,
            interface: self.interface,
            usage_page: self.page,
            usage: self.usage,
            output_bytes,
        }
    }

    #[cfg(windows)]
    pub(super) fn same_arrival(&self) -> bool {
        self.arrival.is_some_and(|stamp| {
            self.path
                .to_str()
                .ok()
                .and_then(|path| super::arrival::for_interface(path, self.product.pair))
                == Some(stamp)
        })
    }

    // Only the intended HID function can enter the transport, even when the
    // same physical unit also exposes a keyboard, mouse or display.
    pub(super) fn eligible(&self) -> bool {
        let pid = self.product.pair.1;
        if self.ambiguous {
            return false;
        }
        #[cfg(windows)]
        if self.arrival.is_none() {
            return false;
        }
        #[cfg(windows)]
        if self.product.protocol == Protocol::Lamp {
            return super::dynamic::collection(
                self.product.pair,
                self.page,
                self.usage,
                self.interface,
            );
        }
        if self.page < 0xff00 {
            return false;
        }
        match self.product.protocol {
            Protocol::SteelSeries => super::steelseries::eligible(&self.info(65)),
            Protocol::Katana => super::katana::eligible(&self.info(65)),
            Protocol::Glorious => super::glorious::eligible(&self.info(0)),
            Protocol::Psu => super::psu::eligible(&self.info(65)),
            Protocol::HyperX => super::hyperx::eligible(&self.info(65)),
            Protocol::N7 => nzxt::accepts(&self.info(64)),
            Protocol::Thermal => thermaltake::accepts(&self.info(193)),
            Protocol::LianLi => self.interface == 1 && (self.page, self.usage) == (0xff72, 0xa1),
            Protocol::Razer => {
                self.interface == 0
                    && self.release == 0x0200
                    && self.manufacturer == "Razer"
                    && self.description == "Razer PWM PC Fan Controller"
            }
            Protocol::Kraken => {
                kraken::accepts(&self.info(kraken::input_len(pid).unwrap_or_default()))
            }
            Protocol::Arctic | Protocol::Aqua => true,
            Protocol::Held | Protocol::Bridge => false,
            #[cfg(windows)]
            Protocol::Lamp => false,
            #[cfg(target_os = "linux")]
            Protocol::Chroma
            | Protocol::Eruption
            | Protocol::Battery
            | Protocol::Headset
            | Protocol::Ryujin
            | Protocol::Waterforce
            | Protocol::Galahad => false,
        }
    }

    pub(super) fn check(&self, reports: &Reports) -> bool {
        if !self.eligible() || reports.collection != (self.page, self.usage) {
            return false;
        }
        let pid = self.product.pair.1;
        let output = |id| reports.output.get(&id).copied().unwrap_or_default();
        let input = |id| reports.input.get(&id).copied();
        // Windows pads reports to the collection maximum. Reject a layout
        // that would enlarge the bytes sent or truncate a status reply.
        let fits = |size| {
            reports
                .input
                .values()
                .chain(reports.output.values())
                .all(|n| *n <= size)
        };
        match self.product.protocol {
            Protocol::N7 => {
                fits(64)
                    && nzxt::accepts(&self.info(output(0x2a)))
                    && [0x10, 0x20].into_iter().all(|id| output(id) == 64)
                    && [0x11, 0x21, 0x2b]
                        .into_iter()
                        .all(|id| input(id) == Some(64))
                    && [0x28, 0x60, 0x62, 0x66]
                        .into_iter()
                        .all(|id| output(id) == 0)
            }
            Protocol::Thermal => {
                thermaltake::accepts(&self.info(output(0)))
                    && reports.only_output(0, 193)
                    && input(0) == Some(64)
            }
            Protocol::SteelSeries => super::steelseries::accepts(&self.info(output(0)), reports),
            Protocol::Katana => super::katana::accepts(&self.info(output(0)), reports),
            Protocol::Glorious => super::glorious::accepts(&self.info(0), reports),
            Protocol::Psu => super::psu::accepts(&self.info(output(0)), reports),
            Protocol::HyperX => super::hyperx::accepts(&self.info(output(0)), reports),
            Protocol::LianLi => lianli::accepts(&self.info(output(0xe0)), reports),
            Protocol::Razer => fans::razer_interface(&self.info(0), reports),
            Protocol::Kraken => {
                fits(output(0x74))
                    && kraken::accepts(&self.info(output(0x74)))
                    && input(0x75) == kraken::input_len(pid)
            }
            Protocol::Arctic => input(1) == Some(32),
            Protocol::Aqua => input(1).is_some() && input(1) == family0c70::input_len(pid),
            Protocol::Held | Protocol::Bridge => false,
            #[cfg(windows)]
            Protocol::Lamp => false,
            #[cfg(target_os = "linux")]
            Protocol::Chroma
            | Protocol::Eruption
            | Protocol::Battery
            | Protocol::Headset
            | Protocol::Ryujin
            | Protocol::Waterforce
            | Protocol::Galahad => false,
        }
    }

    pub(super) fn recheck_opened(&self, device: &hidapi::HidDevice) -> Result<Reports> {
        let info = device
            .get_device_info()
            .map_err(|_| "Could not confirm the open device.")?;
        if Self::from_hid(&info).as_ref() != Some(self) {
            return Err("The USB device changed. Rescan and select it again.");
        }
        let mut bytes = [0; super::descriptor::BUFFER];
        let count = device
            .get_report_descriptor(&mut bytes)
            .map_err(|_| "The HID descriptor is unavailable.")?;
        bytes
            .get(..count)
            .and_then(Reports::parse)
            .filter(|r| self.check(r))
            .ok_or("This HID report layout has not been verified. No commands were sent.")
    }

    pub(super) fn restriction(&self) -> Option<&'static str> {
        match self.product.protocol {
            #[cfg(target_os = "linux")]
            Protocol::Chroma | Protocol::Eruption | Protocol::Battery | Protocol::Headset => self
                .ambiguous
                .then_some("More than one device has this ID. Connect one unit at a time."),
            #[cfg(target_os = "linux")]
            Protocol::Galahad => self
                .galahad_port()
                .is_none()
                .then_some("Connect one Galahad II Vision to a verified USB port and rescan."),
            Protocol::Bridge => Some("OpenRGB must confirm a compatible lighting protocol."),
            Protocol::Held if self.product.pair.0 == 0x0c70 => {
                Some("Identified only. A reversible lighting protocol is still unverified.")
            }
            Protocol::Held => Some("Identified only. This board needs a verified header protocol."),
            Protocol::Thermal if self.description != "LEDFanBox" => {
                Some("Only the SWAFAN EX LEDFanBox is eligible. LedBox shares this ID.")
            }
            _ if self.ambiguous => {
                Some("More than one USB interface matches. Connect one unit at a time and rescan.")
            }
            #[cfg(windows)]
            _ if self.arrival.is_none() => {
                Some("Windows could not confirm the USB connection. Reconnect and rescan.")
            }
            _ if !self.eligible() => {
                Some("This USB revision or interface is not approved for access.")
            }
            Protocol::Razer if cfg!(target_os = "linux") => {
                Some("Waiting for RPM readings from the Linux hardware monitor.")
            }
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(pair: (u16, u16), path: &str) -> Self {
        Self {
            product: Product::lookup(pair).unwrap(),
            path: CString::new(path).unwrap(),
            node: crate::devices::physical_hid_key(path),
            physical: crate::devices::physical_hid_key(path),
            release: 0x0100,
            manufacturer: "TT".into(),
            description: "LEDFanBox".into(),
            page: 0xff00,
            usage: 1,
            interface: 0,
            ambiguous: false,
            #[cfg(windows)]
            arrival: Some(1),
        }
    }
}

fn unique_candidates(mut devices: Vec<Target>) -> Vec<Target> {
    devices.sort_by(|a, b| {
        a.product
            .pair
            .cmp(&b.product.pair)
            .then(a.physical.cmp(&b.physical))
            .then(a.path.cmp(&b.path))
    });
    let mut result: Vec<Target> = Vec::new();
    for group in
        devices.chunk_by(|a, b| a.product.pair == b.product.pair && a.physical == b.physical)
    {
        let mut eligible = group.iter().filter(|target| target.eligible());
        let mut selected = eligible.next().unwrap_or(&group[0]).clone();
        if eligible.any(|t| t != &selected) {
            selected.ambiguous = true;
        }
        #[cfg(target_os = "linux")]
        if matches!(
            selected.product.protocol,
            Protocol::Chroma
                | Protocol::Eruption
                | Protocol::Battery
                | Protocol::Headset
                | Protocol::Galahad
        ) && let Some(previous) = result.last_mut()
            && previous.product.pair == selected.product.pair
        {
            previous.ambiguous = true;
            continue;
        }
        if selected.product.protocol == Protocol::Bridge
            && result.last().is_some_and(|t| t.product == selected.product)
        {
            continue;
        }
        result.push(selected);
    }
    // The UI intentionally shows neither paths nor serials. Two identical
    // lighting endpoints would be indistinguishable, so require disconnection
    // of the extra unit (or another switch ID) before allowing an Apply.
    for family in result.chunk_by_mut(|a, b| a.product.pair == b.product.pair) {
        if family.len() > 1
            && family[0].product.capability().controls_lighting()
            && family.iter().filter(|t| t.eligible()).count() > 1
        {
            for target in family {
                target.ambiguous = true;
            }
        }
    }
    result
}

pub(super) fn enumerate(api: &hidapi::HidApi) -> Vec<Target> {
    let targets: Vec<_> = api.device_list().filter_map(Target::from_hid).collect();
    #[cfg(target_os = "linux")]
    let targets = targets
        .into_iter()
        .chain(
            super::void::devices()
                .into_iter()
                .filter_map(|(pid, node)| {
                    Some(Target {
                        product: Product::lookup((0x1b1c, pid))?,
                        path: CString::default(),
                        physical: node.clone(),
                        node,
                        release: 0,
                        manufacturer: String::new(),
                        description: String::new(),
                        page: 0,
                        usage: 0,
                        interface: -1,
                        ambiguous: false,
                    })
                }),
        )
        .collect();
    unique_candidates(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ambiguous_collections_are_never_combined_or_opened() {
        let t = Target::fixture((0x264a, 0x232e), "first&col01#abc");
        let u = Target::fixture(t.product.pair, "first&col02#abc");
        let second = Target::fixture(t.product.pair, "second&col01#abc");
        let result = unique_candidates(vec![u, t.clone(), second.clone()]);
        assert_eq!(result.len(), 2);
        assert!(result[0].ambiguous);
        assert!(!result[0].eligible());
        assert_eq!(result[1], second);
        assert!(second.eligible());
        assert!(!format!("{t:?}").contains("abc"));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn galahad_uses_one_exact_physical_hid_port_only() {
        let path = "/sys/devices/pci/usb1/1-2.3/1-2.3:1.1/0003:0416:7395.0098";
        let t = Target {
            node: path.to_string(),
            interface: 1,
            ..Target::fixture((0x0416, 0x7395), "one")
        };
        assert_eq!(t.galahad_port(), Some("1-2.3"));
        for node in [
            path.replace("1.1/", "1.0/"),
            path.replace("0003", "0005"),
            path.replace("7395", "7391"),
            path.replace("/1-2.3/", "/3-2.3/"),
            path.replace("2.3", "2..3"),
            path.replace("/sys", "/tmp"),
        ] {
            assert!(Target { node, ..t.clone() }.galahad_port().is_none());
        }
        let items = unique_candidates(vec![
            t.clone(),
            Target {
                physical: "another".into(),
                ..t
            },
        ]);
        assert_eq!(items.len(), 1);
        assert!(items[0].galahad_port().is_none());
        assert!(!items[0].eligible());
    }

    #[test]
    fn indistinguishable_lighting_controllers_can_never_be_selected_by_order() {
        let first = Target::fixture((0x264a, 0x232e), "first");
        let second = Target::fixture(first.product.pair, "second");
        let result = unique_candidates(vec![first, second]);
        assert_eq!(result.len(), 2);
        assert!(
            result
                .iter()
                .all(|t| t.ambiguous && !t.eligible() && t.restriction().is_some())
        );
    }

    #[cfg(windows)]
    #[test]
    fn replugging_a_serialless_device_changes_its_target_even_at_the_same_path() {
        let first = Target::fixture((0x264a, 0x232c), "same");
        let mut next = first.clone();
        next.arrival = Some(2);
        assert_ne!(first, next);
        next.arrival = None;
        assert!(!next.eligible());
        assert!(next.restriction().unwrap().contains("Windows"));
    }

    #[test]
    fn nzxt_authorizes_the_collection_maximum_not_just_the_command_id() {
        for (pid, interface, revision, manufacturer, product, source) in [
            (
                0x201d,
                0,
                0x0101,
                "NZXT, Inc.",
                "NZXT Motherboard",
                include_str!("nzxt/n7-z790-0101.hex"),
            ),
            (
                0x300e,
                1,
                0x0200,
                "NZXT Inc.",
                "NZXT Kraken Base",
                include_str!("nzxt/kraken-base-0200.hex"),
            ),
        ] {
            let t = Target {
                interface,
                release: revision,
                manufacturer: manufacturer.into(),
                description: product.into(),
                ..Target::fixture((0x1e71, pid), "nzxt")
            };
            let bytes = source
                .split_ascii_whitespace()
                .map(|b| u8::from_str_radix(b, 16).unwrap())
                .collect::<Vec<_>>();
            let mut r = Reports::parse(&bytes).unwrap();
            assert!(t.check(&r), "{pid:04X}");
            let saved = r.output.insert(0x99, 65);
            assert!(!t.check(&r));
            r.output.remove(&0x99);
            if let Some(size) = saved {
                r.output.insert(0x99, size);
            }
            assert!(t.check(&r));
            r.input.insert(0x99, 65);
            assert!(!t.check(&r));
        }
    }

    #[test]
    fn id_alone_is_never_permission_to_write() {
        let mut t = Target::fixture((0x264a, 0x232e), "one");
        let mut r = Reports {
            collection: (0xff00, 1),
            ..Default::default()
        };
        r.output.insert(0, 193);
        r.input.insert(0, 64);
        assert!(t.check(&r));
        r.output.insert(0, 192);
        assert!(!t.check(&r));
        r.output.insert(0, 193);
        t.description = "LedBox".into();
        assert!(!t.eligible());
        assert!(t.restriction().unwrap().contains("LedBox"));
        let held = Target::fixture((0x1e71, 0x2016), "board");
        assert!(!held.eligible());
        assert!(!held.check(&r));
    }
}
