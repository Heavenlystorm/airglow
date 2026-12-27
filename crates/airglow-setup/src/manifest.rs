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

/// Where a start-with-Windows entry lives.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AutostartKind {
    /// A Task Scheduler task.
    Task,
    /// A value under a `...\CurrentVersion\Run` key.
    RunValue,
    /// A shortcut in a Startup folder.
    StartupShortcut,
}

/// A start-with-Windows entry for another copy of LibreHardwareMonitor or OpenRGB that
/// setup turned off, kept so the uninstaller can turn it back on.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DisabledAutostart {
    pub kind: AutostartKind,
    /// Task path (`\LibreHardwareMonitor`), Run value name, or shortcut file name.
    pub name: String,
    /// Which program it starts: `LibreHardwareMonitor` or `OpenRGB`.
    pub program: String,
    /// What the entry runs, for the log and the user.
    #[serde(default)]
    pub command: String,
    /// SID of the account whose registry or Startup folder holds the entry; `None` for
    /// machine-wide entries and tasks.
    #[serde(default)]
    pub user_sid: Option<String>,
    /// `StartupApproved` subkey (`Run`, `Run32` or `StartupFolder`) for Run values and
    /// Startup shortcuts.
    #[serde(default)]
    pub approved_key: Option<String>,
    /// `StartupApproved` bytes (hex) before setup changed them; `None` when there was no value.
    #[serde(default)]
    pub previous_approved: Option<String>,
    /// `StartupApproved` bytes (hex) setup wrote, so a restore never undoes a later change
    /// the user made themselves.
    #[serde(default)]
    pub written_approved: Option<String>,
}

impl DisabledAutostart {
    /// True when both records describe the same entry.
    pub fn same_entry(&self, other: &Self) -> bool {
        self.kind == other.kind
            && self.name.eq_ignore_ascii_case(&other.name)
            && self.user_sid == other.user_sid
            && self.approved_key == other.approved_key
    }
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
    /// Staged files still need an approved setup pass after restarting Windows.
    #[serde(default)]
    pub resume_after_restart: bool,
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
    /// Set when installing the launcher that publishes protected child
    /// receipts. Missing receipts must never downgrade such an installation.
    #[serde(default)]
    pub openrgb_session_required: bool,
    /// Original helper for a retained, pre-receipt launcher. Older manifests
    /// only recorded the version of the last helper that ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_openrgb_helper_version: Option<String>,
    /// Other copies' autostart entries that setup turned off.
    #[serde(default)]
    pub disabled_autostarts: Vec<DisabledAutostart>,
}

