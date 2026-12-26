//! Tiny append-only logger for the setup helper.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Log {
    path: PathBuf,
    file: Mutex<Option<File>>,
    echo: bool,
}

impl Log {
    pub fn new(path: PathBuf) -> Self {
        let file = if crate::win::reject_reparse_points_for_write(&path).is_ok() {
            if let Some(parent) = path.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            if crate::win::reject_reparse_points_for_write(&path).is_ok() {
                // Keep the log bounded: rotate an oversized file to `.old` on a new run.
                let rotated = path.with_extension("log.old");
                if let Ok(meta) = std::fs::symlink_metadata(&path)
                    && meta.is_file()
                    && meta.len() > 2 * 1024 * 1024
                    && crate::win::reject_reparse_points_for_write(&rotated).is_ok()
                {
                    let _ = std::fs::rename(&path, &rotated);
                }
                crate::win::open_file_no_reparse(&path, false, true).ok()
            } else {
                None
            }
        } else {
            None
        };
        Self {
            path,
            file: Mutex::new(file),
            echo: cfg!(debug_assertions),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn line(&self, level: &str, message: &str) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let text = format!("[{secs}] {level} {message}\n");
        if let Ok(mut guard) = self.file.lock()
            && let Some(file) = guard.as_mut()
        {
            let _ = file.write_all(text.as_bytes());
            let _ = file.flush();
        }
        if self.echo {
            if level == "ERROR" || level == "WARN" {
                let _ = std::io::stderr().write_all(text.as_bytes());
            } else {
                let _ = std::io::stdout().write_all(text.as_bytes());
            }
        }
    }

    pub fn info(&self, message: impl AsRef<str>) {
        self.line("INFO", message.as_ref());
    }

    pub fn warn(&self, message: impl AsRef<str>) {
        self.line("WARN", message.as_ref());
    }

    pub fn error(&self, message: impl AsRef<str>) {
        self.line("ERROR", message.as_ref());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_new_skips_device_prefix_without_panic() {
        let log = Log::new(PathBuf::from(r"\\.\C:\airglow_should_not_exist\setup.log"));
        log.info("ignored");
        assert!(log.file.lock().unwrap().is_none());
    }
}
