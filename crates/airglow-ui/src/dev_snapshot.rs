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
    let pixel_bytes = (w as usize) * (h as usize) * 4;
    let file_size = 54 + pixel_bytes as u32;

    if let Some(parent) = path.parent() {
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

    let rgba: &[u8] = shot.rgba.as_ref();
    let mut row = Vec::with_capacity(w as usize * 4);
    for y in 0..h as usize {
        row.clear();
        let start = y * w as usize * 4;
        for px in rgba[start..start + w as usize * 4].as_chunks::<4>().0 {
            row.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        out.write_all(&row)?;
    }
    out.flush()
}
