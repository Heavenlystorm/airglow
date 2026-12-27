//! Linux-only, cached Corsair VOID status from the kernel's hid-corsair-void
//! driver. No HID handles, audio, input events, firmware queries or controls.
use super::{Reading, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const WIRELESS: u16 = 0x0a51;
pub(super) const PIDS: &[u16] = &[0x1b2a, 0x0a17, WIRELESS, 0x0a52];
const CHANGED: &str = "The VOID headset or Linux driver changed. Rescan first.";
const MULTIPLE: &str = "Multiple matching VOID devices. Connect only one to read its status.";
const UNAVAILABLE: &str = "No current headset status from the Linux Corsair VOID driver.";

pub(super) fn model(pid: u16) -> Option<&'static str> {
    Some(match pid {
        0x1b2a => "Corsair VOID USB",
        0x0a17 => "Corsair VOID PRO USB",
        WIRELESS => "Corsair VOID ELITE Wireless",
        0x0a52 => "Corsair VOID ELITE USB",
        _ => return None,
    })
}

// Linux formats its HID instance in hexadecimal, at least four digits.
// The power-supply name uses the same allocation number in decimal.
fn parse_name(name: &str) -> Option<(u16, u32)> {
    let (pid, id) = name.strip_prefix("0003:1B1C:")?.split_once('.')?;
    if pid.len() != 4 || !(4..=8).contains(&id.len()) {
        return None;
    }
    let pid = u16::from_str_radix(pid, 16).ok()?;
    let id = u32::from_str_radix(id, 16).ok()?;
    (PIDS.contains(&pid) && name == format!("0003:1B1C:{pid:04X}.{id:04X}")).then_some((pid, id))
}

fn attribute(directory: &Path, name: &str) -> Option<String> {
    let path = directory.join(name);
    if !fs::symlink_metadata(&path).ok()?.is_file() {
        return None;
    }
    let mut value = String::new();
    fs::File::open(path)
        .ok()?
        .take(65)
        .read_to_string(&mut value)
        .ok()?;
    if value.len() > 64 {
        return None;
    }
    if value.ends_with('\n') {
        value.pop();
    }
    Some(value)
}

#[derive(PartialEq, Eq)]
struct Unit {
    pid: u16,
    physical: PathBuf,
    nodes: BTreeMap<u32, PathBuf>,
}

impl Unit {
    fn instance(&self) -> String {
        self.nodes
            .keys()
            .map(|id| format!("{id:04X}"))
            .collect::<Vec<_>>()
            .join("-")
    }
}

// One physical USB device can expose multiple HID interfaces. Inspect only
// the kernel's own HID allocation and USB metadata during discovery.
fn inventory(sys: &Path, selected: Option<u16>) -> Result<Vec<Unit>> {
    let driver = sys.join("bus/hid/drivers/hid-corsair-void");
    let mut groups = BTreeMap::new();
    for entry in fs::read_dir(sys.join("bus/hid/devices")).map_err(|_| CHANGED)? {
        let entry = entry.map_err(|_| CHANGED)?;
        let name = entry.file_name();
        let Some((pid, id)) = name.to_str().and_then(parse_name) else {
            continue;
        };
        if selected.is_some_and(|p| p != pid) {
            continue;
        }
        let node = entry.path().canonicalize().map_err(|_| CHANGED)?;
        let usb = node.parent().and_then(Path::parent).ok_or(CHANGED)?;
        if !usb.starts_with(sys.join("devices"))
            || node.file_name() != Some(name.as_os_str())
            || attribute(usb, "idVendor").as_deref() != Some("1b1c")
            || attribute(usb, "idProduct") != Some(format!("{pid:04x}"))
        {
            return Err(CHANGED);
        }
        // Count a second physical unit even if it is not bound to this driver.
        let unit = groups.entry((pid, usb.to_owned())).or_insert_with(|| Unit {
            pid,
            physical: usb.to_owned(),
            nodes: BTreeMap::new(),
        });
        if node.join("driver").canonicalize().ok().as_ref() == Some(&driver)
            && driver.join(&name).canonicalize().ok().as_ref() == Some(&node)
        {
            unit.nodes.insert(id, node);
        }
    }
    Ok(groups.into_values().collect())
}

pub(super) fn devices() -> Vec<(u16, String)> {
    if cfg!(test) || crate::engine::hardware_output_disabled() {
        return vec![];
    }
    inventory(Path::new("/sys"), None)
        .unwrap_or_default()
        .into_iter()
        .filter(|unit| !unit.nodes.is_empty())
        .map(|unit| (unit.pid, unit.instance()))
        .collect()
}

fn selected(sys: &Path, pid: u16, instance: &str) -> Result<Unit> {
    model(pid).ok_or(CHANGED)?;
    let mut units = inventory(sys, Some(pid))?;
    if units.len() > 1 {
        return Err(MULTIPLE);
    }
    units
        .pop()
        .filter(|u| !u.nodes.is_empty() && u.instance() == instance)
        .ok_or(CHANGED)
}

