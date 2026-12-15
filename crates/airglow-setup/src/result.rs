//! JSON result and status payloads written by the setup helper.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::manifest::BackendManifest;

pub const RESULT_SCHEMA: u32 = 1;

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetupResult {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub ok: bool,
    pub exit_code: i32,
    pub message: String,
    #[serde(default)]
    pub reboot_required: bool,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub finished_at_unix: u64,
    #[serde(default)]
    pub backend_dir: Option<String>,
    #[serde(default)]
    pub log_file: Option<String>,
    #[serde(default)]
    pub phase: Option<String>,
}

impl SetupResult {
    pub fn ok(message: impl Into<String>, exit_code: i32) -> Self {
        Self {
            schema: RESULT_SCHEMA,
            ok: true,
            exit_code,
            message: message.into(),
            reboot_required: false,
            warnings: Vec::new(),
            finished_at_unix: now_unix(),
            backend_dir: None,
            log_file: None,
            phase: None,
        }
    }

    pub fn error(message: impl Into<String>, exit_code: i32) -> Self {
        Self {
            ok: false,
            exit_code,
            message: message.into(),
            ..Self::ok("", exit_code)
        }
    }

    pub fn with_backend_dir(mut self, dir: &Path) -> Self {
        self.backend_dir = Some(dir.display().to_string());
        self
    }

    pub fn with_log_file(mut self, path: &Path) -> Self {
        self.log_file = Some(path.display().to_string());
        self
    }

    pub fn with_phase(mut self, phase: impl Into<String>) -> Self {
        self.phase = Some(phase.into());
        self
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        crate::win::write_atomic_no_reparse(path, format!("{json}\n").as_bytes())
    }

    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }
}

fn default_schema() -> u32 {
    RESULT_SCHEMA
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub path: Option<String>,
    pub running: bool,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskStatus {
    pub sensors: bool,
    pub openrgb: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetupStatus {
    pub schema: u32,
    pub backend_dir: String,
    pub backend_installed: bool,
    pub helper_version: String,
    pub elevated: bool,
    pub lhm: ComponentStatus,
    pub openrgb: ComponentStatus,
    pub pawnio: ComponentStatus,
    pub tasks: TaskStatus,
    pub manifest: Option<BackendManifest>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_roundtrip() {
        let dir = std::env::temp_dir().join(format!("airglow_result_test_{}", std::process::id()));
        let path = dir.join("setup-result.json");
        let mut r = SetupResult::ok("ready", 0);
        r.warnings.push("needs reboot".to_string());
        r.reboot_required = true;
        r.save(&path).unwrap();
        let loaded = SetupResult::load(&path).unwrap();
        assert_eq!(loaded.message, "ready");
        assert!(loaded.ok);
        assert!(loaded.reboot_required);
        assert_eq!(loaded.warnings, vec!["needs reboot".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
