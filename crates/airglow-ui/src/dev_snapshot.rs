//! Developer screenshot hook for UI reviews and README captures.
//!
//! `AIRGLOW_DEV_SNAPSHOT=<file.bmp>` captures the main window once it has settled
//! (`AIRGLOW_DEV_SNAPSHOT_DELAY_MS`, default 2500 ms), writes a 32-bit BMP and exits.
//! Pair it with `AIRGLOW_NO_HARDWARE=1`, `AIRGLOW_INSTANCE_TAG=<tag>` and a scratch
//! `APPDATA` so a preview never touches the installed app, its config or the hardware.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Duration;

use iced::window;

/// Target file for the dev screenshot, if one was requested.
pub fn requested_path() -> Option<PathBuf> {
    std::env::var_os("AIRGLOW_DEV_SNAPSHOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// How long to let the first frames, sensors and animations settle before capturing.
pub fn delay() -> Duration {
    let ms = std::env::var("AIRGLOW_DEV_SNAPSHOT_DELAY_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(2500);
    Duration::from_millis(ms.clamp(200, 60_000))
}

/// Writes an RGBA screenshot as a top-down 32-bit BMP (BGRA rows, negative height).
pub fn write_bmp(path: &PathBuf, shot: &window::Screenshot) -> std::io::Result<()> {
    let w = shot.size.width;
    let h = shot.size.height;
    let row_bytes = (w as usize)
        .checked_mul(4)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "image row overflow"))?;
    let pixel_bytes = row_bytes
        .checked_mul(h as usize)
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "image size overflow"))?;
    let file_size = 54u32
        .checked_add(
            u32::try_from(pixel_bytes).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "BMP exceeds 4 GiB limit")
            })?,
        )
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "BMP size overflow"))?;

    let rgba: &[u8] = shot.rgba.as_ref();
    if rgba.len() != pixel_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "screenshot buffer length mismatch: got {} bytes, expected {} ({}x{}x4)",
                rgba.len(),
                pixel_bytes,
                w,
                h
            ),
        ));
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = BufWriter::new(File::create(path)?);
    // BITMAPFILEHEADER
    out.write_all(b"BM")?;
    out.write_all(&file_size.to_le_bytes())?;
    out.write_all(&0u32.to_le_bytes())?;
    out.write_all(&54u32.to_le_bytes())?;
    // BITMAPINFOHEADER
    out.write_all(&40u32.to_le_bytes())?;
    out.write_all(&(w as i32).to_le_bytes())?;
    out.write_all(&(-(h as i32)).to_le_bytes())?;
    out.write_all(&1u16.to_le_bytes())?;
    out.write_all(&32u16.to_le_bytes())?;
    out.write_all(&0u32.to_le_bytes())?; // BI_RGB
    out.write_all(&(pixel_bytes as u32).to_le_bytes())?;
    out.write_all(&2835i32.to_le_bytes())?;
    out.write_all(&2835i32.to_le_bytes())?;
    out.write_all(&0u32.to_le_bytes())?;
    out.write_all(&0u32.to_le_bytes())?;

    let mut row = Vec::with_capacity(row_bytes);
    for y in 0..h as usize {
        row.clear();
        let start = y * row_bytes;
        for px in rgba[start..start + row_bytes].as_chunks::<4>().0 {
            row.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        out.write_all(&row)?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::write_bmp;
    use iced::Size;
    use iced::window::Screenshot;
    use std::path::PathBuf;

    fn make_shot(width: u32, height: u32, rgba: Vec<u8>) -> Screenshot {
        Screenshot::new(rgba, Size::new(width, height), 1.0)
    }

    #[test]
    fn write_bmp_rejects_mismatched_rgba_length() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_dev_snap_bad_{}",
            std::process::id()
        ));
        let path = dir.join("bad.bmp");
        let shot = make_shot(2, 2, vec![0u8; 8]);
        let err = write_bmp(&path, &shot).expect_err("truncated rgba must fail");
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_bmp_writes_valid_header_and_handles_bare_filename_parent_check() {
        let bare = PathBuf::from("snapshot.bmp");
        assert!(bare.parent().is_some_and(|p| p.as_os_str().is_empty()));

        let dir = std::env::temp_dir().join(format!(
            "airglow_dev_snap_ok_{}",
            std::process::id()
        ));
        let path = dir.join("ok.bmp");
        let shot = make_shot(2, 1, vec![10, 20, 30, 128, 40, 50, 60, 255]);
        write_bmp(&path, &shot).expect("valid rgba writes BMP");
        let bytes = std::fs::read(&path).expect("read written BMP");
        assert_eq!(bytes.len(), 54 + 8);
        assert_eq!(&bytes[0..2], b"BM");
        assert_eq!(&bytes[54..62], &[30, 20, 10, 255, 60, 50, 40, 255]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
