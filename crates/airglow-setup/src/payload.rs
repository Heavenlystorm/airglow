//! Pinned upstream payloads and integrity verification.
//!
//! The lock file is compiled into `AirglowSetup.exe`, so a tampered payload folder
//! next to a portable build cannot silently substitute a different driver or backend
//! without failing the hash check. The build script uses the same lock file to
//! download and stage the release payloads.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{LHM_ASSET, OPENRGB_ASSET, PAWNIO_ASSET, VCREDIST_ASSET};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ComponentLock {
    pub version: String,
    pub asset: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PayloadLock {
    pub schema: u32,
    pub lhm: ComponentLock,
    pub openrgb: ComponentLock,
    pub pawnio: ComponentLock,
    pub vcredist: ComponentLock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    Lhm,
    OpenRgb,
    PawnIo,
    /// Microsoft Visual C++ v14 Redistributable (x64), needed by OpenRGB.
    VcRedist,
}

impl PayloadKind {
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Lhm => LHM_ASSET,
            Self::OpenRgb => OPENRGB_ASSET,
            Self::PawnIo => PAWNIO_ASSET,
            Self::VcRedist => VCREDIST_ASSET,
        }
    }

    pub fn lock(self, lock: &PayloadLock) -> &ComponentLock {
        match self {
            Self::Lhm => &lock.lhm,
            Self::OpenRgb => &lock.openrgb,
            Self::PawnIo => &lock.pawnio,
            Self::VcRedist => &lock.vcredist,
        }
    }
}

const LOCK_JSON: &str = include_str!("../payload.lock.json");

/// Parsed copy of `payload.lock.json` compiled into the helper.
pub fn payload_lock() -> &'static PayloadLock {
    static LOCK: OnceLock<PayloadLock> = OnceLock::new();
    LOCK.get_or_init(|| {
        serde_json::from_str(LOCK_JSON).expect("embedded payload.lock.json must be valid")
    })
}

pub fn lock_for(kind: PayloadKind) -> &'static ComponentLock {
    kind.lock(payload_lock())
}

