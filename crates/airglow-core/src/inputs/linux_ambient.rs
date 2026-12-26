//! Linux capture policy and bounded conversions, testable without a running display or audio server.
use super::{AudioFrame, DEFAULT_SAMPLE_RATE, FFT_SIZE, SpectrumProcessor, sanitize_pcm_sample};
use std::ffi::{CStr, CString};

#[cfg(target_os = "linux")]
mod pulse;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub(super) use pulse::run_audio_worker;
#[cfg(target_os = "linux")]
pub(super) use x11::ScreenCaptureSession;
#[cfg(test)]
mod tests;

const WAYLAND_ERROR: &str =
    "Wayland requires desktop sharing permission. Screen ambience currently needs an X11 session.";
const DISPLAY_ERROR: &str = "Screen ambience requires a local Linux X11 display.";

// Reject Wayland before opening DISPLAY (often an Xwayland compatibility server). Restrict X11 to
// local Unix displays. In particular, never take screen samples across an SSH-forwarded display.
fn local_display(
    display: Option<&str>,
    session_type: Option<&str>,
    wayland_display: bool,
    wayland_socket: bool,
) -> Result<String, &'static str> {
    if wayland_display
        || wayland_socket
        || session_type.is_some_and(|s| s.eq_ignore_ascii_case("wayland"))
    {
        return Err(WAYLAND_ERROR);
    }
    let display = display.ok_or(DISPLAY_ERROR)?;
    let address = display
        .strip_prefix(':')
        .or_else(|| display.strip_prefix("unix/:"))
        .or_else(|| display.strip_prefix("unix:"))
        .or_else(|| display.strip_prefix("local/:"))
        .ok_or(DISPLAY_ERROR)?;
    let mut parts = address.split('.');
    let digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit()) && s.parse::<u16>().is_ok();
    if !parts.next().is_some_and(digits)
        || parts.next().is_some_and(|s| !digits(s))
        || parts.next().is_some()
    {
        return Err(DISPLAY_ERROR);
    }
    // Explicit protocol prevents x11rb falling back to a localhost TCP listener.
    Ok(format!("unix/:{address}"))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Region {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

fn select_region(
    desktop: Region,
    displays: &mut [(bool, Region)],
    selection: u8,
) -> Option<Region> {
    displays.sort_by_key(|(primary, rect)| (!*primary, rect.x, rect.y));
    let rect = if selection == 0 || displays.is_empty() {
        desktop
    } else {
        displays
            .get(usize::from(selection - 1))
            .unwrap_or(&displays[0])
            .1
    };
    (rect.width > 0
        && rect.height > 0
        && rect.x.checked_add(rect.width)? <= desktop.width.min(i16::MAX as u16)
        && rect.y.checked_add(rect.height)? <= desktop.height.min(i16::MAX as u16))
    .then_some(rect)
}

// Render a small grid on the X server, then average a 4x4 set of samples per lighting cell.
const SUBSAMPLES: usize = 4;
struct PixelLayout {
    bytes: usize,
    alignment: usize,
    msb_first: bool,
    channels: [(u32, u32, f32); 3],
}

impl PixelLayout {
    fn new(bits: u8, pad: u8, msb_first: bool, masks: [u32; 3]) -> Option<Self> {
        if !matches!(bits, 16 | 24 | 32) || !matches!(pad, 8 | 16 | 32) {
            return None;
        }
        let mut occupied = 0u32;
        for mask in masks {
            if mask == 0 || mask & occupied != 0 || mask.leading_zeros() < 32 - u32::from(bits) {
                return None;
            }
            let raw = mask >> mask.trailing_zeros();
            if raw & raw.wrapping_add(1) != 0 {
                return None;
            }
            occupied |= mask;
        }
        let channels = masks.map(|mask| {
            let shift = mask.trailing_zeros();
            let scale = 1.0 / ((mask >> shift) as f32 * (SUBSAMPLES * SUBSAMPLES) as f32);
            (mask, shift, scale)
        });
        Some(Self {
            bytes: usize::from(bits / 8),
            alignment: usize::from(pad / 8),
            msb_first,
            channels,
        })
    }

    fn decode(&self, data: &[u8], width: usize, height: usize, out: &mut Vec<[f32; 3]>) -> bool {
        if !(1..=super::SCREEN_W).contains(&width) || !(1..=super::SCREEN_H).contains(&height) {
            return false;
        }
        let row_len = width * SUBSAMPLES * self.bytes;
        let stride = row_len.div_ceil(self.alignment) * self.alignment;
        let bytes = height * SUBSAMPLES * stride;
        if data.len() < bytes || data.len() > bytes + 3 {
            return false;
        }
        out.clear();
        out.resize(width * height, [0.0; 3]);
        for (y, row) in data[..bytes].chunks_exact(stride).enumerate() {
            let dst = &mut out[(y / SUBSAMPLES) * width..][..width];
            for (x, pixel) in row[..row_len].chunks_exact(self.bytes).enumerate() {
                let mut octets = [0; 4];
                let value = if self.msb_first {
                    octets[4 - self.bytes..].copy_from_slice(pixel);
                    u32::from_be_bytes(octets)
                } else {
                    octets[..self.bytes].copy_from_slice(pixel);
                    u32::from_le_bytes(octets)
                };
                for (sum, (mask, shift, scale)) in dst[x / SUBSAMPLES].iter_mut().zip(self.channels)
                {
                    *sum += ((value & mask) >> shift) as f32 * scale;
                }
            }
        }
        true
    }
}

// Only construct from a sink's monitor_source fields, never from a default input or a name guess.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Monitor {
    name: CString,
    index: u32,
}

impl Monitor {
    fn from_sink(index: u32, name: &CStr) -> Option<Self> {
        let bytes = name.to_bytes();
        if index == u32::MAX || bytes.is_empty() || bytes[0] == b'@' {
            return None;
        }
        Some(Self {
            index,
            name: name.into(),
        })
    }

    fn matches(&self, index: u32, name: &CStr) -> bool {
        self.index == index && self.name.as_c_str() == name
    }
}

const MAX_PACKET_BYTES: usize = FFT_SIZE * 4 * size_of::<f32>();
struct Playback {
    fft: SpectrumProcessor,
    samples: [f32; FFT_SIZE],
    count: usize,
}

impl Playback {
    fn new() -> Self {
        Self {
            fft: SpectrumProcessor::new(DEFAULT_SAMPLE_RATE),
            samples: [0.0; FFT_SIZE],
            count: 0,
        }
    }

    fn push(&mut self, data: &[u8], now: f32) -> Result<Option<AudioFrame>, &'static str> {
        let (samples, tail) = data.as_chunks::<4>();
        if data.len() > MAX_PACKET_BYTES || !tail.is_empty() {
            return Err("Invalid playback monitor packet.");
        }
        let mut newest = None;
        let mut beat = false;
        for bytes in samples {
            self.samples[self.count] = sanitize_pcm_sample(f32::from_le_bytes(*bytes));
            self.count += 1;
            if self.count == FFT_SIZE {
                let mut frame = self.fft.process_mono(&self.samples, now);
                beat |= frame.beat;
                frame.beat = beat;
                newest = Some(frame);
                self.count = 0;
            }
        }
        Ok(newest)
    }
}
