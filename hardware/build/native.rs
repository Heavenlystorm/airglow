//! Shared build-time input for the native driver and the setup helper.
//! Web metadata and aliases cannot add an HID match or select an implementation.

use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Unverified,
    Experimental,
    Tested,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Product {
    pub id: String,
    pub family: String,
    pub model: String,
    pub rgb: u8,
    pub pwm: u8,
    pub windows: Status,
    pub linux: Status,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub model: String,
    pub family: String,
    pub protocol_version: u8,
    pub detectors: Vec<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Controller {
    pub id: String,
    pub model: String,
    pub source: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profiles {
    pub schema_version: u8,
    pub native_models: Vec<Model>,
    pub external_controllers: Vec<Controller>,
}

pub fn parse<T: serde::de::DeserializeOwned>(name: &str, data: &str) -> Result<T, String> {
    serde_json::from_str(data).map_err(|e| format!("hardware/{name}.json: {e}"))
}

pub fn text(s: &str) -> bool {
    !s.is_empty()
        && s.len() < 180
        && s.trim() == s
        && !s.contains(['<', '>'])
        && !s.chars().any(char::is_control)
}

pub fn source(s: &str) -> bool {
    s.len() <= 1024
        && s.is_ascii()
        && !s.contains(['<', '>', '\\', '"'])
        && !s
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
        && s.strip_prefix("https://")
            .and_then(|url| url.split_once('/'))
            .is_some_and(|(host, path)| {
                host.contains('.')
                    && !path.is_empty()
                    && host.split('.').all(|label| {
                        !label.is_empty()
                            && label
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
            })
}

/// The first release uses the normalized name for a layout ID. A renamed profile
/// can keep its original ID explicitly.
pub fn slug(s: &str) -> String {
    s.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

pub fn register(names: &mut BTreeSet<String>, name: &str) -> Result<(), String> {
    let key = slug(name);
    if !text(name) || key.is_empty() || !names.insert(key) {
        return Err(format!("invalid or ambiguous model or alias {name:?}"));
    }
    Ok(())
}

pub fn hex(s: &str) -> Option<u16> {
    (s.len() == 4
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase()))
    .then(|| u16::from_str_radix(s, 16).ok())
    .flatten()
}

pub fn usb(s: &str) -> Option<(u16, u16)> {
    let (a, b) = s.split_once(':')?;
    let (vid, pid) = (hex(a)?, hex(b)?);
    (vid != 0 && pid != 0 && vid != u16::MAX && pid != u16::MAX).then_some((vid, pid))
}

/// Validate revisions before deriving either platform's detector exclusions.
/// These are the layouts implemented by the current native packet builders.
/// In particular, a fan-only revision must never inherit its siblings' RGB writer.
pub fn validate(
    products: &[Product],
    profiles: &Profiles,
    linux: bool,
) -> Result<Vec<String>, String> {
    if profiles.schema_version != 1 || products.is_empty() {
        return Err("unsupported hardware schema or empty native catalog".into());
    }
    let mut ids = BTreeSet::new();
    for row in products {
        let Some((vid, pid)) = usb(&row.id) else {
            return Err(format!("invalid USB pair {:?}", row.id));
        };
        let valid = match (row.family.as_str(), vid, pid) {
            ("aura", 0x0B05, _) => (row.rgb, row.pwm) == (3, 0),
            ("nzxt", 0x1E71, 0x2022) => (row.rgb, row.pwm) == (5, 5),
            ("nzxt", 0x1E71, 0x2011 | 0x2019 | 0x201F) => (row.rgb, row.pwm) == (0, 3),
            ("nzxt", 0x1E71, _) => matches!((row.rgb, row.pwm), (2 | 4, 0) | (2 | 6, 3)),
            _ => false,
        };
        if !ids.insert(&row.id)
            || !valid
            || !profiles
                .native_models
                .iter()
                .any(|m| m.model == row.model && m.family == row.family)
        {
            return Err(format!(
                "{}: duplicate ID, unknown driver/model or unsafe channel assignment",
                row.id
            ));
        }
    }
    let mut names = BTreeSet::new();
    let mut detectors = BTreeSet::new();
    let mut excluded = Vec::new();
    for model in &profiles.native_models {
        register(&mut names, &model.model)?;
        for alias in &model.aliases {
            register(&mut names, alias)?;
        }
        let revisions = products.iter().filter(|p| p.model == model.model);
        let mixed = revisions.clone().any(|p| p.rgb == 0);
        if model.protocol_version != 1
            || !source(&model.source)
            || model.detectors.is_empty()
            || !revisions.clone().any(|p| p.rgb > 0)
        {
            return Err(format!(
                "{}: unsupported protocol version or incomplete driver metadata",
                model.model
            ));
        }
        for d in &model.detectors {
            // The Linux bridge patch splits exactly this mixed family. Its new
            // six-channel detector stays enabled on all platforms.
            if !text(d)
                || !detectors.insert(d)
                || d.ends_with("(six-channel)")
                || (mixed && d != "NZXT RGB & Fan Controller")
            {
                return Err(format!(
                    "{}: invalid, duplicate or unreviewed mixed detector {d:?}",
                    model.model
                ));
            }
            if !mixed || linux {
                excluded.push(d.clone());
            }
        }
    }
    for ext in &profiles.external_controllers {
        register(&mut names, &ext.model)?;
        if usb(&ext.id).is_none() || !ids.insert(&ext.id) || !source(&ext.source) {
            return Err(format!("{}: invalid external controller link", ext.id));
        }
    }
    Ok(excluded)
}

pub fn read(linux: bool) -> Result<(Vec<Product>, Profiles, Vec<String>), String> {
    let products: Vec<Product> = parse("native", include_str!("../native.json"))?;
    let profiles = parse("profiles", include_str!("../profiles.json"))?;
    let detectors = validate(&products, &profiles, linux)?;
    Ok((products, profiles, detectors))
}