pub fn payload_path(payload_dir: &Path, kind: PayloadKind) -> PathBuf {
    payload_dir.join(kind.file_name())
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("read {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Verifies one payload file against the pinned lock and returns its path.
pub fn verify_payload(payload_dir: &Path, kind: PayloadKind) -> Result<PathBuf> {
    let pin = lock_for(kind);
    let path = payload_path(payload_dir, kind);
    let meta = std::fs::metadata(&path).map_err(|_| {
        anyhow!(
            "Missing bundled payload {} (expected {} version {}). Reinstall the Airglow helper pack.",
            path.display(),
            kind.file_name(),
            pin.version
        )
    })?;
    if !meta.is_file() {
        bail!("Bundled payload {} is not a file", path.display());
    }
    if pin.size > 0 && meta.len() != pin.size {
        bail!(
            "Bundled payload {} has the wrong size (expected {} bytes, got {}). Reinstall the Airglow helper pack.",
            path.display(),
            pin.size,
            meta.len()
        );
    }
    let actual = sha256_file(&path)?;
    if !actual.eq_ignore_ascii_case(&pin.sha256) {
        bail!(
            "Bundled payload {} failed SHA-256 verification (expected {}, got {}). Reinstall the Airglow helper pack.",
            path.display(),
            pin.sha256,
            actual
        );
    }
    Ok(path)
}

/// Stream-copies `src` to a brand-new file at `dest` while computing SHA-256, removing
/// `dest` if the size or digest does not match. Using `create_new(true)` inside an
/// admin-only staging directory prevents TOCTOU swaps and pre-planted symlinks.
pub fn copy_file_verified(src: &Path, dest: &Path, expected_sha256: &str) -> Result<()> {
    copy_file_verified_with_size(src, dest, expected_sha256, None)
}

fn copy_file_verified_with_size(
    src: &Path,
    dest: &Path,
    expected_sha256: &str,
    expected_size: Option<u64>,
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let mut input = File::open(src).with_context(|| format!("open {}", src.display()))?;
    let meta = input
        .metadata()
        .with_context(|| format!("stat {}", src.display()))?;
    if !meta.is_file() {
        bail!("Bundled payload {} is not a file", src.display());
    }
    if let Some(want_size) = expected_size
        && want_size > 0
        && meta.len() != want_size
    {
        bail!(
            "Bundled payload {} has the wrong size (expected {} bytes, got {}). Reinstall the Airglow helper pack.",
            src.display(),
            want_size,
            meta.len()
        );
    }

    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("create {}", dest.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    let mut copied = 0u64;
    let copy_result: Result<()> = (|| {
        loop {
            let n = input
                .read(&mut buf)
                .with_context(|| format!("read {}", src.display()))?;
            if n == 0 {
                break;
            }
            copied = copied.saturating_add(n as u64);
            if let Some(want_size) = expected_size
                && want_size > 0
                && copied > want_size
            {
                bail!(
                    "Bundled payload {} exceeded expected size ({} bytes). Reinstall the Airglow helper pack.",
                    src.display(),
                    want_size
                );
            }
            hasher.update(&buf[..n]);
            output
                .write_all(&buf[..n])
                .with_context(|| format!("write {}", dest.display()))?;
        }
        output
            .flush()
            .with_context(|| format!("flush {}", dest.display()))?;
        Ok(())
    })();
    drop(output);
    if let Err(e) = copy_result {
        let _ = std::fs::remove_file(dest);
        return Err(e);
    }

    if let Some(want_size) = expected_size
        && want_size > 0
        && copied != want_size
    {
        let _ = std::fs::remove_file(dest);
        bail!(
            "Bundled payload {} has the wrong size (expected {} bytes, got {}). Reinstall the Airglow helper pack.",
            src.display(),
            want_size,
            copied
        );
    }
    let actual = hex_lower(&hasher.finalize());
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        let _ = std::fs::remove_file(dest);
        bail!(
            "Bundled payload {} failed SHA-256 verification (expected {}, got {}). Reinstall the Airglow helper pack.",
            src.display(),
            expected_sha256,
            actual
        );
    }
    Ok(())
}

/// Copies and verifies a pinned payload from `payload_dir` into `staging_dir` in a single
/// pass, returning the path of the verified copy inside `staging_dir`.
pub fn copy_payload_verified(
    payload_dir: &Path,
    kind: PayloadKind,
    staging_dir: &Path,
) -> Result<PathBuf> {
    let pin = lock_for(kind);
    let src = payload_path(payload_dir, kind);
    if !src.exists() {
        bail!(
            "Missing bundled payload {} (expected {} version {}). Reinstall the Airglow helper pack.",
            src.display(),
            kind.file_name(),
            pin.version
        );
    }
    let dest = staging_dir.join(kind.file_name());
    copy_file_verified_with_size(
        &src,
        &dest,
        &pin.sha256,
        (pin.size > 0).then_some(pin.size),
    )?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "airglow_payload_{label}_{}_{}",
            std::process::id(),
            crate::win::random_hex(6)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn embedded_lock_is_valid_and_pinned() {
        let lock = payload_lock();
        assert_eq!(lock.schema, 1);
        for kind in [
            PayloadKind::Lhm,
            PayloadKind::OpenRgb,
            PayloadKind::PawnIo,
            PayloadKind::VcRedist,
        ] {
            let pin = lock_for(kind);
            assert_eq!(pin.sha256.len(), 64, "{:?}", kind);
            assert!(pin.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(pin.url.starts_with("https://"));
            assert!(pin.size > 0);
            assert_eq!(pin.asset, kind.file_name());
        }
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_bytes(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn missing_payload_is_explained() {
        let dir = temp_dir("missing");
        let _ = std::fs::remove_dir_all(&dir);
        let err = verify_payload(&dir, PayloadKind::Lhm)
            .unwrap_err()
            .to_string();
        assert!(err.contains("LibreHardwareMonitor.zip"), "{err}");
        assert!(err.contains("0.9.6"), "{err}");
    }

    #[test]
    fn verify_payload_rejects_non_file_and_size_mismatch() {
        let dir = temp_dir("size");
        // Directory with payload name is rejected as not a file.
        std::fs::create_dir_all(dir.join(LHM_ASSET)).unwrap();
        let err = verify_payload(&dir, PayloadKind::Lhm)
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a file"), "{err}");
        std::fs::remove_dir_all(dir.join(LHM_ASSET)).unwrap();

        // Wrong size is rejected before hashing.
        std::fs::write(dir.join(LHM_ASSET), b"too small").unwrap();
        let err = verify_payload(&dir, PayloadKind::Lhm)
            .unwrap_err()
            .to_string();
        assert!(err.contains("wrong size"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copy_file_verified_succeeds_and_removes_on_mismatch() {
        let dir = temp_dir("copy");
        let src = dir.join("input.bin");
        let ok_dest = dir.join("stage").join("ok.bin");
        let bad_dest = dir.join("stage").join("bad.bin");
        std::fs::write(&src, b"abc").unwrap();

        let digest = sha256_file(&src).unwrap();
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        copy_file_verified(&src, &ok_dest, &digest).unwrap();
        assert_eq!(std::fs::read(&ok_dest).unwrap(), b"abc");

        // SHA-256 mismatch must fail and clean up destination file.
        let err = copy_file_verified(&src, &bad_dest, &"0".repeat(64))
            .unwrap_err()
            .to_string();
        assert!(err.contains("SHA-256 verification"), "{err}");
        assert!(!bad_dest.exists());

        // Size mismatch must fail and clean up destination file.
        let err = copy_file_verified_with_size(&src, &bad_dest, &digest, Some(99))
            .unwrap_err()
            .to_string();
        assert!(err.contains("wrong size"), "{err}");
        assert!(!bad_dest.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
