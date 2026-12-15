//! On-disk manifest of the managed backend, written to `backend.json` in the
//! backend folder by `AirglowSetup.exe` and read by Airglow's setup card.

use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{LHM_URL, OPENRGB_HOST, OPENRGB_PORT};

pub const MANIFEST_SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InstalledComponent {
    pub version: String,
    pub path: String,
    #[serde(default)]
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InstalledPawnio {
    pub version: String,
    #[serde(default)]
    pub preexisting: bool,
    #[serde(default)]
    pub installed_now: bool,
    #[serde(default)]
    pub reboot_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InstalledTasks {
    #[serde(default)]
    pub sensors: Option<String>,
    #[serde(default)]
    pub openrgb: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InstalledComponents {
    #[serde(default)]
    pub lhm: Option<InstalledComponent>,
    #[serde(default)]
    pub openrgb: Option<InstalledComponent>,
    #[serde(default)]
    pub pawnio: Option<InstalledPawnio>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackendManifest {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub helper_version: String,
    #[serde(default)]
    pub installed_at_unix: u64,
    #[serde(default)]
    pub backend_dir: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub app_dir: Option<String>,
    #[serde(default)]
    pub payload_dir: String,
    #[serde(default)]
    pub components: InstalledComponents,
    #[serde(default)]
    pub tasks: InstalledTasks,
    #[serde(default = "default_lhm_url")]
    pub lhm_url: String,
    #[serde(default = "default_openrgb_endpoint")]
    pub openrgb_endpoint: String,
}

impl Default for BackendManifest {
    fn default() -> Self {
        Self {
            schema: MANIFEST_SCHEMA,
            app_version: String::new(),
            helper_version: String::new(),
            installed_at_unix: 0,
            backend_dir: String::new(),
            user: String::new(),
            app_dir: None,
            payload_dir: String::new(),
            components: InstalledComponents::default(),
            tasks: InstalledTasks::default(),
            lhm_url: default_lhm_url(),
            openrgb_endpoint: default_openrgb_endpoint(),
        }
    }
}

fn default_schema() -> u32 {
    MANIFEST_SCHEMA
}

fn default_lhm_url() -> String {
    LHM_URL.to_string()
}

fn default_openrgb_endpoint() -> String {
    format!("{OPENRGB_HOST}:{OPENRGB_PORT}")
}

impl BackendManifest {
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
        };
        let manifest: Self =
            serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
        Ok(Some(manifest))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        crate::win::write_atomic_no_reparse(path, format!("{json}\n").as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("airglow_manifest_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("backend.json");
        let mut m = BackendManifest {
            app_version: "3.0.0".to_string(),
            helper_version: "3.0.0".to_string(),
            ..BackendManifest::default()
        };
        m.components.lhm = Some(InstalledComponent {
            version: "0.9.6".to_string(),
            path: r"C:\Program Files\Airglow\Backend\LibreHardwareMonitor\LibreHardwareMonitor.exe"
                .to_string(),
            sha256: "abc".to_string(),
        });
        m.tasks.sensors = Some("Airglow Sensors".to_string());
        m.save(&path).unwrap();
        let loaded = BackendManifest::load(&path).unwrap().unwrap();
        assert_eq!(loaded, m);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_manifest_is_none() {
        let path = std::env::temp_dir().join(format!(
            "airglow_manifest_missing_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        assert!(BackendManifest::load(&path).unwrap().is_none());
    }
}