impl Default for BackendManifest {
    fn default() -> Self {
        Self {
            schema: MANIFEST_SCHEMA,
            app_version: String::new(),
            helper_version: String::new(),
            installed_at_unix: 0,
            resume_after_restart: false,
            backend_dir: String::new(),
            user: String::new(),
            app_dir: None,
            payload_dir: String::new(),
            components: InstalledComponents::default(),
            tasks: InstalledTasks::default(),
            lhm_url: default_lhm_url(),
            openrgb_endpoint: default_openrgb_endpoint(),
            openrgb_session_required: false,
            legacy_openrgb_helper_version: None,
            disabled_autostarts: Vec::new(),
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
    /// Only these released helpers shipped the private --config launcher
    /// without a child receipt. Unrecognized or missing metadata fails closed.
    pub fn legacy_openrgb_launcher(&self) -> bool {
        self.legacy_openrgb_version().is_some()
    }

    pub(crate) fn legacy_openrgb_version(&self) -> Option<&str> {
        let version = self
            .legacy_openrgb_helper_version
            .as_deref()
            .unwrap_or(&self.helper_version);
        (self.schema == MANIFEST_SCHEMA
            && !self.openrgb_session_required
            && !self.helper_version.trim().is_empty()
            && self.components.openrgb.is_some()
            && self.tasks.openrgb.as_deref() == Some(crate::OPENRGB_TASK_NAME)
            && matches!(version, "3.4.0-beta.1" | "3.4.0-beta.2" | "3.4.0" | "3.4.1"))
        .then_some(version)
    }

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
            resume_after_restart: true,
            ..BackendManifest::default()
        };
        m.components.lhm = Some(InstalledComponent {
            version: "0.9.6".to_string(),
            path: r"C:\Program Files\Airglow\Backend\LibreHardwareMonitor\LibreHardwareMonitor.exe"
                .to_string(),
            sha256: "abc".to_string(),
        });
        m.tasks.sensors = Some("Airglow Sensors".to_string());
        m.disabled_autostarts.push(DisabledAutostart {
            kind: AutostartKind::RunValue,
            name: "OpenRGB".to_string(),
            program: "OpenRGB".to_string(),
            command: r#""C:\Tools\OpenRGB\OpenRGB.exe" --startminimized"#.to_string(),
            user_sid: Some("S-1-5-21-1-2-3-1001".to_string()),
            approved_key: Some("Run".to_string()),
            previous_approved: None,
            written_approved: Some("030000000000000000000000".to_string()),
        });
        m.save(&path).unwrap();
        let loaded = BackendManifest::load(&path).unwrap().unwrap();
        assert_eq!(loaded, m);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn receipt_policy_is_explicit_and_backward_compatible_only_for_managed_launchers() {
        let mut m: BackendManifest = serde_json::from_str(
            r#"{
            "schema": 1,
            "helper_version": "3.4.1",
            "tasks": {"openrgb": "Airglow OpenRGB"},
            "components": {"openrgb": {"version":"1.1","path":"OpenRGB.exe"}}
        }"#,
        )
        .unwrap();
        assert!(m.legacy_openrgb_launcher());
        m.openrgb_session_required = true;
        let encoded = serde_json::to_string(&m).unwrap();
        let restored: BackendManifest = serde_json::from_str(&encoded).unwrap();
        assert!(!restored.legacy_openrgb_launcher());
        m.openrgb_session_required = false;
        for version in ["", "3.3.9", "3.4.1-extra", "3.4.2", "3.4.10"] {
            m.helper_version = version.into();
            assert!(!m.legacy_openrgb_launcher());
        }
        for version in ["3.4.0-beta.1", "3.4.0-beta.2", "3.4.0", "3.4.1"] {
            m.helper_version = version.into();
            assert!(m.legacy_openrgb_launcher());
        }
        m.tasks.openrgb = None;
        assert!(!m.legacy_openrgb_launcher());
        m.tasks.openrgb = Some("Other".into());
        assert!(!m.legacy_openrgb_launcher());
        m.tasks.openrgb = Some(crate::OPENRGB_TASK_NAME.into());
        m.schema += 1;
        assert!(!m.legacy_openrgb_launcher());
        m.schema = MANIFEST_SCHEMA;
        m.components.openrgb = None;
        assert!(!m.legacy_openrgb_launcher());
    }

    #[test]
    fn receipt_policy_rejects_bad_explicit_provenance_without_falling_back() {
        let mut m = BackendManifest {
            helper_version: "3.4.1".into(),
            ..Default::default()
        };
        m.components.openrgb = Some(InstalledComponent::default());
        m.tasks.openrgb = Some(crate::OPENRGB_TASK_NAME.into());
        for invalid in ["", "3.4.0-beta.3", "3.4.1 ", "3.4.1.0", "3.5.0"] {
            m.legacy_openrgb_helper_version = Some(invalid.into());
            assert!(!m.legacy_openrgb_launcher());
        }
        m.legacy_openrgb_helper_version = Some("3.4.0".into());
        m.helper_version = "3.5.0-beta.1".into();
        assert_eq!(m.legacy_openrgb_version(), Some("3.4.0"));
        m.openrgb_session_required = true;
        assert!(!m.legacy_openrgb_launcher());
        m.openrgb_session_required = false;
        m.helper_version.clear();
        assert!(!m.legacy_openrgb_launcher());
    }

    #[test]
    fn manifest_from_3_0_0_loads_without_autostart_list() {
        let json = r#"{"schema":1,"app_version":"3.0.0","backend_dir":"C:\\Program Files\\Airglow\\Backend"}"#;
        let m: BackendManifest = serde_json::from_str(json).unwrap();
        assert_eq!(m.app_version, "3.0.0");
        assert!(!m.resume_after_restart);
        assert!(!BackendManifest::default().resume_after_restart);
        assert!(m.disabled_autostarts.is_empty());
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
