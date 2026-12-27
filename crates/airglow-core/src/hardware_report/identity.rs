//! Only fixed-width, non-unique product IDs cross the reporting boundary.
use crate::devices::{ASUS_VID, NZXT_VID, native_usb_products};

fn field(raw: &str) -> Option<u16> {
    (raw.len() == 4 && raw.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| u16::from_str_radix(raw, 16).ok())?
}

pub(super) fn usb_id((vid, pid): (u16, u16)) -> Option<String> {
    (!matches!(vid, 0 | 0xffff)).then(|| format!("{vid:04X}:{pid:04X}"))
}

pub(super) fn parse_id(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if !matches!(raw.len(), 9 | 19) {
        return None;
    }
    let mut parts = raw.split(':');
    let base = usb_id((field(parts.next()?)?, field(parts.next()?)?))?;
    let Some(subvendor) = parts.next() else {
        return Some(base);
    };
    let subsystem = usb_id((field(subvendor)?, field(parts.next()?)?))?;
    parts
        .next()
        .is_none()
        .then(|| format!("{base}:{subsystem}"))
}

pub(super) fn native_id(id: &str) -> Option<String> {
    // All suffixes can identify an individual device. Never serialize them,
    // even if the driver already replaced the serial with a hash.
    let mut parts = id.split('-');
    let vid = match parts.next()? {
        "nzxt" => NZXT_VID,
        "asus" => ASUS_VID,
        _ => return None,
    };
    let pid = field(parts.next()?)?;
    native_usb_products()
        .find(|pair| *pair == (vid, pid))
        .and_then(usb_id)
}

pub(super) fn model(id: &str) -> Option<&'static str> {
    crate::catalog::native_profiles()
        .iter()
        .find(|p| p.id == id)
        .map(|p| p.model)
}

pub(super) fn sdk_model(id: &str, name: &str) -> Option<&'static str> {
    // Some USB pairs are shared. Require the complete descriptor name and
    // pair to agree with one reviewed label. Never return the input string.
    let label = model(id).or_else(|| pilot_model(id))?;
    label.eq_ignore_ascii_case(name).then_some(label)
}

pub(super) fn pilot_model(id: &str) -> Option<&'static str> {
    #[derive(serde::Deserialize)]
    struct Scenario<'a> {
        hardware_id: &'a str,
        model: &'a str,
    }

    #[derive(serde::Deserialize)]
    struct Pilot<'a> {
        #[serde(borrow)]
        scenarios: Vec<Scenario<'a>>,
    }

    static MODELS: std::sync::OnceLock<Vec<Scenario<'static>>> = std::sync::OnceLock::new();
    MODELS
        .get_or_init(|| {
            serde_json::from_str::<Pilot<'static>>(include_str!(
                "../../../../hardware/pilot/scenarios.json"
            ))
            .map(|pilot| pilot.scenarios)
            .unwrap_or_default()
        })
        .iter()
        .find(|item| id != "0416:C345" && item.hardware_id == id)
        .map(|item| item.model)
}

pub(super) fn backend_version(raw: &str) -> Option<String> {
    // The pinned components report two or three decimal parts. No build
    // suffixes, URLs, hostnames, machine identifiers or IPv4 addresses.
    if !raw.contains('.') || raw.split('.').any(|p| p.len() > 3) {
        return None;
    }
    numeric_version(raw)
}

fn numeric_version(raw: &str) -> Option<String> {
    let mut count = 0;
    for part in raw.split('.') {
        if part.is_empty() || part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        count += 1;
    }
    (1..=3).contains(&count).then(|| raw.to_owned())
}

pub(super) fn os_version() -> Option<String> {
    let version = sysinfo::System::os_version()?;
    #[cfg(target_os = "windows")]
    if let Some((major, build)) = version.split_once(" (") {
        let major = major.parse::<u8>().ok()?;
        let build = build.strip_suffix(')')?.parse::<u32>().ok()?;
        return numeric_version(&format!("{major}.{build}"));
    }
    numeric_version(&version)
}
