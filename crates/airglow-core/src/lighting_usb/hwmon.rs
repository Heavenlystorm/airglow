//! Project already sampled, local Linux channels into Devices. Never open
//! sysfs a second time and never create cooling controls from these readings.
use super::{Product, Protocol, Reading, fans, kraken};
use crate::sensors::{SensorReading, SensorSnapshot};
use std::collections::BTreeMap;

fn exact(driver: &str, location: &str) -> Option<Product> {
    let (tuple, instance) = location.rsplit('/').next()?.split_once('.')?;
    if instance.len() != 4 || !instance.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut fields = tuple.strip_prefix("0003:")?.split(':');
    let mut next = || {
        let field = fields.next()?;
        if field.len() != 4 || !field.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u16::from_str_radix(field, 16).ok()
    };
    let pair = (next()?, next()?);
    if fields.next().is_some() {
        return None;
    }
    let expected = match pair {
        (0x0c70, 0xf00e) => "d5next",
        (0x0c70, 0xf010) => "farbwerk360",
        (0x0c70, 0xf012) => "highflownext",
        (0x0b05, 0x1988 | 0x1aa2) => "rogryujin",
        #[cfg(target_os = "linux")]
        (0x1044, 0x7a4d) => "waterforce",
        super::psu::ID => "thermaltakepsu",
        fans::ARCTIC => "arcticfan",
        fans::RAZER => "razerpwmpcfancontroller",
        (0x1e71, pid) => kraken::hwmon_name(pid)?,
        _ => return None,
    };
    if driver != expected {
        return None;
    }
    Product::lookup(pair)
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn identity(driver: &str, location: &str) -> Option<super::Pair> {
    exact(driver, location).map(|p| p.pair)
}

/// Values come from the normal hwmon scanner, after millidegrees have been
/// converted. The high flow NEXT has *no* RPM inputs despite the sysfs names.
#[cfg(any(test, target_os = "linux"))]
pub(crate) fn high_flow(attr: &str, raw: f32) -> Option<(&'static str, &'static str, f32)> {
    match attr {
        "fan1_input" if (0.0..65535.0).contains(&raw) && raw != 32767.0 => {
            Some(("Flow", "flow", raw / 10.0))
        }
        "fan2_input" if (0.0..=10000.0).contains(&raw) => {
            Some(("Water quality", "level", raw / 100.0))
        }
        "fan3_input" if (20.0..=2000.0).contains(&raw) => {
            Some(("Conductivity", "conductivity", raw / 10.0))
        }
        _ => None,
    }
}

fn display(product: Product, attr: &str, r: &SensorReading) -> Option<Reading> {
    let kind = r.sensor_type.as_ref();
    let value = r.value;
    if !value.is_finite() {
        return None;
    }
    let (label, unit) = match (product.protocol, product.pair.1, attr, kind) {
        (
            Protocol::Kraken | Protocol::Aqua,
            0xf00e | 0x3008 | 0x300c | 0x300e,
            "fan1_input",
            "fan",
        ) => ("Pump", "rpm"),
        (
            Protocol::Kraken | Protocol::Aqua,
            0xf00e | 0x3008 | 0x300c | 0x300e,
            "fan2_input",
            "fan",
        ) => ("Fan", "rpm"),
        (Protocol::Aqua, 0xf012, "fan1_input", "flow") => ("Flow", "L/h"),
        (Protocol::Aqua, 0xf012, "fan2_input", "level") => ("Water quality", "%"),
        (Protocol::Aqua, 0xf012, "fan3_input", "conductivity") => ("Conductivity", "µS/cm"),
        (Protocol::Aqua, 0xf012, "temp2_input", "temperature") => ("External", "°C"),
        (Protocol::Aqua, 0xf010, _, "temperature") => {
            let name = match attr {
                "temp1_input" => "Sensor 1",
                "temp2_input" => "Sensor 2",
                "temp3_input" => "Sensor 3",
                "temp4_input" => "Sensor 4",
                _ => return None,
            };
            (name, "°C")
        }
        (Protocol::Psu, _, "temp1_input", "temperature") => ("PSU", "°C"),
        (Protocol::Psu, _, "fan1_input", "fan") => ("Fan", "rpm"),
        #[cfg(target_os = "linux")]
        (Protocol::Waterforce, _, "fan1_input", "fan") => ("Fan", "rpm"),
        #[cfg(target_os = "linux")]
        (Protocol::Waterforce, _, "fan2_input", "fan") => ("Pump", "rpm"),
        #[cfg(target_os = "linux")]
        (Protocol::Waterforce, _, "temp1_input", "temperature") => ("Coolant", "°C"),
        (Protocol::Kraken | Protocol::Aqua, _, "temp1_input", "temperature") => ("Coolant", "°C"),
        #[cfg(target_os = "linux")]
        (Protocol::Ryujin, _, "temp1_input", "temperature") => ("Coolant", "°C"),
        #[cfg(target_os = "linux")]
        (Protocol::Ryujin, pid, _, "fan") => {
            let label = match (pid, attr) {
                (_, "fan1_input") => "Pump",
                (_, "fan2_input") => "Internal fan",
                (0x1988, "fan3_input") => "External fan 1",
                (0x1988, "fan4_input") => "External fan 2",
                (0x1988, "fan5_input") => "External fan 3",
                (0x1988, "fan6_input") => "External fan 4",
                _ => return None,
            };
            (label, "rpm")
        }
        (Protocol::Razer | Protocol::Arctic, _, _, "fan") => {
            let digits = attr.strip_prefix("fan")?.strip_suffix("_input")?;
            if digits.starts_with('0') || !digits.bytes().all(|v| v.is_ascii_digit()) {
                return None;
            }
            let index = digits.parse::<usize>().ok()?;
            if product.protocol == Protocol::Razer && index > 8 {
                return None;
            }
            (*fans::CHANNELS.get(index.checked_sub(1)?)?, "rpm")
        }
        _ => return None,
    };
    Some(Reading { label, unit, value })
}

pub(super) fn groups(snapshot: &SensorSnapshot) -> BTreeMap<String, (Product, Vec<Reading>)> {
    let mut result = BTreeMap::new();
    if !snapshot.has_native_sensors() {
        return result;
    }
    for sensor in &snapshot.readings {
        let Some((id, attr)) = sensor.id.rsplit_once('/') else {
            continue;
        };
        let Some((driver, location)) = id
            .strip_prefix("/linux/hwmon/")
            .and_then(|s| s.split_once('/'))
        else {
            continue;
        };
        let Some(product) = exact(driver, location) else {
            continue;
        };
        let Some(value) = display(product, attr, sensor) else {
            continue;
        };
        result
            .entry(id.to_owned())
            .or_insert_with(|| (product, Vec::new()))
            .1
            .push(value);
    }
    for (_, values) in result.values_mut() {
        values.sort_by_key(|r| fans::CHANNELS.iter().position(|v| *v == r.label));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_driver_and_physical_usb_instance_required() {
        for (pair, driver) in [
            (fans::ARCTIC, "arcticfan"),
            (fans::RAZER, "razerpwmpcfancontroller"),
            ((0x1e71, 0x300c), "kraken2023elite"),
            ((0x0c70, 0xf012), "highflownext"),
        ] {
            let node = format!("pci/usb/0003:{:04x}:{:04X}.00EF", pair.0, pair.1);
            assert_eq!(identity(driver, &node), Some(pair));
            assert_eq!(identity("other", &node), None);
            assert_eq!(identity(driver, &node.replace("0003:", "0005:")), None);
            assert_eq!(identity(driver, &node.replace(".00EF", ".0")), None);
        }
        assert_eq!(identity("x53", "0003:1E71:3008.0010"), None);
        assert_eq!(identity("kraken2023", "0003:1E71:3014.0010"), None);
    }

    #[test]
    fn raw_water_sensor_values_are_not_revolutions_per_minute() {
        assert_eq!(
            high_flow("fan1_input", 2065.0),
            Some(("Flow", "flow", 206.5))
        );
        assert_eq!(high_flow("fan2_input", 8683.0).unwrap().2, 86.83);
        assert_eq!(high_flow("fan3_input", 177.0).unwrap().2, 17.7);
        assert!(high_flow("fan1_input", 32767.0).is_none());
        assert!(high_flow("fan2_input", 10001.0).is_none());
        assert!(high_flow("fan3_input", 0.0).is_none());
    }
}
