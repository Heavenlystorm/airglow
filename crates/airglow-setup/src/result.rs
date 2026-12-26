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
    /// Windows must restart before a second, explicitly approved setup pass.
    #[serde(default)]
    pub resume_after_restart: bool,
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
            resume_after_restart: false,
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

    /// Plain-text summary for the installer's finish page: line 1 is `ok`, `reboot`, `resume`,
    /// `cancelled` or `failed`, line 2 the message, then up to [`SUMMARY_MAX_NOTES`]
    /// notes. Every entry is one line.
    pub fn summary_text(&self) -> String {
        let status = if !self.ok {
            if self.exit_code == 5 { "cancelled" } else { "failed" }
        } else if self.reboot_required && self.resume_after_restart {
            "resume"
        } else if self.reboot_required {
            "reboot"
        } else {
            "ok"
        };
        let mut lines = vec![status.to_string(), one_line(&self.message)];
        lines.extend(self.warnings.iter().take(SUMMARY_MAX_NOTES).map(|w| one_line(w)));
        if self.warnings.len() > SUMMARY_MAX_NOTES {
            lines.push(format!(
                "{} more notes are in the setup log.",
                self.warnings.len() - SUMMARY_MAX_NOTES
            ));
        }
        let mut text = lines.join("\r\n");
        text.push_str("\r\n");
        text
    }

    /// Writes [`Self::summary_text`] as UTF-8 with a byte order mark, which Inno Setup's
    /// `LoadStringsFromFile` reads as Unicode.
    pub fn save_summary(&self, path: &Path) -> Result<()> {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(self.summary_text().as_bytes());
        crate::win::write_atomic_no_reparse(path, &bytes)
    }
}

/// Notes shown on the installer's finish page; the rest stay in the log.
pub const SUMMARY_MAX_NOTES: usize = 6;

fn one_line(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() > 400 {
        let cut: String = joined.chars().take(397).collect();
        format!("{cut}...")
    } else {
        joined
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
    /// A valid SDK server can report zero controllers. None means no valid reply.
    #[serde(default)]
    pub openrgb_controller_count: Option<u32>,
    #[serde(default)]
    pub openrgb_external: bool,
    #[serde(default)]
    pub openrgb_port_conflict: bool,
    pub pawnio: ComponentStatus,
    pub tasks: TaskStatus,
    pub manifest: Option<BackendManifest>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_lists_status_message_and_notes() {
        let mut r = SetupResult::ok("Airglow full install finished.\nSensors are running.", 0);
        r.warnings.push("Turned off the sign-in task \"LibreHardwareMonitor\".".to_string());
        let text = r.summary_text();
        let lines: Vec<&str> = text.trim_end().split("\r\n").collect();
        assert_eq!(lines[0], "ok");
        assert_eq!(lines[1], "Airglow full install finished. Sensors are running.");
        assert_eq!(lines[2], "Turned off the sign-in task \"LibreHardwareMonitor\".");
        assert_eq!(lines.len(), 3);

        r.reboot_required = true;
        assert!(r.summary_text().starts_with("reboot\r\n"));
        r.resume_after_restart = true;
        assert!(r.summary_text().starts_with("resume\r\n"));
        r.reboot_required = false;
        assert!(r.summary_text().starts_with("ok\r\n"));
        assert!(SetupResult::error("declined", 5).summary_text().starts_with("cancelled\r\n"));
        assert!(SetupResult::error("boom", 1).summary_text().starts_with("failed\r\n"));
    }

    #[test]
    fn older_restart_results_do_not_request_an_extra_setup_pass() {
        let legacy = r#"{"ok":true,"exit_code":3010,"message":"Restart","reboot_required":true}"#;
        let result: SetupResult = serde_json::from_str(legacy).unwrap();
        assert!(!result.resume_after_restart);
        assert!(result.summary_text().starts_with("reboot\r\n"));
    }

    #[test]
    fn summary_caps_notes() {
        let mut r = SetupResult::ok("done", 0);
        for i in 0..9 {
            r.warnings.push(format!("note {i}"));
        }
        let text = r.summary_text();
        let lines: Vec<&str> = text.trim_end().split("\r\n").collect();
        assert_eq!(lines.len(), 2 + SUMMARY_MAX_NOTES + 1);
        assert_eq!(lines.last().copied(), Some("3 more notes are in the setup log."));
    }

    #[test]
    fn result_roundtrip() {
        let dir = std::env::temp_dir().join(format!("airglow_result_test_{}", std::process::id()));
        let path = dir.join("setup-result.json");
        let mut r = SetupResult::ok("ready", 0);
        r.warnings.push("needs reboot".to_string());
        r.reboot_required = true;
        r.resume_after_restart = true;
        r.save(&path).unwrap();
        let loaded = SetupResult::load(&path).unwrap();
        assert_eq!(loaded.message, "ready");
        assert!(loaded.ok);
        assert!(loaded.reboot_required);
        assert!(loaded.resume_after_restart);
        assert_eq!(loaded.warnings, vec!["needs reboot".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
