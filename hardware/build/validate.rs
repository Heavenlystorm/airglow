//! Evidence is audited independently of driver capabilities. It never grants access.

use super::evidence::{
    Backend, Connection, Evidence, FanTarget, Kind, Outcome, Platform, Registry,
};
use super::native::{self, Product, Status};
use std::collections::BTreeSet;

fn date(s: &str) -> bool {
    if s.len() != 10
        || !s.is_ascii()
        || !s.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
    {
        return false;
    }
    let y: u16 = s[0..4].parse().unwrap();
    let m: u8 = s[5..7].parse().unwrap();
    let d: u8 = s[8..].parse().unwrap();
    let leap = y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let end = match m {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => 0,
    };
    y >= 2000 && d > 0 && d <= end
}

fn version(s: &str) -> bool {
    let (main, suffix) = s.split_once('-').unwrap_or((s, ""));
    let number = |v: &str| {
        !v.is_empty()
            && v.len() <= 5
            && (v == "0" || !v.starts_with('0'))
            && v.bytes().all(|b| b.is_ascii_digit())
    };
    main.split('.').count() == 3
        && main.split('.').all(number)
        && (!s.contains('-')
            || suffix.split('.').all(|v| {
                !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }))
}

fn pci(id: &str) -> bool {
    let mut fields = id.split(':');
    fields.clone().count() == 4
        && fields.all(|s| native::hex(s).is_some_and(|v| v != 0 && v != u16::MAX))
}

fn positive(v: Outcome) -> bool {
    matches!(v, Outcome::Works | Outcome::Partial)
}

fn check_record(t: &Evidence, products: &[Product]) -> Result<(), &'static str> {
    let r = &t.results;
    if t.id.is_empty()
        || t.id.len() > 100
        || native::slug(&t.id) != t.id
        || !native::text(&t.model)
        || !native::source(&t.source)
        || t.steps
            .iter()
            .chain(&t.limitations)
            .any(|s| !native::text(s))
        || [
            &t.revision,
            &t.firmware,
            &t.os_version,
            &t.backend_version,
            &t.app_version,
        ]
        .into_iter()
        .flatten()
        .any(|s| !native::text(s))
        || t.date.as_deref().is_some_and(|d| !date(d))
        || t.app_version.as_deref().is_some_and(|v| !version(v))
    {
        return Err("invalid model, version, date, provenance or text");
    }
    if t.kind == Kind::Physical
        && (t.date.is_none()
            || t.os_version.is_none()
            || t.app_version.is_none()
            || t.backend_version.is_none()
            || t.steps.is_empty()
            || t.hardware_id.is_none()
            || t.connection == Connection::Unknown)
    {
        return Err(
            "physical tests need the ID, connection, date, steps and all software versions",
        );
    }
    if !r
        .outcomes()
        .into_iter()
        .any(|v| positive(v) || v == Outcome::Failed)
    {
        return Err("at least one measured result is required");
    }
    if (t.kind == Kind::Historical
        || r.outcomes()
            .into_iter()
            .any(|v| matches!(v, Outcome::Partial | Outcome::Failed)))
        && t.limitations.is_empty()
    {
        return Err("historical, failed and partial observations need their limitations");
    }
    if let Some(id) = &t.hardware_id {
        let known = match t.connection {
            Connection::Pci => pci(id),
            Connection::Usb
            | Connection::UsbHid
            | Connection::WirelessReceiver
            | Connection::Bluetooth => native::usb(id).is_some(),
            Connection::Unknown => false,
        };
        if !known {
            return Err("hardware ID must match the connection and include all USB or PCI fields");
        }
    }
    if t.usb_interface.is_some()
        && (!matches!(
            t.connection,
            Connection::UsbHid | Connection::Usb | Connection::WirelessReceiver
        ) || t.hardware_id.is_none())
    {
        return Err("USB interface without USB identity");
    }
    if t.zones_tested == Some(0)
        || positive(r.zones) != t.zones_tested.is_some()
        || positive(r.fan_control) != t.fan_target.is_some()
    {
        return Err(
            "record actual zone count and fan target scope alongside successful or partial tests",
        );
    }
    if r.detection == Outcome::Failed && r.outcomes().into_iter().any(positive) {
        return Err("failed detection cannot demonstrate a working feature");
    }
    if t.connection == Connection::Pci && (positive(r.fan_control) || positive(r.rpm)) {
        return Err("a graphics lighting path cannot establish GPU fan control or RPM");
    }
    if t.backend == Backend::Native {
        let p = products
            .iter()
            .find(|p| Some(&p.id) == t.hardware_id.as_ref())
            .ok_or("no matching native ID")?;
        if t.connection != Connection::UsbHid || t.model != p.model {
            return Err("native evidence needs the exact model and USB HID ID");
        }
        if (p.rgb == 0
            && [r.zones, r.static_color, r.live_effects]
                .into_iter()
                .any(positive))
            || t.zones_tested.is_some_and(|n| n > u16::from(p.rgb))
            || (p.pwm == 0 && (positive(r.fan_control) || positive(r.rpm)))
            || t.fan_target == Some(FanTarget::Independent)
            || positive(r.lcd)
            || positive(r.sensors)
        {
            return Err("claimed function is absent from the native protocol");
        }
    }
    Ok(())
}

pub fn evidence(data: &Registry, products: &[Product]) -> Result<(), String> {
    if data.schema_version != 1 {
        return Err("unsupported evidence schema version".into());
    }
    let mut ids = BTreeSet::new();
    for t in &data.tests {
        if !ids.insert(&t.id) {
            return Err(format!("duplicate evidence ID {}", t.id));
        }
        check_record(t, products).map_err(|why| format!("test {}: {why}", t.id))?;
    }
    // A board name, a historical lighting example for another backend, or
    // someone else's USB revision must never satisfy a platform-specific claim.
    for p in products {
        for (platform, status) in [(Platform::Windows, &p.windows), (Platform::Linux, &p.linux)] {
            if status == &Status::Tested
                && !data.tests.iter().any(|t| {
                    t.backend == Backend::Native
                        && t.platform == platform
                        && t.hardware_id.as_ref() == Some(&p.id)
                        && t.results.detection == Outcome::Works
                })
            {
                return Err(format!(
                    "{}: no native detection evidence on {platform:?}",
                    p.id
                ));
            }
        }
    }
    Ok(())
}