fn capacity(node: &Path, id: u32) -> Option<u8> {
    let path = node.join(format!("power_supply/corsair-void-{id}-battery"));
    if path.canonicalize().ok()? != path
        || attribute(&path, "type")?.as_str() != "Battery"
        || attribute(&path, "scope")?.as_str() != "Device"
        || attribute(&path, "manufacturer")?.as_str() != "Corsair"
        || attribute(&path, "present")?.as_str() != "1"
    {
        return None;
    }
    let status = attribute(&path, "status")?;
    let percent = battery_level(&status, &attribute(&path, "capacity")?)?;
    (attribute(&path, "present")? == "1" && attribute(&path, "status")? == status)
        .then_some(percent)
}

fn battery_level(status: &str, level: &str) -> Option<u8> {
    // The driver documents inflated percentages while charging. Don't
    // estimate a correction or display a misleadingly full battery.
    let percent = level.parse::<u8>().ok()?;
    (percent <= 100
        && percent.to_string() == level
        && (status == "Discharging" || (status == "Full" && percent == 100)))
        .then_some(percent)
}

fn sample(sys: &Path, pid: u16, instance: &str) -> Result<Vec<Reading>> {
    let unit = selected(sys, pid, instance)?;
    let mut live = None;
    for (&id, node) in &unit.nodes {
        // ENODEV is normal on a disconnected receiver. Do not assume a
        // specific interface number, or report a stale battery on its own.
        let Some(value) = attribute(node, "microphone_up") else {
            continue;
        };
        let position = match value.as_str() {
            "0" => 0.0,
            "1" => 1.0,
            _ => return Err(UNAVAILABLE),
        };
        if live.replace((id, node, position)).is_some() {
            return Err(MULTIPLE);
        }
    }
    let (id, node, position) = live.ok_or(UNAVAILABLE)?;
    let mut values = vec![Reading {
        label: "Microphone",
        value: position,
        unit: "up",
    }];
    if pid == WIRELESS
        && let Some(level) = capacity(node, id)
    {
        values.push(Reading {
            label: "Battery",
            value: f32::from(level),
            unit: "%",
        });
    }
    if selected(sys, pid, instance)? != unit
        || attribute(node, "microphone_up").as_deref()
            != Some(if position == 1.0 { "1" } else { "0" })
    {
        return Err(CHANGED);
    }
    Ok(values)
}

