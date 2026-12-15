//! Safe zip extraction and small filesystem helpers for payload staging.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Generous upper bound on total extracted bytes to guard against zip bombs.
const MAX_EXTRACTED_BYTES: u64 = 512 * 1024 * 1024;

/// Extracts `zip_path` into `dest_dir`, rejecting absolute paths, `..` traversal and
/// symlinks. Returns the number of files written.
pub fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<usize> {
    let file = File::open(zip_path).with_context(|| format!("open {}", zip_path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).with_context(|| format!("read zip {}", zip_path.display()))?;
    std::fs::create_dir_all(dest_dir).with_context(|| format!("create {}", dest_dir.display()))?;
    let mut files = 0usize;
    let mut total_written = 0u64;
    let mut buf = [0u8; 64 * 1024];
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .with_context(|| format!("read entry {index} of {}", zip_path.display()))?;
        if entry.is_symlink() {
            bail!(
                "Refusing to extract symlink entry from {}: {:?}",
                zip_path.display(),
                entry.enclosed_name()
            );
        }
        let raw_name = entry
            .name()
            .with_context(|| format!("read entry {index} name in {}", zip_path.display()))?;
        let raw_str: &str = raw_name.as_ref();
        if raw_str.starts_with('/')
            || raw_str.starts_with('\\')
            || raw_str.contains(':')
            || Path::new(raw_str).components().any(|c| {
                matches!(
                    c,
                    Component::Prefix(_) | Component::RootDir | Component::ParentDir
                )
            })
        {
            bail!(
                "Refusing to extract unsafe path from {}: {:?}",
                zip_path.display(),
                raw_str
            );
        }
        let Some(rel) = entry.enclosed_name() else {
            bail!(
                "Refusing to extract unsafe path from {}: {:?}",
                zip_path.display(),
                raw_str
            );
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest_dir.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path)
                .with_context(|| format!("create {}", out_path.display()))?;
            continue;
        }
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        let mut out =
            File::create(&out_path).with_context(|| format!("create {}", out_path.display()))?;
        loop {
            let n = entry
                .read(&mut buf)
                .with_context(|| format!("extract {}", out_path.display()))?;
            if n == 0 {
                break;
            }
            total_written = total_written.saturating_add(n as u64);
            if total_written > MAX_EXTRACTED_BYTES {
                bail!(
                    "Archive {} exceeded the maximum extracted size limit ({} bytes).",
                    zip_path.display(),
                    MAX_EXTRACTED_BYTES
                );
            }
            out.write_all(&buf[..n])
                .with_context(|| format!("write {}", out_path.display()))?;
        }
        files += 1;
    }
    Ok(files)
}

/// Recursively finds the first file named `file_name` (case-insensitive) under `root`.
pub fn find_file(root: &Path, file_name: &str) -> Option<PathBuf> {
    fn walk(dir: &Path, wanted: &str, depth: usize) -> Option<PathBuf> {
        if depth > 8 {
            return None;
        }
        let entries = std::fs::read_dir(dir).ok()?;
        let mut dirs = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if name.to_string_lossy().eq_ignore_ascii_case(wanted) && path.is_file() {
                return Some(path);
            }
            if path.is_dir() {
                dirs.push(path);
            }
        }
        dirs.sort();
        for dir in dirs {
            if let Some(found) = walk(&dir, wanted, depth + 1) {
                return Some(found);
            }
        }
        None
    }
    walk(root, file_name, 0)
}

/// Removes a directory tree, retrying briefly because just-terminated processes or
/// antivirus scanners can keep file handles open for a moment on Windows.
pub fn remove_dir_all_retry(dir: &Path, attempts: u32) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    let mut last_err = None;
    for attempt in 0..attempts.max(1) {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(
                    150 + 150 * u64::from(attempt),
                ));
            }
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| anyhow::anyhow!("could not remove {}", dir.display())))
    .with_context(|| format!("remove {}", dir.display()))
}

/// Renames a directory or file, retrying briefly to ride out transient Windows Defender
/// or recently exited process handle locks.
pub fn rename_retry(src: &Path, dest: &Path, attempts: u32) -> Result<()> {
    let mut last_err = None;
    for attempt in 0..attempts.max(1) {
        match std::fs::rename(src, dest) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(
                    120 + 120 * u64::from(attempt),
                ));
            }
        }
    }
    Err(last_err
        .map(anyhow::Error::from)
        .unwrap_or_else(|| {
            anyhow::anyhow!("could not rename {} to {}", src.display(), dest.display())
        }))
    .with_context(|| format!("rename {} -> {}", src.display(), dest.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "airglow_zip_{label}_{}_{}",
            std::process::id(),
            crate::win::random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn extracts_nested_zip_and_finds_file() {
        let dir = temp_dir("nested");
        let zip_path = dir.join("test.zip");
        make_zip(
            &zip_path,
            &[
                ("top/nested/LibreHardwareMonitor.exe", b"exe"),
                ("root.txt", b"hi"),
            ],
        );
        let out = dir.join("out");
        assert_eq!(extract_zip(&zip_path, &out).unwrap(), 2);
        assert!(out.join("top/nested/LibreHardwareMonitor.exe").is_file());
        assert_eq!(
            find_file(&out, "librehardwaremonitor.exe"),
            Some(out.join("top/nested/LibreHardwareMonitor.exe"))
        );
        remove_dir_all_retry(&out, 2).unwrap();
        assert!(!out.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_zip_slip_traversal_and_absolute_paths() {
        let dir = temp_dir("slip");
        let out = dir.join("out");
        let escaped = dir.join("escaped.txt");

        let traversal_zip = dir.join("traversal.zip");
        make_zip(&traversal_zip, &[("../escaped.txt", b"pwned")]);
        let err = extract_zip(&traversal_zip, &out).unwrap_err().to_string();
        assert!(err.contains("unsafe path"), "{err}");
        assert!(!escaped.exists());

        let abs_zip = dir.join("abs.zip");
        make_zip(&abs_zip, &[("C:/Windows/Temp/evil.txt", b"pwned")]);
        let err = extract_zip(&abs_zip, &out).unwrap_err().to_string();
        assert!(err.contains("unsafe path"), "{err}");

        let root_zip = dir.join("root.zip");
        make_zip(&root_zip, &[("/etc/evil.txt", b"pwned")]);
        let err = extract_zip(&root_zip, &out).unwrap_err().to_string();
        assert!(err.contains("unsafe path"), "{err}");

        let ads_zip = dir.join("ads.zip");
        make_zip(&ads_zip, &[("normal.txt:hidden", b"pwned")]);
        let err = extract_zip(&ads_zip, &out).unwrap_err().to_string();
        assert!(err.contains("unsafe path"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_symlink_entries() {
        let dir = temp_dir("symlink");
        let zip_path = dir.join("sym.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.add_symlink("link.txt", "target.txt", options).unwrap();
            zip.finish().unwrap();
        }
        let out = dir.join("out");
        let err = extract_zip(&zip_path, &out).unwrap_err().to_string();
        assert!(err.contains("symlink"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_missing_dir_is_ok() {
        let dir = temp_dir("missing");
        let _ = std::fs::remove_dir_all(&dir);
        remove_dir_all_retry(&dir, 1).unwrap();
    }
}