pub(super) fn readings(pid: u16, instance: &str) -> Result<Vec<Reading>> {
    if cfg!(test) || crate::engine::hardware_output_disabled() {
        return Err(UNAVAILABLE);
    }
    sample(Path::new("/sys"), pid, instance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_usb_hid_candidates_only() {
        for &pid in PIDS {
            assert!(model(pid).is_some());
            assert_eq!(
                parse_name(&format!("0003:1B1C:{pid:04X}.012A")),
                Some((pid, 298))
            );
        }
        assert_eq!(parse_name("0003:1B1C:0A51.10000"), Some((WIRELESS, 65536)));
        for bad in [
            "0005:1B1C:0A51.012A",
            "0003:1B1D:0A51.012A",
            "0003:1B1C:0A50.012A",
            "0003:1B1C:0A55.012A",
            "0003:1B1C:0A51.0012A",
            "0003:1B1C:0A51.12A",
            "0003:1B1C:0A51.012A/child",
            "0003:1B1C:0A51.+123",
            "0003:1B1C:0A51.FFFFFFFF0",
        ] {
            assert_eq!(parse_name(bad), None);
        }
        // Both external entry points stay offline under the test build.
        assert!(devices().is_empty());
        assert_eq!(readings(WIRELESS, "012A"), Err(UNAVAILABLE));
    }

    #[test]
    fn unreliable_charge_and_malformed_percentages_are_unavailable() {
        for status in ["Charging", "Unknown", "Not charging", ""] {
            assert_eq!(battery_level(status, "100"), None);
        }
        for bad in ["-1", "101", "256", "NaN", "030", "3 0", "30%", ""] {
            assert_eq!(battery_level("Discharging", bad), None);
        }
        assert_eq!(battery_level("Discharging", "0"), Some(0));
        assert_eq!(battery_level("Discharging", "74"), Some(74));
        assert_eq!(battery_level("Full", "99"), None);
        assert_eq!(battery_level("Full", "100"), Some(100));
    }

    #[cfg(target_os = "linux")]
    mod sysfs {
        use super::*;
        use std::{
            os::unix::fs::symlink,
            sync::atomic::{AtomicUsize, Ordering},
        };

        // An isolated fake tree, without any /sys, input or device access.
        struct Tree(PathBuf);

        impl Tree {
            fn new() -> Self {
                static NEXT: AtomicUsize = AtomicUsize::new(0);
                let path = std::env::temp_dir().join(format!(
                    "airglow-void-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                fs::create_dir(&path).unwrap();
                let root = path.canonicalize().unwrap();
                fs::create_dir_all(root.join("bus/hid/devices")).unwrap();
                fs::create_dir_all(root.join("bus/hid/drivers/hid-corsair-void")).unwrap();
                Self(root)
            }

            fn node(&self, port: u8, pid: u16, id: u32) -> PathBuf {
                let name = format!("0003:1B1C:{pid:04X}.{id:04X}");
                let usb = self.0.join(format!("devices/usb1/1-{port}"));
                let node = usb.join(format!("1-{port}:1.{id}")).join(&name);
                let driver = self.0.join("bus/hid/drivers/hid-corsair-void");
                fs::create_dir_all(&node).unwrap();
                fs::write(usb.join("idVendor"), "1b1c\n").unwrap();
                fs::write(usb.join("idProduct"), format!("{pid:04x}\n")).unwrap();
                symlink(&node, self.0.join("bus/hid/devices").join(&name)).unwrap();
                symlink(&node, driver.join(&name)).unwrap();
                symlink(&driver, node.join("driver")).unwrap();
                node
            }
        }

        impl Drop for Tree {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn wireless_capacity_belongs_to_the_active_hid_instance() {
            let tree = Tree::new();
            let node = tree.node(1, WIRELESS, 42);
            let power = node.join("power_supply/corsair-void-42-battery");
            fs::create_dir_all(&power).unwrap();
            for (file, value) in [
                ("type", "Battery"),
                ("scope", "Device"),
                ("manufacturer", "Corsair"),
                ("present", "1"),
                ("status", "Discharging"),
                ("capacity", "74"),
            ] {
                fs::write(power.join(file), format!("{value}\n")).unwrap();
            }
            let read = || sample(&tree.0, WIRELESS, "002A");
            assert_eq!(read(), Err(UNAVAILABLE));
            fs::write(node.join("microphone_up"), "1\n").unwrap();
            assert_eq!(
                read().unwrap(),
                [
                    Reading {
                        label: "Microphone",
                        value: 1.0,
                        unit: "up"
                    },
                    Reading {
                        label: "Battery",
                        value: 74.0,
                        unit: "%"
                    },
                ]
            );
            for (file, value) in [
                ("present", "0"),
                ("scope", "System"),
                ("manufacturer", "Other"),
                ("status", "Charging"),
                ("capacity", "250"),
            ] {
                let path = power.join(file);
                let original = fs::read(&path).unwrap();
                fs::write(&path, value).unwrap();
                assert_eq!(read().unwrap().len(), 1);
                fs::write(path, original).unwrap();
            }
            fs::remove_file(power.join("capacity")).unwrap();
            symlink(node.join("microphone_up"), power.join("capacity")).unwrap();
            assert_eq!(read().unwrap().len(), 1);
            fs::remove_file(node.join("microphone_up")).unwrap();
            assert_eq!(read(), Err(UNAVAILABLE));
        }

        #[test]
        fn wired_interfaces_are_grouped_without_guessing_an_interface_number() {
            for pid in [0x1b2a, 0x0a17, 0x0a52] {
                let tree = Tree::new();
                let a = tree.node(1, pid, 9);
                let b = tree.node(1, pid, 7);
                assert_eq!(inventory(&tree.0, None).unwrap().len(), 1);
                let read = || sample(&tree.0, pid, "0007-0009");
                assert_eq!(sample(&tree.0, pid, "0007"), Err(CHANGED));
                fs::write(a.join("microphone_up"), "0\n").unwrap();
                assert_eq!(
                    read().unwrap(),
                    [Reading {
                        label: "Microphone",
                        value: 0.0,
                        unit: "up"
                    }]
                );
                fs::write(b.join("microphone_up"), "1\n").unwrap();
                assert_eq!(read(), Err(MULTIPLE));
                fs::remove_file(b.join("microphone_up")).unwrap();
                fs::write(a.join("microphone_up"), "2\n").unwrap();
                assert_eq!(read(), Err(UNAVAILABLE));
                tree.node(2, pid, 11);
                assert_eq!(read(), Err(MULTIPLE));
            }
        }

        #[test]
        fn unrelated_driver_or_usb_parent_is_never_used() {
            let tree = Tree::new();
            let node = tree.node(1, 0x0a17, 6);
            fs::write(node.join("microphone_up"), "1\n").unwrap();
            let read = || sample(&tree.0, 0x0a17, "0006");
            assert!(read().is_ok());
            let usb = node.parent().unwrap().parent().unwrap();
            fs::write(usb.join("idProduct"), "0a51\n").unwrap();
            assert_eq!(read(), Err(CHANGED));
            fs::write(usb.join("idProduct"), "0a17\n").unwrap();
            fs::remove_file(node.join("driver")).unwrap();
            symlink(tree.0.join("bus/hid"), node.join("driver")).unwrap();
            assert_eq!(read(), Err(CHANGED));
        }
    }
}
