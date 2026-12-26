//! Real-time lighting input analyzers:
//! - [`ScreenSampler`]: captures a 48x27 RGB grid via Win32 GDI or local X11 Render.
//! - [`AudioAnalyzer`]: captures playback via WASAPI loopback or a PulseAudio monitor and runs a
//!   radix-2 FFT into 24 log-spaced spectrum bands and bass/beat energy, plus a 120 BPM
//!   synthetic `test_beat` mode for Studio previewing.
//! - [`InputContext`]: lightweight per-frame snapshot passed into `effects::render_zone`.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Horizontal resolution of the downsampled screen ambience grid.
pub const SCREEN_W: usize = 48;
/// Vertical resolution of the downsampled screen ambience grid.
pub const SCREEN_H: usize = 27;
/// Number of log-spaced frequency bands in [`AudioFrame`].
pub const AUDIO_BANDS: usize = 24;
/// Radix-2 FFT block size for audio spectrum analysis.
pub const FFT_SIZE: usize = 1024;

const SCREEN_MIN_INTERVAL: Duration = Duration::from_millis(50); // ~20 FPS
const SCREEN_MAX_ERROR_BACKOFF: Duration = Duration::from_millis(2000);
const SCREEN_SMOOTH: f32 = 0.45;
const AUDIO_SILENCE_DECAY_AFTER: Duration = Duration::from_millis(80);
const AUDIO_STOP_JOIN_TIMEOUT: Duration = Duration::from_millis(80);
#[cfg(any(windows, target_os = "linux", test))]
const DEFAULT_SAMPLE_RATE: u32 = 48_000;

#[cfg(any(windows, test))]
const MAX_EVENT_MODE_FALLBACK_IDS: usize = 32;
#[cfg(any(windows, test))]
const AUDCLNT_E_DEVICE_INVALIDATED_CODE: i32 = 0x8889_0004u32 as i32;

/// Bounded per-endpoint cache of audio devices that rejected event-driven loopback.
/// Transient errors such as `AUDCLNT_E_DEVICE_INVALIDATED` are never cached.
#[cfg(any(windows, test))]
#[derive(Default)]
struct EventModeFallbackCache {
    failed_ids: std::collections::VecDeque<String>,
}

#[cfg(any(windows, test))]
impl EventModeFallbackCache {
    fn is_failed(&self, device_id: Option<&str>) -> bool {
        device_id
            .filter(|id| !id.is_empty())
            .is_some_and(|id| self.failed_ids.iter().any(|cur| cur == id))
    }

    fn record_failure(&mut self, device_id: Option<&str>, hr: i32) {
        if hr == AUDCLNT_E_DEVICE_INVALIDATED_CODE {
            return;
        }
        let Some(id) = device_id.filter(|s| !s.is_empty()) else {
            return;
        };
        if self.failed_ids.iter().any(|cur| cur == id) {
            return;
        }
        if self.failed_ids.len() >= MAX_EVENT_MODE_FALLBACK_IDS {
            self.failed_ids.pop_front();
        }
        self.failed_ids.push_back(id.to_string());
    }
}

/// Capped exponential backoff for repeated GDI capture failures (e.g. Windows lock screen or UAC
/// secure desktop) so `airglow-screen` never thrashes GDI object creation/destruction at 20 Hz.
fn screen_error_backoff(consecutive_errors: u32) -> Duration {
    if consecutive_errors == 0 {
        return SCREEN_MIN_INTERVAL;
    }
    let shift = consecutive_errors.min(6);
    let ms = (SCREEN_MIN_INTERVAL.as_millis() as u64).saturating_mul(1u64 << shift);
    Duration::from_millis(ms).min(SCREEN_MAX_ERROR_BACKOFF)
}

// -----------------------------------------------------------------------------
// Screen capture & sampling
// -----------------------------------------------------------------------------

/// Immutable, cheaply cloneable RGB float frame (`0.0..=1.0`) captured from the desktop.
#[derive(Debug, Clone)]
pub struct ScreenFrame {
    width: usize,
    height: usize,
    pixels: Arc<Vec<[f32; 3]>>,
}

impl ScreenFrame {
    /// Construct a [`ScreenFrame`] from a row-major RGB float grid (`width * height` pixels).
    /// Values are clamped to `0.0..=1.0`. If `pixels.len() < width * height`, missing entries
    /// are padded with black.
    pub fn from_grid(width: usize, height: usize, mut pixels: Vec<[f32; 3]>) -> Self {
        let expected = width.saturating_mul(height);
        for px in &mut pixels {
            px[0] = clamp01(px[0]);
            px[1] = clamp01(px[1]);
            px[2] = clamp01(px[2]);
        }
        if pixels.len() < expected {
            pixels.resize(expected, [0.0, 0.0, 0.0]);
        } else if pixels.len() > expected {
            pixels.truncate(expected);
        }
        Self {
            width,
            height,
            pixels: Arc::new(pixels),
        }
    }

    fn from_clamped_arc(width: usize, height: usize, pixels: Arc<Vec<[f32; 3]>>) -> Self {
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }

    /// Sample the screen colour at normalized coordinates `norm_pos = [x, y]` (`0.0..=1.0`).
    /// When `mirror` is true, `x` is flipped horizontally (`1.0 - x`).
    /// Out-of-range or non-finite coordinates are safely clamped.
    #[inline]
    pub fn sample(&self, norm_pos: [f32; 2], mirror: bool) -> [f32; 3] {
        if self.width == 0 || self.height == 0 || self.pixels.is_empty() {
            return [0.0, 0.0, 0.0];
        }
        let mut x = clamp01(norm_pos[0]);
        let y = clamp01(norm_pos[1]);
        if mirror {
            x = 1.0 - x;
        }
        let max_x = self.width - 1;
        let max_y = self.height - 1;
        let xi = ((x * max_x as f32 + 0.5) as usize).min(max_x);
        let yi = ((y * max_y as f32 + 0.5) as usize).min(max_y);
        self.pixels[yi * self.width + xi]
    }

    /// Sample the screen colour and apply Airglow's saturation colour boost (`saturation: 0..=100`).
    #[inline]
    pub fn sample_boosted(&self, norm_pos: [f32; 2], mirror: bool, saturation: u8) -> [f32; 3] {
        let rgb = self.sample(norm_pos, mirror);
        boost_saturation(rgb, saturation)
    }
}

/// Applies Airglow's saturation boost (`boost = 1.0 + saturation / 50.0`) clamped to `0.0..=1.0`.
#[inline]
pub fn boost_saturation(rgb: [f32; 3], saturation: u8) -> [f32; 3] {
    const INV_3: f32 = 1.0 / 3.0;
    let boost = 1.0 + (saturation.min(100) as f32) * 0.02;
    let grey = (rgb[0] + rgb[1] + rgb[2]) * INV_3;
    [
        (grey + (rgb[0] - grey) * boost).clamp(0.0, 1.0),
        (grey + (rgb[1] - grey) * boost).clamp(0.0, 1.0),
        (grey + (rgb[2] - grey) * boost).clamp(0.0, 1.0),
    ]
}

/// Hand-over between the engine and the screen capture thread.
#[derive(Debug, Default)]
struct ScreenWorkerState {
    active: bool,
    display: u8,
    /// Discard work started before a screen or scene switch, even when reselecting a display.
    generation: u64,
    stop: bool,
    /// Bumped for every finished capture, so the engine takes each grid once.
    seq: u64,
    /// Newest grid and the display it came from.
    latest: Option<(u8, Vec<[f32; 3]>)>,
    /// Recycled grid buffer returned by the engine so the capture thread avoids per-frame allocs.
    recycled: Option<Vec<[f32; 3]>>,
    error_seq: u64,
    last_error: Option<String>,
}

#[derive(Debug, Default)]
struct ScreenWorkerShared {
    state: Mutex<ScreenWorkerState>,
    wake: Condvar,
}

/// Background thread that runs desktop capture. A GDI capture scales the whole desktop down
/// with `HALFTONE` and takes ~25–45 ms, longer than an engine frame, so it must not run on the
/// engine thread that also drives LEDs and fans. The thread is started on first use, sleeps
/// while Screen ambience is off, and stops when the sampler is dropped.
#[derive(Debug)]
struct ScreenWorker {
    shared: Arc<ScreenWorkerShared>,
    handle: Option<JoinHandle<()>>,
}

impl ScreenWorker {
    fn spawn(display: u8) -> Option<Self> {
        let shared = Arc::new(ScreenWorkerShared::default());
        {
            let mut st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.display = display;
            st.active = true;
        }
        let handle = {
            let shared = Arc::clone(&shared);
            thread::Builder::new()
                .name("airglow-screen".to_string())
                .spawn(move || run_screen_worker(&shared))
                .ok()?
        };
        Some(Self {
            shared,
            handle: Some(handle),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ScreenWorkerState> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn configure(&self, active: bool, display: u8) {
        let mut st = self.lock();
        if st.active != active || st.display != display {
            st.active = active;
            st.display = display;
            st.generation = st.generation.wrapping_add(1);
            st.latest = None;
            if st.last_error.take().is_some() {
                st.error_seq = st.error_seq.wrapping_add(1);
            }
            self.shared.wake.notify_all();
        }
    }
}

impl Drop for ScreenWorker {
    fn drop(&mut self) {
        self.lock().stop = true;
        self.shared.wake.notify_all();
        if let Some(handle) = self.handle.take() {
            #[cfg(target_os = "linux")]
            {
                // An unresponsive X server must not stall the engine during a display change.
                // A detached worker owns only its stale state and stops after the blocked call.
                let deadline = Instant::now() + Duration::from_millis(80);
                while !handle.is_finished() {
                    if Instant::now() >= deadline {
                        return;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
            }
            let _ = handle.join();
        }
    }
}

fn run_screen_worker(shared: &ScreenWorkerShared) {
    let mut session = ScreenCaptureSession::new();
    let mut next_due = Instant::now();
    let mut consecutive_errors: u32 = 0;
    let mut last_generation = u64::MAX;
    let mut st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if st.stop {
            return;
        }
        if !st.active {
            consecutive_errors = 0;
            #[cfg(target_os = "linux")]
            session.close();
            st = shared.wake.wait(st).unwrap_or_else(PoisonError::into_inner);
            next_due = Instant::now();
            continue;
        }
        if st.generation != last_generation {
            last_generation = st.generation;
            consecutive_errors = 0;
            next_due = Instant::now();
        }
        let now = Instant::now();
        if now < next_due {
            st = shared
                .wake
                .wait_timeout(st, next_due - now)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        let display = st.display;
        let mut buf = st
            .recycled
            .take()
            .unwrap_or_else(|| Vec::with_capacity(SCREEN_W * SCREEN_H));
        drop(st);
        let started = Instant::now();
        let result = if cfg!(test) || crate::engine::hardware_output_disabled() {
            Err("Live screen capture is disabled in this session.".to_string())
        } else {
            session.capture_into(display, SCREEN_W, SCREEN_H, &mut buf)
        };
        match &result {
            Ok(()) => {
                consecutive_errors = 0;
                // Same pacing as before (at most one capture per 50 ms), measured from the start of
                // a capture so a slow capture does not add a full extra interval.
                next_due = started + SCREEN_MIN_INTERVAL;
            }
            Err(_) => {
                consecutive_errors = consecutive_errors.saturating_add(1);
                next_due = Instant::now() + screen_error_backoff(consecutive_errors);
            }
        }
        st = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        if st.stop || !st.active || st.generation != last_generation {
            continue;
        }
        match result {
            Ok(()) => {
                st.seq = st.seq.wrapping_add(1);
                if let Some((_, old)) = st.latest.replace((display, buf))
                    && st.recycled.is_none()
                {
                    st.recycled = Some(old);
                }
                if st.last_error.is_some() {
                    st.last_error = None;
                    st.error_seq = st.error_seq.wrapping_add(1);
                }
            }
            Err(err) => {
                st.latest = None;
                if st.recycled.is_none() {
                    st.recycled = Some(buf);
                }
                if st.last_error.as_deref() != Some(err.as_str()) {
                    st.last_error = Some(err);
                    st.error_seq = st.error_seq.wrapping_add(1);
                }
            }
        }
    }
}

/// Captures a smoothed 48x27 RGB desktop grid on Windows or Linux X11.
///
/// Only captures while [`ScreenSampler::is_active`] is `true` and at most ~20 times per second.
/// The capture runs on a background thread; [`ScreenSampler::refresh_if_due`] only picks up the
/// newest grid, so the caller never waits for a screen read.
#[derive(Debug)]
pub struct ScreenSampler {
    active: bool,
    display: u8,
    frame: Option<ScreenFrame>,
    frame_pool: [Option<Arc<Vec<[f32; 3]>>>; 2],
    smooth_buf: Vec<[f32; 3]>,
    last_capture: Option<Instant>,
    last_error: Option<String>,
    worker: Option<ScreenWorker>,
    seen_seq: u64,
    seen_error_seq: u64,
}

impl Default for ScreenSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl ScreenSampler {
    pub fn new() -> Self {
        Self {
            active: false,
            display: 1,
            frame: None,
            frame_pool: [None, None],
            smooth_buf: Vec::new(),
            last_capture: None,
            last_error: None,
            worker: None,
            seen_seq: 0,
            seen_error_seq: 0,
        }
    }

    /// Construct a sampler pre-populated with a deterministic [`ScreenFrame`] (useful for tests/previews).
    pub fn from_frame(frame: ScreenFrame) -> Self {
        let smooth_buf = frame.pixels.as_ref().clone();
        Self {
            active: true,
            display: 1,
            frame: Some(frame),
            frame_pool: [None, None],
            smooth_buf,
            last_capture: Some(Instant::now()),
            last_error: None,
            worker: None,
            seen_seq: 0,
            seen_error_seq: 0,
        }
    }

    /// Enable or disable screen capture. Disabling clears the cached frame so stale images are dropped.
    pub fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        if let Some(worker) = &self.worker {
            worker.configure(active, self.display);
        }
        if !active {
            self.frame = None;
            self.smooth_buf.clear();
            self.last_capture = None;
            self.last_error = None;
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Select which display to capture: `0` = all displays (virtual desktop), `1` = primary display,
    /// `2+` = additional displays (falls back to primary if out of range).
    pub fn set_display(&mut self, display: u8) {
        if self.display != display {
            self.display = display;
            self.frame = None;
            self.smooth_buf.clear();
            self.last_capture = None;
            self.last_error = None;
            if let Some(worker) = &self.worker {
                worker.configure(self.active, display);
            }
        }
    }

    pub fn display(&self) -> u8 {
        self.display
    }

    pub fn has_frame(&self) -> bool {
        self.frame.is_some()
    }

    pub fn frame(&self) -> Option<ScreenFrame> {
        self.frame.clone()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Sample the most recently captured frame at normalized coordinates `norm_pos = [x, y]` (`0.0..=1.0`).
    /// Returns `[0.0, 0.0, 0.0]` if no frame has been captured yet.
    pub fn sample(&self, norm_pos: [f32; 2], mirror: bool) -> [f32; 3] {
        match &self.frame {
            Some(f) => f.sample(norm_pos, mirror),
            None => [0.0, 0.0, 0.0],
        }
    }

    /// Takes the newest desktop grid from the capture thread (started on first use) if one has
    /// arrived since the last call. Never waits for a capture. Returns `true` if the frame changed.
    pub fn refresh_if_due(&mut self) -> bool {
        if !self.active {
            return false;
        }
        if self.worker.is_none() {
            self.worker = ScreenWorker::spawn(self.display);
            if self.worker.is_none() {
                self.last_error = Some("could not start the screen capture thread".to_string());
                return false;
            }
        }
        let Some(worker) = &self.worker else {
            return false;
        };
        let (grid, error_update) = {
            let mut st = worker.lock();
            let fresh = st.seq != self.seen_seq;
            self.seen_seq = st.seq;
            let grid = match st.latest.take() {
                Some((display, raw)) if fresh && display == self.display => Some(raw),
                Some((_, stale)) => {
                    if st.recycled.is_none() {
                        st.recycled = Some(stale);
                    }
                    None
                }
                None => None,
            };
            let error_update = if st.error_seq != self.seen_error_seq {
                self.seen_error_seq = st.error_seq;
                Some(st.last_error.clone())
            } else {
                None
            };
            (grid, error_update)
        };
        if let Some(err) = error_update {
            self.last_error = err;
            if self.last_error.is_some() {
                self.frame = None;
                self.smooth_buf.clear();
                self.last_capture = None;
            }
        }
        if grid.is_none()
            && self.last_capture.is_some_and(|last| last.elapsed() > SCREEN_MAX_ERROR_BACKOFF)
        {
            self.frame = None;
            self.smooth_buf.clear();
            self.last_capture = None;
            self.last_error = Some("The display stopped delivering frames.".to_string());
        }
        match grid {
            Some(raw) => {
                self.last_error = None;
                self.last_capture = Some(Instant::now());
                self.ingest_raw_grid(SCREEN_W, SCREEN_H, &raw);
                if let Some(worker) = &self.worker {
                    let mut st = worker.lock();
                    if st.recycled.is_none() {
                        st.recycled = Some(raw);
                    }
                }
                true
            }
            None => false,
        }
    }

    fn ingest_raw_grid(&mut self, width: usize, height: usize, raw: &[[f32; 3]]) {
        let len = width * height;
        if raw.len() != len {
            return;
        }
        if self.smooth_buf.len() != len {
            self.smooth_buf.clear();
            self.smooth_buf.extend_from_slice(raw);
        } else {
            smooth_screen_grid(
                self.smooth_buf.as_flattened_mut(),
                raw.as_flattened(),
                SCREEN_SMOOTH,
            );
        }
        // Reuse an unshared Arc slot from the 2-slot pool so 20 Hz screen captures do zero allocs.
        let slot_idx = if self.frame_pool[0]
            .as_ref()
            .is_none_or(|a| Arc::strong_count(a) == 1)
        {
            0
        } else {
            1
        };
        let arc = match &mut self.frame_pool[slot_idx] {
            Some(existing) if Arc::strong_count(existing) == 1 => {
                let buf = Arc::get_mut(existing).expect("strong_count == 1");
                buf.clear();
                buf.extend_from_slice(&self.smooth_buf);
                Arc::clone(existing)
            }
            slot => {
                let fresh = Arc::new(self.smooth_buf.clone());
                *slot = Some(Arc::clone(&fresh));
                fresh
            }
        };
        self.frame = Some(ScreenFrame::from_clamped_arc(width, height, arc));
    }
}

// -----------------------------------------------------------------------------
// Audio spectrum & beat analysis
// -----------------------------------------------------------------------------

/// Normalized real-time audio analysis snapshot passed to reactive lighting effects.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AudioFrame {
    /// 24 log-spaced frequency bands from bass (`bands[0]`) to treble (`bands[23]`), each `0.0..=1.0`.
    pub bands: [f32; AUDIO_BANDS],
    /// Beat/low-end energy (`0.0..=1.0`).
    pub bass: f32,
    /// Mean spectrum level (`0.0..=1.0`).
    pub level: f32,
    /// True on a detected beat transient.
    pub beat: bool,
}

impl Default for AudioFrame {
    fn default() -> Self {
        Self {
            bands: [0.0; AUDIO_BANDS],
            bass: 0.0,
            level: 0.0,
            beat: false,
        }
    }
}

impl AudioFrame {
    /// Sample the 24-band spectrum at normalized position `norm_x` (`0.0` = bass, `1.0` = treble).
    /// Values >= `1.0` stay on the highest treble band rather than wrapping back to bass.
    pub fn band_at(&self, norm_x: f32) -> f32 {
        if !norm_x.is_finite() {
            return 0.0;
        }
        let x = if norm_x >= 1.0 {
            1.0 - 1e-6
        } else {
            norm_x.rem_euclid(1.0)
        };
        let idx = ((x * AUDIO_BANDS as f32).floor() as usize).min(AUDIO_BANDS - 1);
        self.bands[idx]
    }
}

/// Detects beats when bass energy jumps well above its recent average, rate-limited by `gap_secs`.
#[derive(Debug, Clone)]
pub struct BeatDetector {
    ratio: f32,
    floor: f32,
    gap_secs: f32,
    avg: f32,
    last_beat_secs: f32,
}

impl Default for BeatDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl BeatDetector {
    pub fn new() -> Self {
        Self {
            ratio: 1.45,
            floor: 0.25,
            gap_secs: 0.25,
            avg: 0.0,
            last_beat_secs: -1.0,
        }
    }

    pub fn update(&mut self, bass: f32, now_secs: f32) -> bool {
        let bass = clamp01(bass);
        let is_beat = bass > self.floor
            && bass > self.avg * self.ratio
            && (now_secs - self.last_beat_secs) >= self.gap_secs;
        if is_beat {
            self.last_beat_secs = now_secs;
        }
        self.avg = self.avg * 0.9 + bass * 0.1;
        is_beat
    }

    pub fn reset(&mut self) {
        self.avg = 0.0;
        self.last_beat_secs = -1.0;
    }
}

const REAL_FFT_HALF: usize = FFT_SIZE / 2;

/// Static precomputed planar tables for the 1024-point real-valued FFT (via 512-point complex FFT).
struct RealFftPlan {
    window: [f32; FFT_SIZE],
    bitrev: [u16; REAL_FFT_HALF],
    /// Stage twiddle real parts packed contiguously across stages `half = 1, 2, 4, ..., 256` (511 entries).
    stage_tw_re: [f32; REAL_FFT_HALF - 1],
    /// Stage twiddle imag parts packed contiguously across stages `half = 1, 2, 4, ..., 256` (511 entries).
    stage_tw_im: [f32; REAL_FFT_HALF - 1],
    /// Unpack twiddles `W_1024^k = cos(-2πk/1024) + i*sin(-2πk/1024)` for `k = 0..256`.
    unpack_tw_re: [f32; REAL_FFT_HALF / 2],
    unpack_tw_im: [f32; REAL_FFT_HALF / 2],
}

fn real_fft_plan() -> &'static RealFftPlan {
    static PLAN: OnceLock<RealFftPlan> = OnceLock::new();
    PLAN.get_or_init(|| {
        let mut window = [0.0f32; FFT_SIZE];
        let denom = (FFT_SIZE - 1) as f32;
        for (i, slot) in window.iter_mut().enumerate() {
            *slot = 0.5 * (1.0 - (2.0 * PI * i as f32 / denom).cos());
        }

        let mut bitrev = [0u16; REAL_FFT_HALF];
        let bits = REAL_FFT_HALF.trailing_zeros();
        for (i, slot) in bitrev.iter_mut().enumerate() {
            *slot = (i.reverse_bits() >> (usize::BITS - bits)) as u16;
        }

        let mut stage_tw_re = [0.0f32; REAL_FFT_HALF - 1];
        let mut stage_tw_im = [0.0f32; REAL_FFT_HALF - 1];
        let mut offset = 0usize;
        let mut len = 2usize;
        while len <= REAL_FFT_HALF {
            let half = len >> 1;
            let step = -2.0 * PI / len as f32;
            for k in 0..half {
                let (s, c) = (step * k as f32).sin_cos();
                stage_tw_re[offset + k] = c;
                stage_tw_im[offset + k] = s;
            }
            offset += half;
            len <<= 1;
        }

        let mut unpack_tw_re = [0.0f32; REAL_FFT_HALF / 2];
        let mut unpack_tw_im = [0.0f32; REAL_FFT_HALF / 2];
        let step_n = -2.0 * PI / FFT_SIZE as f32;
        for k in 0..(REAL_FFT_HALF / 2) {
            let (s, c) = (step_n * k as f32).sin_cos();
            unpack_tw_re[k] = c;
            unpack_tw_im[k] = s;
        }

        RealFftPlan {
            window,
            bitrev,
            stage_tw_re,
            stage_tw_im,
            unpack_tw_re,
            unpack_tw_im,
        }
    })
}

/// Integer decimation factor keeping high-sample-rate DACs (88.2/96/176.4/192/384 kHz) near
/// ~44.1–48 kHz before the 1024-point FFT, preserving full sub-bass/kick bin resolution
/// (~46.9 Hz/bin) and wall-clock decay timing without extra FFT CPU load.
pub fn sample_rate_decimation(sample_rate: u32) -> usize {
    if sample_rate <= 72_000 {
        1
    } else {
        ((sample_rate.saturating_add(24_000)) / 48_000).clamp(1, 16) as usize
    }
}

/// Simple boxcar-averaging integer decimator that downsamples high-rate mono PCM streams to
/// ~44.1–48 kHz for `SpectrumProcessor`.
#[derive(Debug, Clone)]
pub struct MonoDecimator {
    factor: usize,
    inv_factor: f32,
    acc: f32,
    count: usize,
}

impl MonoDecimator {
    pub fn new(sample_rate: u32) -> Self {
        let factor = sample_rate_decimation(sample_rate);
        Self {
            factor,
            inv_factor: 1.0 / factor as f32,
            acc: 0.0,
            count: 0,
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    pub fn effective_rate(&self, sample_rate: u32) -> u32 {
        (sample_rate / self.factor.max(1) as u32).max(8_000)
    }

    #[inline(always)]
    pub fn push(&mut self, sample: f32) -> Option<f32> {
        if self.factor <= 1 {
            return Some(sample);
        }
        self.acc += sample;
        self.count += 1;
        if self.count >= self.factor {
            let out = self.acc * self.inv_factor;
            self.acc = 0.0;
            self.count = 0;
            Some(out)
        } else {
            None
        }
    }

    pub fn reset(&mut self) {
        self.acc = 0.0;
        self.count = 0;
    }
}

/// Pure-Rust Hann-windowed real-valued radix-2 FFT and 24-band log-spaced spectrum analyzer with
/// slow auto-gain and fast-attack / soft-release smoothing.
#[derive(Debug, Clone)]
pub struct SpectrumProcessor {
    sample_rate: u32,
    band_bins: [(usize, usize); AUDIO_BANDS],
    band_scales: [f32; AUDIO_BANDS],
    min_bin: usize,
    max_bin: usize,
    peak_decay: f32,
    smooth_decay: f32,
    bass_decay: f32,
    peak: [f32; AUDIO_BANDS],
    smooth: [f32; AUDIO_BANDS],
    bass: f32,
    beats: BeatDetector,
}

impl SpectrumProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8_000);
        let _ = real_fft_plan();
        let bins_vec = build_log_band_bins(rate, FFT_SIZE, AUDIO_BANDS, 40.0, 16_000.0);
        let mut band_bins = [(1usize, 1usize); AUDIO_BANDS];
        let mut band_scales = [0.0f32; AUDIO_BANDS];
        let mut min_bin = FFT_SIZE / 2;
        let mut max_bin = 0usize;
        let inv_fft_scale = 2.0 / FFT_SIZE as f32;
        for (b, &(lo, hi)) in bins_vec.iter().take(AUDIO_BANDS).enumerate() {
            band_bins[b] = (lo, hi);
            let count = (hi - lo + 1).max(1) as f32;
            band_scales[b] = inv_fft_scale / count;
            min_bin = min_bin.min(lo);
            max_bin = max_bin.max(hi);
        }
        // Normalize decay exponents to 48 kHz wall-clock timing so higher/lower sample rates
        // decay at the same physical speed.
        let rate_scale = (48_000.0 / rate as f32).clamp(0.1, 2.0);
        Self {
            sample_rate: rate,
            band_bins,
            band_scales,
            min_bin,
            max_bin,
            peak_decay: 0.995_f32.powf(rate_scale),
            smooth_decay: 0.82_f32.powf(rate_scale),
            bass_decay: 0.80_f32.powf(rate_scale),
            peak: [1e-3; AUDIO_BANDS],
            smooth: [0.0; AUDIO_BANDS],
            bass: 0.0,
            beats: BeatDetector::new(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn reset(&mut self) {
        self.peak = [1e-3; AUDIO_BANDS];
        self.smooth = [0.0; AUDIO_BANDS];
        self.bass = 0.0;
        self.beats.reset();
    }

    /// Analyze a block of mono PCM samples (`-1.0..=1.0`, zero-padded if shorter than [`FFT_SIZE`])
    /// and return the updated [`AudioFrame`].
    pub fn process_mono(&mut self, samples: &[f32], now_secs: f32) -> AudioFrame {
        let mut mags = [0.0f32; FFT_SIZE / 2 + 1];
        compute_real_fft_mags(
            samples,
            real_fft_plan(),
            self.min_bin,
            self.max_bin,
            &mut mags,
        );

        self.accumulate_bands(&mags, now_secs)
    }

    fn accumulate_bands(&mut self, mags: &[f32; FFT_SIZE / 2 + 1], now_secs: f32) -> AudioFrame {
        let mut norm = [0.0f32; AUDIO_BANDS];
        for (b, slot) in norm.iter_mut().enumerate() {
            let (lo_bin, hi_bin) = self.band_bins[b];
            let mut sum = 0.0f32;
            for &mag in &mags[lo_bin..=hi_bin] {
                sum += mag;
            }
            let raw_unclamped = sum * self.band_scales[b];
            let raw = if raw_unclamped.is_finite() && raw_unclamped >= 0.0 {
                raw_unclamped
            } else {
                0.0
            };
            if !self.peak[b].is_finite() {
                self.peak[b] = 1e-3;
            }
            self.peak[b] = raw.max(self.peak[b] * self.peak_decay);
            if !self.peak[b].is_finite() {
                self.peak[b] = 1e-3;
            }
            let n = (raw / self.peak[b].max(1e-4)).clamp(0.0, 1.0);
            *slot = n;
            let prev_smooth = if self.smooth[b].is_finite() {
                self.smooth[b]
            } else {
                0.0
            };
            self.smooth[b] = if n > prev_smooth {
                n
            } else {
                prev_smooth * self.smooth_decay
            };
        }

        let raw_bass = (norm[0] + norm[1] + norm[2] + norm[3]) * 0.25;
        let prev_bass = if self.bass.is_finite() {
            self.bass
        } else {
            0.0
        };
        self.bass = if raw_bass > prev_bass {
            raw_bass
        } else {
            prev_bass * self.bass_decay
        };
        let beat = self.beats.update(raw_bass, now_secs);
        let level = self.smooth.iter().sum::<f32>() * (1.0 / AUDIO_BANDS as f32);

        AudioFrame {
            bands: self.smooth,
            bass: clamp01(self.bass),
            level: clamp01(level),
            beat,
        }
    }

    /// Smoothly decay bands, bass, and auto-gain peaks toward silence when no audio packets arrive.
    pub fn decay(&mut self) -> AudioFrame {
        for p in &mut self.peak {
            if !p.is_finite() {
                *p = 1e-3;
            }
        }
        for s in &mut self.smooth {
            if !s.is_finite() {
                *s = 0.0;
            }
        }
        if !self.bass.is_finite() {
            self.bass = 0.0;
        }
        let peaks_at_floor = self.peak.iter().all(|&p| p <= 1e-3);
        if self.bass == 0.0 && peaks_at_floor && self.smooth.iter().all(|&v| v == 0.0) {
            return AudioFrame::default();
        }
        for (s, p) in self.smooth.iter_mut().zip(self.peak.iter_mut()) {
            *s *= self.smooth_decay;
            if *s < 1e-4 || !s.is_finite() {
                *s = 0.0;
            }
            *p = if p.is_finite() {
                (*p * self.peak_decay).max(1e-3)
            } else {
                1e-3
            };
        }
        self.bass *= self.bass_decay;
        if self.bass < 1e-4 || !self.bass.is_finite() {
            self.bass = 0.0;
        }
        if self.bass == 0.0 && self.smooth.iter().all(|&v| v == 0.0) {
            self.beats.reset();
        }
        let level = self.smooth.iter().sum::<f32>() * (1.0 / AUDIO_BANDS as f32);
        AudioFrame {
            bands: self.smooth,
            bass: clamp01(self.bass),
            level: clamp01(level),
            beat: false,
        }
    }
}

/// Generates a crisp rhythmic 120 BPM beat + 24-band spectrum curve for Studio previewing ("Test beat").
pub fn synthetic_test_beat(t: f32) -> AudioFrame {
    let t = if t.is_finite() { t } else { 0.0 };
    // 120 BPM = 2 beats per second (0.5 s period).
    let beat_phase = (t * 2.0).rem_euclid(1.0);
    let offbeat_phase = (t * 2.0 + 0.5).rem_euclid(1.0);
    let bar_phase = (t * 0.5).rem_euclid(1.0); // 4-beat bar (2.0 s)

    let kick = (-beat_phase * 7.5).exp();
    let hat = (-offbeat_phase * 12.0).exp();
    let snare_window = ((t * 1.0 + 0.5).rem_euclid(1.0)) * 2.0; // hits on beats 2 & 4
    let snare = if snare_window < 1.0 {
        (-snare_window * 9.0).exp()
    } else {
        0.0
    };

    let mut bands = [0.0f32; AUDIO_BANDS];
    for (i, slot) in bands.iter_mut().enumerate() {
        let u = i as f32 / (AUDIO_BANDS - 1) as f32;
        let val = if i < 6 {
            // Sub-bass & kick punch
            let bell = 1.0 - (i as f32 / 6.0) * 0.35;
            kick * bell
        } else if i < 16 {
            // Mid-range melodic groove + snare body
            let melody = 0.5 + 0.5 * ((u * 8.0 - bar_phase * 2.0) * PI).sin();
            0.14 + kick * 0.35 + snare * 0.42 + melody * 0.28 * (0.4 + 0.6 * kick)
        } else {
            // High-frequency hi-hat & air shimmer
            let shimmer = 0.5 + 0.5 * ((u * 14.0 + t * 6.0) * PI).cos();
            hat * 0.72 + snare * 0.25 + kick * 0.15 + shimmer * 0.10
        };
        *slot = val.clamp(0.0, 1.0);
    }

    let bass = kick.clamp(0.0, 1.0);
    let level = (bands.iter().sum::<f32>() / AUDIO_BANDS as f32).clamp(0.0, 1.0);
    let beat = beat_phase < 0.12;

    AudioFrame {
        bands,
        bass,
        level,
        beat,
    }
}

/// Real-time playback audio analyzer backed by OS loopback capture on a lazy worker
/// thread, plus a deterministic 120 BPM `test_beat` preview mode.
pub struct AudioAnalyzer {
    active: bool,
    test_beat: bool,
    started: Instant,
    shared: Arc<Mutex<AudioSharedState>>,
    stop_flag: Arc<AtomicBool>,
    worker_gen: Arc<AtomicU64>,
    worker_done: Option<Arc<(Mutex<bool>, Condvar)>>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Debug, Default)]
struct AudioSharedState {
    frame: AudioFrame,
    last_packet: Option<Instant>,
    capturing: bool,
    error: Option<String>,
}

impl Default for AudioAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AudioAnalyzer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioAnalyzer")
            .field("active", &self.active)
            .field("test_beat", &self.test_beat)
            .field("capturing", &self.is_capturing())
            .finish()
    }
}

impl AudioAnalyzer {
    pub fn new() -> Self {
        Self {
            active: false,
            test_beat: false,
            started: Instant::now(),
            shared: Arc::new(Mutex::new(AudioSharedState::default())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            worker_gen: Arc::new(AtomicU64::new(0)),
            worker_done: None,
            worker: None,
        }
    }

    /// Enable or disable live OS audio capture. When `active` is `true` and `test_beat` is `false`,
    /// the background loopback thread is started lazily.
    pub fn set_active(&mut self, active: bool) {
        if self.active == active {
            return;
        }
        self.active = active;
        self.sync_worker();
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Toggle synthetic 120 BPM Studio preview beat mode.
    pub fn set_test_beat(&mut self, enabled: bool) {
        if self.test_beat == enabled {
            return;
        }
        self.test_beat = enabled;
        self.sync_worker();
    }

    pub fn is_test_beat(&self) -> bool {
        self.test_beat
    }

    /// True while the background audio capture thread is actively streaming from an OS endpoint.
    pub fn is_capturing(&self) -> bool {
        self.shared.lock().map(|g| g.capturing).unwrap_or(false)
    }

    pub fn last_error(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|g| g.error.clone())
    }

    /// Return the current [`AudioFrame`] for animation time `t` (seconds).
    /// - If `test_beat` is enabled, returns [`synthetic_test_beat(t)`].
    /// - Otherwise if `active`, returns the latest smoothed live loopback frame.
    /// - Otherwise returns silence ([`AudioFrame::default()`]).
    pub fn frame(&self, t: f32) -> AudioFrame {
        if self.test_beat {
            return synthetic_test_beat(t);
        }
        if !self.active {
            return AudioFrame::default();
        }
        if let Ok(mut state) = self.shared.lock() {
            if let Some(last) = state.last_packet
                && (state.frame.level > 0.0 || state.frame.bass > 0.0 || state.frame.beat)
                && last.elapsed() > AUDIO_SILENCE_DECAY_AFTER
            {
                // Decay gracefully when loopback delivers no packets (silence/paused).
                for b in &mut state.frame.bands {
                    *b *= 0.85;
                    if *b < 1e-4 {
                        *b = 0.0;
                    }
                }
                state.frame.bass *= 0.82;
                if state.frame.bass < 1e-4 {
                    state.frame.bass = 0.0;
                }
                state.frame.level = (state.frame.bands.iter().sum::<f32>()
                    * (1.0 / AUDIO_BANDS as f32))
                    .clamp(0.0, 1.0);
                state.frame.beat = false;
            }
            return state.frame;
        }
        AudioFrame::default()
    }

    /// Convenience wrapper around [`AudioAnalyzer::frame`] using this analyzer's internal clock.
    pub fn latest_frame(&self) -> AudioFrame {
        self.frame(self.started.elapsed().as_secs_f32())
    }

    /// Stop the background capture thread if running and clear live state.
    /// Bounds waiting on the OS loopback thread to `AUDIO_STOP_JOIN_TIMEOUT` so a hung Bluetooth
    /// or USB audio driver can never freeze the lighting/fan engine thread.
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.worker_gen.fetch_add(1, Ordering::AcqRel);
        let done = self.worker_done.take();
        if let Some(handle) = self.worker.take() {
            let mut exited = handle.is_finished();
            if !exited
                && let Some(sig) = done
            {
                let (lock, cvar) = &*sig;
                let deadline = Instant::now() + AUDIO_STOP_JOIN_TIMEOUT;
                let mut g = lock.lock().unwrap_or_else(PoisonError::into_inner);
                while !*g {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    let (next_g, res) = cvar
                        .wait_timeout(g, rem)
                        .unwrap_or_else(PoisonError::into_inner);
                    g = next_g;
                    if res.timed_out() {
                        break;
                    }
                }
                exited = *g;
            }
            if exited || handle.is_finished() {
                let _ = handle.join();
            }
            // Otherwise detach `handle`: `stop_flag` + bumped `worker_gen` guarantee the old
            // thread exits cleanly without modifying `shared` as soon as the OS call returns.
        }
        if let Ok(mut state) = self.shared.lock() {
            state.frame = AudioFrame::default();
            state.last_packet = None;
            state.capturing = false;
            state.error = None;
        }
    }

    fn sync_worker(&mut self) {
        let want_live = self.active && !self.test_beat;
        if want_live {
            if cfg!(test) || crate::engine::hardware_output_disabled() {
                if let Ok(mut state) = self.shared.lock() {
                    state.error = Some("Live playback capture is disabled in this session.".into());
                }
                return;
            }
            if self.worker.as_ref().is_some_and(|h| !h.is_finished()) {
                return;
            }
            if let Some(old) = self.worker.take() {
                let _ = old.join();
            }
            let stop = Arc::new(AtomicBool::new(false));
            self.stop_flag = Arc::clone(&stop);
            let my_gen = self
                .worker_gen
                .fetch_add(1, Ordering::AcqRel)
                .wrapping_add(1);
            let worker_gen = Arc::clone(&self.worker_gen);
            let done = Arc::new((Mutex::new(false), Condvar::new()));
            let done_for_thread = Arc::clone(&done);
            let shared = Arc::clone(&self.shared);
            let started = self.started;
            self.worker = thread::Builder::new()
                .name("airglow-audio".to_string())
                .spawn(move || {
                    struct DoneGuard(Arc<(Mutex<bool>, Condvar)>);
                    impl Drop for DoneGuard {
                        fn drop(&mut self) {
                            let (lock, cvar) = &*self.0;
                            let mut g = lock.lock().unwrap_or_else(PoisonError::into_inner);
                            *g = true;
                            cvar.notify_all();
                        }
                    }
                    let _done_guard = DoneGuard(done_for_thread);
                    run_audio_worker(stop, my_gen, worker_gen, shared, started);
                })
                .ok();
            self.worker_done = self.worker.is_some().then_some(done);
        } else {
            self.stop();
        }
    }
}

impl Drop for AudioAnalyzer {
    fn drop(&mut self) {
        self.stop();
    }
}

// -----------------------------------------------------------------------------
// InputContext passed into effects::render_zone
// -----------------------------------------------------------------------------

/// Per-frame snapshot of active screen and audio inputs consumed by reactive effects and Studio layers.
#[derive(Debug, Clone, Default)]
pub struct InputContext {
    pub screen: Option<ScreenFrame>,
    pub audio: Option<AudioFrame>,
}

impl InputContext {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn new(screen: Option<ScreenFrame>, audio: Option<AudioFrame>) -> Self {
        Self { screen, audio }
    }

    /// Update the live [`ScreenSampler`] and [`AudioAnalyzer`] according to what the current scene
    /// needs and return a fresh [`InputContext`] for this render frame.
    pub fn capture(
        screen: &mut ScreenSampler,
        need_screen: bool,
        display: u8,
        audio: &mut AudioAnalyzer,
        need_audio: bool,
        t: f32,
    ) -> Self {
        screen.set_display(display);
        screen.set_active(need_screen);
        if need_screen {
            screen.refresh_if_due();
        }

        audio.set_active(need_audio);
        let audio_frame = if need_audio || audio.is_test_beat() {
            Some(audio.frame(t))
        } else {
            None
        };

        Self {
            screen: if need_screen { screen.frame() } else { None },
            audio: audio_frame,
        }
    }

    /// Sample the captured screen at `norm_pos = [x, y]` (`0.0..=1.0`), optionally horizontally mirrored.
    pub fn sample_screen(&self, norm_pos: [f32; 2], mirror: bool) -> [f32; 3] {
        self.screen
            .as_ref()
            .map(|f| f.sample(norm_pos, mirror))
            .unwrap_or([0.0, 0.0, 0.0])
    }

    /// Sample the captured screen and apply saturation boost (`0..=100`).
    pub fn sample_screen_boosted(
        &self,
        norm_pos: [f32; 2],
        mirror: bool,
        saturation: u8,
    ) -> [f32; 3] {
        self.screen
            .as_ref()
            .map(|f| f.sample_boosted(norm_pos, mirror, saturation))
            .unwrap_or([0.0, 0.0, 0.0])
    }

    /// Sample the 24-band audio spectrum at normalized position `norm_x` (`0.0` = bass, `1.0` = treble).
    pub fn audio_band(&self, norm_x: f32) -> f32 {
        self.audio.map(|a| a.band_at(norm_x)).unwrap_or(0.0)
    }

    /// Return current bass/beat energy (`0.0..=1.0`), or `0.0` if audio is inactive.
    pub fn audio_bass(&self) -> f32 {
        self.audio.map(|a| a.bass).unwrap_or(0.0)
    }

    /// Return mean spectrum level (`0.0..=1.0`), or `0.0` if audio is inactive.
    pub fn audio_level(&self) -> f32 {
        self.audio.map(|a| a.level).unwrap_or(0.0)
    }

    /// Return `true` on a beat onset, or `false` if audio is inactive.
    pub fn audio_beat(&self) -> bool {
        self.audio.map(|a| a.beat).unwrap_or(false)
    }

    /// Return the active [`AudioFrame`], or silence if none is present.
    pub fn audio_frame(&self) -> AudioFrame {
        self.audio.unwrap_or_default()
    }
}

// -----------------------------------------------------------------------------
// Compact pure-Rust radix-2 FFT & math helpers
// -----------------------------------------------------------------------------

#[inline(always)]
fn clamp01(v: f32) -> f32 {
    if (0.0..=1.0).contains(&v) {
        v
    } else if v > 1.0 && v.is_finite() {
        1.0
    } else {
        0.0
    }
}

fn build_log_band_bins(
    sample_rate: u32,
    fft_size: usize,
    band_count: usize,
    f_min: f32,
    f_max: f32,
) -> Vec<(usize, usize)> {
    let max_bin = fft_size / 2;
    let bin_hz = sample_rate as f32 / fft_size as f32;
    let ratio = f_max / f_min;
    let mut out = Vec::with_capacity(band_count);

    for i in 0..band_count {
        let lo_hz = f_min * ratio.powf(i as f32 / band_count as f32);
        let hi_hz = f_min * ratio.powf((i + 1) as f32 / band_count as f32);

        let mut lo_bin = (lo_hz / bin_hz).ceil() as usize;
        let mut hi_bin = ((hi_hz / bin_hz).floor() as usize).min(max_bin);

        if lo_bin > hi_bin || lo_bin > max_bin {
            let center_hz = (lo_hz * hi_hz).sqrt();
            let nearest = ((center_hz / bin_hz).round() as usize).clamp(1, max_bin);
            lo_bin = nearest;
            hi_bin = nearest;
        }
        out.push((lo_bin.min(max_bin), hi_bin.min(max_bin)));
    }
    out
}

#[inline]
fn smooth_screen_grid(dst: &mut [f32], src: &[f32], alpha: f32) {
    debug_assert_eq!(dst.len(), src.len());
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d += (s - *d) * alpha;
    }
}

#[inline(always)]
fn sanitize_pcm_sample(s: f32) -> f32 {
    if s.is_finite() {
        s.clamp(-4.0, 4.0)
    } else {
        0.0
    }
}

fn compute_real_fft_mags(
    samples: &[f32],
    plan: &RealFftPlan,
    min_b: usize,
    max_b: usize,
    mags: &mut [f32; FFT_SIZE / 2 + 1],
) {
    let mut re = [0.0f32; REAL_FFT_HALF];
    let mut im = [0.0f32; REAL_FFT_HALF];
    let take = samples.len().min(FFT_SIZE);

    // Pack Hann-windowed even/odd real samples directly in bit-reversed order for the
    // N/2 = 512-point complex FFT (eliminating a separate bit-reversal swap pass).
    let pairs = take / 2;
    let win = &plan.window;
    let bitrev = &plan.bitrev;
    for k in 0..pairs {
        let w0 = sanitize_pcm_sample(samples[2 * k]) * win[2 * k];
        let w1 = sanitize_pcm_sample(samples[2 * k + 1]) * win[2 * k + 1];
        let rev = bitrev[k] as usize;
        re[rev] = w0;
        im[rev] = w1;
    }
    if take % 2 == 1 {
        let w0 = sanitize_pcm_sample(samples[take - 1]) * win[take - 1];
        let rev = bitrev[pairs] as usize;
        re[rev] = w0;
    }

    fft_radix2_precomputed(&mut re, &mut im, &plan.stage_tw_re, &plan.stage_tw_im);

    if min_b == 0 {
        mags[0] = (re[0] + im[0]).abs();
    }
    if max_b >= REAL_FFT_HALF {
        mags[REAL_FFT_HALF] = (re[0] - im[0]).abs();
    }
    let quarter = REAL_FFT_HALF / 2;
    if quarter >= min_b && quarter <= max_b {
        mags[quarter] = (re[quarter] * re[quarter] + im[quarter] * im[quarter]).sqrt();
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            // SAFETY: CPU support for AVX2 + FMA was verified immediately above.
            unsafe {
                unpack_real_fft_mags_avx2(
                    &re,
                    &im,
                    &plan.unpack_tw_re,
                    &plan.unpack_tw_im,
                    min_b,
                    max_b,
                    mags,
                );
            }
            return;
        }
    }

    unpack_real_fft_mags_scalar(
        &re,
        &im,
        &plan.unpack_tw_re,
        &plan.unpack_tw_im,
        1,
        quarter,
        min_b,
        max_b,
        mags,
    );
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn unpack_real_fft_mags_scalar(
    re: &[f32; REAL_FFT_HALF],
    im: &[f32; REAL_FFT_HALF],
    unpack_tw_re: &[f32; REAL_FFT_HALF / 2],
    unpack_tw_im: &[f32; REAL_FFT_HALF / 2],
    start_k: usize,
    end_k: usize,
    min_b: usize,
    max_b: usize,
    mags: &mut [f32; FFT_SIZE / 2 + 1],
) {
    for k in start_k..end_k {
        let mirror = REAL_FFT_HALF - k;
        let need_lo = k >= min_b && k <= max_b;
        let need_hi = mirror >= min_b && mirror <= max_b;
        if !need_lo && !need_hi {
            continue;
        }
        let z_re = re[k];
        let z_im = im[k];
        let m_re = re[mirror];
        let m_im = im[mirror];
        let e_re = 0.5 * (z_re + m_re);
        let e_im = 0.5 * (z_im - m_im);
        let o_re = 0.5 * (z_im + m_im);
        let o_im = 0.5 * (m_re - z_re);
        let wr = unpack_tw_re[k];
        let wi = unpack_tw_im[k];
        let t_re = o_re * wr - o_im * wi;
        let t_im = o_re * wi + o_im * wr;
        if need_lo {
            let x_re = e_re + t_re;
            let x_im = e_im + t_im;
            mags[k] = (x_re * x_re + x_im * x_im).sqrt();
        }
        if need_hi {
            let x_re = e_re - t_re;
            let x_im = t_im - e_im;
            mags[mirror] = (x_re * x_re + x_im * x_im).sqrt();
        }
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn unpack_real_fft_mags_avx2(
    re: &[f32; REAL_FFT_HALF],
    im: &[f32; REAL_FFT_HALF],
    unpack_tw_re: &[f32; REAL_FFT_HALF / 2],
    unpack_tw_im: &[f32; REAL_FFT_HALF / 2],
    min_b: usize,
    max_b: usize,
    mags: &mut [f32; FFT_SIZE / 2 + 1],
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let quarter = REAL_FFT_HALF / 2;
    let half_v = _mm256_set1_ps(0.5);
    let rev_idx = _mm256_setr_epi32(7, 6, 5, 4, 3, 2, 1, 0);
    let re_ptr = re.as_ptr();
    let im_ptr = im.as_ptr();
    let tw_re_ptr = unpack_tw_re.as_ptr();
    let tw_im_ptr = unpack_tw_im.as_ptr();
    let mags_ptr = mags.as_mut_ptr();

    let mut k = 1usize;
    while k + 8 <= quarter {
        let hi_base = REAL_FFT_HALF - k - 7;
        let need_lo = (k + 7) >= min_b && k <= max_b;
        let need_hi = (hi_base + 7) >= min_b && hi_base <= max_b;
        if need_lo || need_hi {
            unsafe {
                let z_re = _mm256_loadu_ps(re_ptr.add(k));
                let z_im = _mm256_loadu_ps(im_ptr.add(k));
                let m_re_raw = _mm256_loadu_ps(re_ptr.add(hi_base));
                let m_im_raw = _mm256_loadu_ps(im_ptr.add(hi_base));
                let m_re = _mm256_permutevar8x32_ps(m_re_raw, rev_idx);
                let m_im = _mm256_permutevar8x32_ps(m_im_raw, rev_idx);

                let e_re = _mm256_mul_ps(half_v, _mm256_add_ps(z_re, m_re));
                let e_im = _mm256_mul_ps(half_v, _mm256_sub_ps(z_im, m_im));
                let o_re = _mm256_mul_ps(half_v, _mm256_add_ps(z_im, m_im));
                let o_im = _mm256_mul_ps(half_v, _mm256_sub_ps(m_re, z_re));

                let wr = _mm256_loadu_ps(tw_re_ptr.add(k));
                let wi = _mm256_loadu_ps(tw_im_ptr.add(k));
                let t_re = _mm256_fnmadd_ps(o_im, wi, _mm256_mul_ps(o_re, wr));
                let t_im = _mm256_fmadd_ps(o_re, wi, _mm256_mul_ps(o_im, wr));

                if need_lo {
                    let x_re = _mm256_add_ps(e_re, t_re);
                    let x_im = _mm256_add_ps(e_im, t_im);
                    let mag = _mm256_sqrt_ps(_mm256_fmadd_ps(x_re, x_re, _mm256_mul_ps(x_im, x_im)));
                    _mm256_storeu_ps(mags_ptr.add(k), mag);
                }
                if need_hi {
                    let x_re = _mm256_sub_ps(e_re, t_re);
                    let x_im = _mm256_sub_ps(t_im, e_im);
                    let mag = _mm256_sqrt_ps(_mm256_fmadd_ps(x_re, x_re, _mm256_mul_ps(x_im, x_im)));
                    let mag_rev = _mm256_permutevar8x32_ps(mag, rev_idx);
                    _mm256_storeu_ps(mags_ptr.add(hi_base), mag_rev);
                }
            }
        }
        k += 8;
    }

    if k < quarter {
        unpack_real_fft_mags_scalar(re, im, unpack_tw_re, unpack_tw_im, k, quarter, min_b, max_b, mags);
    }
}

/// In-place iterative radix-2 Cooley-Tukey FFT on pre-bit-reversed buffers using precomputed
/// planar stage twiddles (multiply-free stages 1–2 and AVX2+FMA vectorized stages for `half >= 8`).
#[inline]
fn fft_radix2_precomputed(re: &mut [f32], im: &mut [f32], tw_re: &[f32], tw_im: &[f32]) {
    let n = re.len();
    debug_assert_eq!(n, im.len());
    debug_assert!(n.is_power_of_two());
    if n <= 1 {
        return;
    }

    // Stage 1 (len = 2, half = 1): twiddle is always (1, 0) — zero multiplications.
    let mut i = 0usize;
    while i < n {
        let u_re = re[i];
        let v_re = re[i + 1];
        let u_im = im[i];
        let v_im = im[i + 1];
        re[i] = u_re + v_re;
        re[i + 1] = u_re - v_re;
        im[i] = u_im + v_im;
        im[i + 1] = u_im - v_im;
        i += 2;
    }
    if n < 4 {
        return;
    }

    // Stage 2 (len = 4, half = 2): twiddles are (1, 0) and (0, -1) — zero multiplications.
    i = 0;
    while i < n {
        let u0_re = re[i];
        let v0_re = re[i + 2];
        let u0_im = im[i];
        let v0_im = im[i + 2];
        re[i] = u0_re + v0_re;
        re[i + 2] = u0_re - v0_re;
        im[i] = u0_im + v0_im;
        im[i + 2] = u0_im - v0_im;

        let u1_re = re[i + 1];
        let v1_re = re[i + 3];
        let u1_im = im[i + 1];
        let v1_im = im[i + 3];
        re[i + 1] = u1_re + v1_im;
        re[i + 3] = u1_re - v1_im;
        im[i + 1] = u1_im - v1_re;
        im[i + 3] = u1_im + v1_re;
        i += 4;
    }
    if n < 8 {
        return;
    }

    // Stage 3 (len = 8, half = 4): offset = 1 + 2 = 3.
    {
        let stage_re = &tw_re[3..7];
        let stage_im = &tw_im[3..7];
        let mut start = 0usize;
        while start < n {
            for k in 0..4 {
                let w_re = stage_re[k];
                let w_im = stage_im[k];
                let u_idx = start + k;
                let v_idx = u_idx + 4;
                let rv = re[v_idx];
                let iv = im[v_idx];
                let t_re = rv * w_re - iv * w_im;
                let t_im = rv * w_im + iv * w_re;
                let u_re = re[u_idx];
                let u_im = im[u_idx];
                re[u_idx] = u_re + t_re;
                im[u_idx] = u_im + t_im;
                re[v_idx] = u_re - t_re;
                im[v_idx] = u_im - t_im;
            }
            start += 8;
        }
    }
    if n < 16 {
        return;
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            // SAFETY: CPU support for AVX2 + FMA was verified immediately above.
            unsafe {
                fft_stages_ge16_avx2(re, im, tw_re, tw_im);
            }
            return;
        }
    }

    let mut offset = 7usize;
    let mut len = 16usize;
    while len <= n {
        let half = len >> 1;
        let stage_re = &tw_re[offset..offset + half];
        let stage_im = &tw_im[offset..offset + half];
        for start in (0..n).step_by(len) {
            for k in 0..half {
                let w_re = stage_re[k];
                let w_im = stage_im[k];
                let u_idx = start + k;
                let v_idx = u_idx + half;
                let rv = re[v_idx];
                let iv = im[v_idx];
                let t_re = rv * w_re - iv * w_im;
                let t_im = rv * w_im + iv * w_re;
                let u_re = re[u_idx];
                let u_im = im[u_idx];
                re[u_idx] = u_re + t_re;
                im[u_idx] = u_im + t_im;
                re[v_idx] = u_re - t_re;
                im[v_idx] = u_im - t_im;
            }
        }
        offset += half;
        len <<= 1;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn fft_stages_ge16_avx2(re: &mut [f32], im: &mut [f32], tw_re: &[f32], tw_im: &[f32]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = re.len();
    let re_ptr = re.as_mut_ptr();
    let im_ptr = im.as_mut_ptr();
    let mut offset = 7usize;
    let mut len = 16usize;
    while len <= n {
        let half = len >> 1;
        let stage_re_ptr = unsafe { tw_re.as_ptr().add(offset) };
        let stage_im_ptr = unsafe { tw_im.as_ptr().add(offset) };
        let mut start = 0usize;
        while start < n {
            let mut k = 0usize;
            while k < half {
                let u_idx = start + k;
                let v_idx = u_idx + half;
                unsafe {
                    let wr = _mm256_loadu_ps(stage_re_ptr.add(k));
                    let wi = _mm256_loadu_ps(stage_im_ptr.add(k));
                    let rv = _mm256_loadu_ps(re_ptr.add(v_idx));
                    let iv = _mm256_loadu_ps(im_ptr.add(v_idx));
                    let t_re = _mm256_fnmadd_ps(iv, wi, _mm256_mul_ps(rv, wr));
                    let t_im = _mm256_fmadd_ps(rv, wi, _mm256_mul_ps(iv, wr));
                    let u_re = _mm256_loadu_ps(re_ptr.add(u_idx));
                    let u_im = _mm256_loadu_ps(im_ptr.add(u_idx));
                    _mm256_storeu_ps(re_ptr.add(u_idx), _mm256_add_ps(u_re, t_re));
                    _mm256_storeu_ps(im_ptr.add(u_idx), _mm256_add_ps(u_im, t_im));
                    _mm256_storeu_ps(re_ptr.add(v_idx), _mm256_sub_ps(u_re, t_re));
                    _mm256_storeu_ps(im_ptr.add(v_idx), _mm256_sub_ps(u_im, t_im));
                }
                k += 8;
            }
            start += len;
        }
        offset += half;
        len <<= 1;
    }
}

// -----------------------------------------------------------------------------
// Platform backends for screen and playback capture.
// -----------------------------------------------------------------------------

#[cfg(windows)]
type ScreenCaptureSession = win_screen::GdiCaptureSession;

#[cfg(any(target_os = "linux", test))]
mod linux_ambient;
#[cfg(target_os = "linux")]
use linux_ambient::{ScreenCaptureSession, run_audio_worker};

#[cfg(not(any(windows, target_os = "linux")))]
struct ScreenCaptureSession;

#[cfg(not(any(windows, target_os = "linux")))]
impl ScreenCaptureSession {
    fn new() -> Self {
        Self
    }

    fn capture_into(
        &mut self,
        _display: u8,
        _width: usize,
        _height: usize,
        _out: &mut Vec<[f32; 3]>,
    ) -> Result<(), String> {
        Err("Screen capture requires Windows or Linux X11.".to_string())
    }
}

#[cfg(windows)]
fn run_audio_worker(
    stop: Arc<AtomicBool>,
    my_gen: u64,
    worker_gen: Arc<AtomicU64>,
    shared: Arc<Mutex<AudioSharedState>>,
    started: Instant,
) {
    win_audio::run_loopback_worker(stop, my_gen, worker_gen, shared, started);
}

#[cfg(not(any(windows, target_os = "linux")))]
fn run_audio_worker(
    _stop: Arc<AtomicBool>,
    my_gen: u64,
    worker_gen: Arc<AtomicU64>,
    shared: Arc<Mutex<AudioSharedState>>,
    _started: Instant,
) {
    if worker_gen.load(Ordering::Acquire) == my_gen
        && let Ok(mut state) = shared.lock()
    {
        state.capturing = false;
        state.error = Some("Playback loopback requires Windows or Linux.".to_string());
    }
}

#[cfg(windows)]
mod win_screen {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};

    type Hwnd = *mut c_void;
    type Hdc = *mut c_void;
    type Hbitmap = *mut c_void;
    type Hgdiobj = *mut c_void;
    type Hmonitor = *mut c_void;
    type Bool = i32;

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SM_XVIRTUALSCREEN: i32 = 76;
    const SM_YVIRTUALSCREEN: i32 = 77;
    const SM_CXVIRTUALSCREEN: i32 = 78;
    const SM_CYVIRTUALSCREEN: i32 = 79;

    const HALFTONE: i32 = 4;
    const SRCCOPY: u32 = 0x00CC_0020;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;
    const MONITORINFOF_PRIMARY: u32 = 1;
    const RECT_CACHE_TTL: Duration = Duration::from_secs(2);

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }

    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 1],
    }

    type MonitorEnumProc =
        unsafe extern "system" fn(Hmonitor, Hdc, *mut Rect, isize) -> Bool;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDC(hwnd: Hwnd) -> Hdc;
        fn ReleaseDC(hwnd: Hwnd, hdc: Hdc) -> i32;
        fn GetSystemMetrics(index: i32) -> i32;
        fn EnumDisplayMonitors(
            hdc: Hdc,
            lprc_clip: *const Rect,
            lpfn_enum: MonitorEnumProc,
            dw_data: isize,
        ) -> Bool;
        fn GetMonitorInfoW(hmonitor: Hmonitor, lpmi: *mut MonitorInfo) -> Bool;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateCompatibleDC(hdc: Hdc) -> Hdc;
        fn DeleteDC(hdc: Hdc) -> Bool;
        fn CreateDIBSection(
            hdc: Hdc,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> Hbitmap;
        fn SelectObject(hdc: Hdc, h: Hgdiobj) -> Hgdiobj;
        fn DeleteObject(ho: Hgdiobj) -> Bool;
        fn SetStretchBltMode(hdc: Hdc, mode: i32) -> i32;
        fn SetBrushOrgEx(hdc: Hdc, x: i32, y: i32, lppt: *mut c_void) -> Bool;
        fn StretchBlt(
            hdc_dest: Hdc,
            x_dest: i32,
            y_dest: i32,
            w_dest: i32,
            h_dest: i32,
            hdc_src: Hdc,
            x_src: i32,
            y_src: i32,
            w_src: i32,
            h_src: i32,
            rop: u32,
        ) -> Bool;
        fn GdiFlush() -> Bool;
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmon: Hmonitor,
        _hdc: Hdc,
        _rect: *mut Rect,
        lparam: isize,
    ) -> Bool {
        let list = unsafe { &mut *(lparam as *mut Vec<(bool, Rect)>) };
        let mut info = MonitorInfo {
            cb_size: size_of::<MonitorInfo>() as u32,
            rc_monitor: Rect::default(),
            rc_work: Rect::default(),
            dw_flags: 0,
        };
        if unsafe { GetMonitorInfoW(hmon, &mut info) } != 0 {
            let is_primary = (info.dw_flags & MONITORINFOF_PRIMARY) != 0;
            list.push((is_primary, info.rc_monitor));
        }
        1
    }

    fn sort_monitor_rects(monitors: &mut [(bool, Rect)]) {
        // Put primary monitor first (display == 1), then secondary monitors deterministically
        // left-to-right, top-to-bottom rather than arbitrary OS enumeration order.
        monitors.sort_by_key(|(primary, rc)| (!*primary, rc.left, rc.top));
    }

    fn resolve_display_rect(display: u8) -> Rect {
        unsafe {
            if display == 0 {
                let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
                let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
                let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
                let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
                if w > 0 && h > 0 {
                    return Rect {
                        left: x,
                        top: y,
                        right: x + w,
                        bottom: y + h,
                    };
                }
            } else {
                let mut monitors: Vec<(bool, Rect)> = Vec::new();
                let ptr = (&mut monitors as *mut Vec<(bool, Rect)>) as isize;
                let _ = EnumDisplayMonitors(null_mut(), null(), enum_monitor_cb, ptr);
                sort_monitor_rects(&mut monitors);
                let idx = (display - 1) as usize;
                if let Some((_, rc)) = monitors.get(idx)
                    && rc.right > rc.left
                    && rc.bottom > rc.top
                {
                    return *rc;
                }
            }

            let w = GetSystemMetrics(SM_CXSCREEN).max(1);
            let h = GetSystemMetrics(SM_CYSCREEN).max(1);
            Rect {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            }
        }
    }

    /// Persistent GDI memory DC + top-down 32-bit DIB section reused across 20 FPS captures
    /// so we never create/destroy GDI objects or allocate staging `bgra` buffers per frame.
    pub struct GdiCaptureSession {
        mem_dc: Hdc,
        dib: Hbitmap,
        old_obj: Hgdiobj,
        bits: *const u8,
        width: usize,
        height: usize,
        cached_rect: Option<(u8, Rect, Instant)>,
    }

    impl GdiCaptureSession {
        pub fn new() -> Self {
            Self {
                mem_dc: null_mut(),
                dib: null_mut(),
                old_obj: null_mut(),
                bits: null(),
                width: 0,
                height: 0,
                cached_rect: None,
            }
        }

        fn release_gdi(&mut self) {
            unsafe {
                if !self.mem_dc.is_null() {
                    if !self.old_obj.is_null() {
                        SelectObject(self.mem_dc, self.old_obj);
                        self.old_obj = null_mut();
                    }
                    DeleteDC(self.mem_dc);
                    self.mem_dc = null_mut();
                }
                if !self.dib.is_null() {
                    DeleteObject(self.dib);
                    self.dib = null_mut();
                }
            }
            self.bits = null();
            self.width = 0;
            self.height = 0;
        }

        fn ensure_dib(&mut self, screen_dc: Hdc, width: usize, height: usize) -> Result<(), String> {
            if !self.mem_dc.is_null()
                && !self.dib.is_null()
                && !self.bits.is_null()
                && self.width == width
                && self.height == height
            {
                return Ok(());
            }
            self.release_gdi();
            unsafe {
                let mem_dc = CreateCompatibleDC(screen_dc);
                if mem_dc.is_null() {
                    return Err("CreateCompatibleDC failed".to_string());
                }
                let bmi = BitmapInfo {
                    bmi_header: BitmapInfoHeader {
                        bi_size: size_of::<BitmapInfoHeader>() as u32,
                        bi_width: width as i32,
                        // Negative height requests a top-down DIB so row 0 is the top of the screen.
                        bi_height: -(height as i32),
                        bi_planes: 1,
                        bi_bit_count: 32,
                        bi_compression: BI_RGB,
                        bi_size_image: 0,
                        bi_x_pels_per_meter: 0,
                        bi_y_pels_per_meter: 0,
                        bi_clr_used: 0,
                        bi_clr_important: 0,
                    },
                    bmi_colors: [0],
                };
                let mut bits_ptr: *mut c_void = null_mut();
                let dib = CreateDIBSection(
                    mem_dc,
                    &bmi,
                    DIB_RGB_COLORS,
                    &mut bits_ptr,
                    null_mut(),
                    0,
                );
                if dib.is_null() || bits_ptr.is_null() {
                    if !dib.is_null() {
                        DeleteObject(dib);
                    }
                    DeleteDC(mem_dc);
                    return Err("CreateDIBSection failed".to_string());
                }
                let old_obj = SelectObject(mem_dc, dib);
                SetStretchBltMode(mem_dc, HALFTONE);
                SetBrushOrgEx(mem_dc, 0, 0, null_mut());
                self.mem_dc = mem_dc;
                self.dib = dib;
                self.old_obj = old_obj;
                self.bits = bits_ptr as *const u8;
                self.width = width;
                self.height = height;
            }
            Ok(())
        }

        fn display_rect(&mut self, display: u8) -> Rect {
            if let Some((cached_disp, rc, at)) = self.cached_rect
                && cached_disp == display
                && at.elapsed() < RECT_CACHE_TTL
            {
                return rc;
            }
            let rc = resolve_display_rect(display);
            self.cached_rect = Some((display, rc, Instant::now()));
            rc
        }

        pub fn capture_into(
            &mut self,
            display: u8,
            width: usize,
            height: usize,
            out: &mut Vec<[f32; 3]>,
        ) -> Result<(), String> {
            let rect = self.display_rect(display);
            let src_w = rect.right - rect.left;
            let src_h = rect.bottom - rect.top;
            if src_w <= 0 || src_h <= 0 {
                return Err("invalid display dimensions".to_string());
            }

            unsafe {
                let screen_dc = GetDC(null_mut());
                if screen_dc.is_null() {
                    return Err("GetDC(NULL) failed".to_string());
                }

                if let Err(err) = self.ensure_dib(screen_dc, width, height) {
                    ReleaseDC(null_mut(), screen_dc);
                    return Err(err);
                }

                let blt_ok = StretchBlt(
                    self.mem_dc,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    screen_dc,
                    rect.left,
                    rect.top,
                    src_w,
                    src_h,
                    SRCCOPY,
                );
                if blt_ok != 0 {
                    GdiFlush();
                }
                ReleaseDC(null_mut(), screen_dc);

                if blt_ok == 0 {
                    self.release_gdi();
                    self.cached_rect = None;
                    return Err("StretchBlt failed (desktop may be locked)".to_string());
                }

                const INV_255: f32 = 1.0 / 255.0;
                let pixel_count = width * height;
                let bgra = std::slice::from_raw_parts(self.bits, pixel_count * 4);
                out.clear();
                out.reserve(pixel_count);
                for px in bgra.as_chunks::<4>().0 {
                    out.push([
                        px[2] as f32 * INV_255,
                        px[1] as f32 * INV_255,
                        px[0] as f32 * INV_255,
                    ]);
                }
                Ok(())
            }
        }
    }

    impl Drop for GdiCaptureSession {
        fn drop(&mut self) {
            self.release_gdi();
        }
    }
}

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WaveGuid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: WaveGuid = WaveGuid {
    data1: 0x0000_0003,
    data2: 0x0000,
    data3: 0x0010,
    data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
};
const KSDATAFORMAT_SUBTYPE_PCM: WaveGuid = WaveGuid {
    data1: 0x0000_0001,
    data2: 0x0000,
    data3: 0x0010,
    data4: [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
};

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct WaveFormatEx {
    w_format_tag: u16,
    n_channels: u16,
    n_samples_per_sec: u32,
    n_avg_bytes_per_sec: u32,
    n_block_align: u16,
    w_bits_per_sample: u16,
    cb_size: u16,
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct WaveFormatExtensible {
    format: WaveFormatEx,
    w_valid_bits_per_sample: u16,
    dw_channel_mask: u32,
    sub_format: WaveGuid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleFormat {
    F32,
    I16,
    I24,
    I32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MixFormat {
    sample_rate: u32,
    channels: usize,
    block_align: usize,
    sample_format: SampleFormat,
}

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
unsafe fn parse_mix_format(ptr: *const WaveFormatEx) -> Result<MixFormat, String> {
    if ptr.is_null() {
        return Err("null WASAPI WaveFormatEx pointer".to_string());
    }
    let wfx = unsafe { ptr.read_unaligned() };
    let tag = wfx.w_format_tag;
    let bits = wfx.w_bits_per_sample;
    let raw_channels = wfx.n_channels;
    if !(1..=32).contains(&raw_channels) {
        return Err(format!("invalid WASAPI channel count {raw_channels}"));
    }
    let sample_rate = wfx.n_samples_per_sec;
    if sample_rate < 8_000 {
        return Err(format!("invalid WASAPI sample rate {sample_rate}"));
    }

    let is_float = if tag == WAVE_FORMAT_IEEE_FLOAT {
        true
    } else if tag == WAVE_FORMAT_PCM {
        false
    } else if tag == WAVE_FORMAT_EXTENSIBLE && wfx.cb_size >= 22 {
        let ext = unsafe { (ptr as *const WaveFormatExtensible).read_unaligned() };
        let sub = ext.sub_format;
        if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
            true
        } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
            false
        } else {
            return Err(format!("unsupported WASAPI extensible format (bits={bits})"));
        }
    } else {
        return Err(format!("unsupported WASAPI format tag 0x{tag:04X}"));
    };

    let sample_format = match (is_float, bits) {
        (true, 32) => SampleFormat::F32,
        (false, 16) => SampleFormat::I16,
        (false, 24) => SampleFormat::I24,
        (false, 32) => SampleFormat::I32,
        _ => return Err(format!("unsupported WASAPI bit depth {bits}")),
    };

    let channels = raw_channels as usize;
    let min_align = channels * (bits as usize / 8);
    let block_align = wfx.n_block_align as usize;
    if block_align < min_align {
        return Err(format!(
            "invalid WASAPI block_align {block_align} < required {min_align}"
        ));
    }

    Ok(MixFormat {
        sample_rate,
        channels,
        block_align,
        sample_format,
    })
}

#[cfg(windows)]
mod win_audio {
    use super::{
        AudioFrame, AudioSharedState, DEFAULT_SAMPLE_RATE, FFT_SIZE, MixFormat, MonoDecimator,
        SampleFormat, SpectrumProcessor, WaveFormatEx, WaveGuid as Guid, parse_mix_format,
        sanitize_pcm_sample,
    };
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    type Hresult = i32;

    const S_OK: Hresult = 0;
    const S_FALSE: Hresult = 1;
    const RPC_E_CHANGED_MODE: Hresult = 0x8001_0106u32 as i32;
    const AUDCLNT_E_DEVICE_INVALIDATED: Hresult = 0x8889_0004u32 as i32;

    const COINIT_MULTITHREADED: u32 = 0x0;
    const CLSCTX_ALL: u32 = 0x17;
    const E_RENDER: u32 = 0;
    const E_CONSOLE: u32 = 0;
    const AUDCLNT_SHAREMODE_SHARED: u32 = 0;
    const AUDCLNT_STREAMFLAGS_LOOPBACK: u32 = 0x0002_0000;
    const AUDCLNT_STREAMFLAGS_EVENTCALLBACK: u32 = 0x0004_0000;
    const AUDCLNT_BUFFERFLAGS_SILENT: u32 = 0x0000_0002;

    const DEVICE_RECHECK_INTERVAL: Duration = Duration::from_secs(3);

    const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };
    const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };
    const IID_I_AUDIO_CLIENT: Guid = Guid {
        data1: 0x1CB9_AD4C,
        data2: 0xDBFA,
        data3: 0x4C32,
        data4: [0xB1, 0x78, 0xC2, 0xF5, 0x68, 0xA7, 0x03, 0xB2],
    };
    const IID_I_AUDIO_CAPTURE_CLIENT: Guid = Guid {
        data1: 0xC8AD_BD64,
        data2: 0xE71E,
        data3: 0x48A0,
        data4: [0xA4, 0xDE, 0x18, 0x5C, 0x39, 0x5C, 0xD3, 0x17],
    };

    // Minimal COM vtable declarations verified against Windows SDK mmdeviceapi.h & Audioclient.h.

    #[repr(C)]
    struct IUnknownVtbl {
        _query_interface: usize,
        _add_ref: usize,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IMMDeviceEnumerator {
        lp_vtbl: *const IMMDeviceEnumeratorVtbl,
    }

    #[repr(C)]
    struct IMMDeviceEnumeratorVtbl {
        base: IUnknownVtbl,
        _enum_audio_endpoints: usize,
        get_default_audio_endpoint: unsafe extern "system" fn(
            *mut IMMDeviceEnumerator,
            u32,
            u32,
            *mut *mut IMMDevice,
        ) -> Hresult,
    }

    #[repr(C)]
    struct IMMDevice {
        lp_vtbl: *const IMMDeviceVtbl,
    }

    #[repr(C)]
    struct IMMDeviceVtbl {
        base: IUnknownVtbl,
        activate: unsafe extern "system" fn(
            *mut IMMDevice,
            *const Guid,
            u32,
            *mut c_void,
            *mut *mut c_void,
        ) -> Hresult,
        _open_property_store: usize,
        get_id: unsafe extern "system" fn(*mut IMMDevice, *mut *mut u16) -> Hresult,
    }

    #[repr(C)]
    struct IAudioClient {
        lp_vtbl: *const IAudioClientVtbl,
    }

    #[repr(C)]
    struct IAudioClientVtbl {
        base: IUnknownVtbl,
        initialize: unsafe extern "system" fn(
            *mut IAudioClient,
            u32,
            u32,
            i64,
            i64,
            *const WaveFormatEx,
            *const Guid,
        ) -> Hresult,
        _get_buffer_size: usize,
        _get_stream_latency: usize,
        _get_current_padding: usize,
        _is_format_supported: usize,
        get_mix_format:
            unsafe extern "system" fn(*mut IAudioClient, *mut *mut WaveFormatEx) -> Hresult,
        _get_device_period: usize,
        start: unsafe extern "system" fn(*mut IAudioClient) -> Hresult,
        stop: unsafe extern "system" fn(*mut IAudioClient) -> Hresult,
        _reset: usize,
        set_event_handle: unsafe extern "system" fn(*mut IAudioClient, *mut c_void) -> Hresult,
        get_service:
            unsafe extern "system" fn(*mut IAudioClient, *const Guid, *mut *mut c_void) -> Hresult,
    }

    #[repr(C)]
    struct IAudioCaptureClient {
        lp_vtbl: *const IAudioCaptureClientVtbl,
    }

    #[repr(C)]
    struct IAudioCaptureClientVtbl {
        base: IUnknownVtbl,
        get_buffer: unsafe extern "system" fn(
            *mut IAudioCaptureClient,
            *mut *const u8,
            *mut u32,
            *mut u32,
            *mut u64,
            *mut u64,
        ) -> Hresult,
        release_buffer: unsafe extern "system" fn(*mut IAudioCaptureClient, u32) -> Hresult,
        get_next_packet_size:
            unsafe extern "system" fn(*mut IAudioCaptureClient, *mut u32) -> Hresult,
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> Hresult;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> Hresult;
        fn CoTaskMemFree(pv: *mut c_void);
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            lp_event_attributes: *mut c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> *mut c_void;
        fn WaitForSingleObject(h_handle: *mut c_void, dw_milliseconds: u32) -> u32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    struct WinHandleGuard(*mut c_void);
    impl Drop for WinHandleGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    struct CoInitGuard(bool);
    impl Drop for CoInitGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComPtr<T>(*mut T);
    impl<T> ComPtr<T> {
        fn as_ptr(&self) -> *mut T {
            self.0
        }
    }
    impl<T> Drop for ComPtr<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let vtbl = *(self.0 as *const *const IUnknownVtbl);
                    ((*vtbl).release)(self.0 as *mut c_void);
                }
            }
        }
    }

    struct CoTaskMemPtr<T>(*mut T);
    impl<T> Drop for CoTaskMemPtr<T> {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CoTaskMemFree(self.0 as *mut c_void) };
            }
        }
    }

    fn device_id_string(dev: *mut IMMDevice) -> Option<String> {
        let mut raw_id: *mut u16 = null_mut();
        let hr = unsafe { ((*(*dev).lp_vtbl).get_id)(dev, &mut raw_id) };
        if hr < 0 || raw_id.is_null() {
            return None;
        }
        let _guard = CoTaskMemPtr(raw_id);
        let mut len = 0usize;
        unsafe {
            while *raw_id.add(len) != 0 && len < 1024 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(raw_id, len);
            Some(String::from_utf16_lossy(slice))
        }
    }

    /// Decodes PCM/float WASAPI frames into `block[block_len..]` with format dispatch hoisted
    /// outside the per-frame loop, integer decimation for 96/192 kHz DACs, and fast stereo `F32`
    /// specialization, firing `on_event` whenever a full `FFT_SIZE` block is ready. Silent packets
    /// fast-path to `on_event(None)` without running any FFT.
    #[allow(clippy::too_many_arguments)]
    fn consume_wasapi_packet(
        data: *const u8,
        frames: usize,
        silent: bool,
        fmt: &MixFormat,
        decim: &mut MonoDecimator,
        block: &mut [f32; FFT_SIZE],
        block_len: &mut usize,
        mut on_event: impl FnMut(Option<&[f32; FFT_SIZE]>),
    ) {
        if frames == 0 {
            return;
        }
        let factor = decim.factor().max(1);
        if silent || data.is_null() {
            // Fast-path silence: decay spectrum directly without running FFTs on all-zero blocks.
            decim.reset();
            let mut rem = frames / factor;
            while *block_len + rem >= FFT_SIZE {
                rem -= FFT_SIZE - *block_len;
                *block_len = 0;
                on_event(None);
            }
            if rem > 0 {
                block[*block_len..*block_len + rem].fill(0.0);
                *block_len += rem;
            }
            return;
        }

        // If a burst exceeds 4 decimated FFT blocks, skip oldest frames so latency stays bounded.
        let max_keep = FFT_SIZE * 4 * factor;
        let skip_frames = frames.saturating_sub(max_keep);
        if skip_frames > 0 {
            decim.reset();
        }
        let kept_frames = frames - skip_frames;
        let start_byte = skip_frames.saturating_mul(fmt.block_align);
        let kept_bytes = kept_frames.saturating_mul(fmt.block_align);
        let bytes = unsafe { std::slice::from_raw_parts(data.add(start_byte), kept_bytes) };
        let inv_ch = 1.0 / fmt.channels as f32;

        #[inline(always)]
        fn push_sample(
            sample: f32,
            decim: &mut MonoDecimator,
            block: &mut [f32; FFT_SIZE],
            block_len: &mut usize,
            on_event: &mut impl FnMut(Option<&[f32; FFT_SIZE]>),
        ) {
            let Some(decimated) = decim.push(sample) else {
                return;
            };
            block[*block_len] = decimated;
            *block_len += 1;
            if *block_len == FFT_SIZE {
                on_event(Some(block));
                *block_len = 0;
            }
        }

        match fmt.sample_format {
            SampleFormat::F32 if fmt.channels == 2 && fmt.block_align == 8 => {
                for f in bytes.as_chunks::<8>().0 {
                    let l = sanitize_pcm_sample(f32::from_le_bytes([f[0], f[1], f[2], f[3]]));
                    let r = sanitize_pcm_sample(f32::from_le_bytes([f[4], f[5], f[6], f[7]]));
                    push_sample((l + r) * 0.5, decim, block, block_len, &mut on_event);
                }
            }
            SampleFormat::F32 => {
                let ch_count = fmt.channels.min(fmt.block_align / 4);
                for frame_bytes in bytes.chunks_exact(fmt.block_align) {
                    let mut sum = 0.0f32;
                    for ch in 0..ch_count {
                        let off = ch * 4;
                        sum += sanitize_pcm_sample(f32::from_le_bytes([
                            frame_bytes[off],
                            frame_bytes[off + 1],
                            frame_bytes[off + 2],
                            frame_bytes[off + 3],
                        ]));
                    }
                    push_sample(sum * inv_ch, decim, block, block_len, &mut on_event);
                }
            }
            SampleFormat::I16 => {
                const INV_I16: f32 = 1.0 / 32768.0;
                let scale = INV_I16 * inv_ch;
                let ch_count = fmt.channels.min(fmt.block_align / 2);
                for frame_bytes in bytes.chunks_exact(fmt.block_align) {
                    let mut sum = 0.0f32;
                    for ch in 0..ch_count {
                        let off = ch * 2;
                        let v = i16::from_le_bytes([frame_bytes[off], frame_bytes[off + 1]]);
                        sum += v as f32;
                    }
                    push_sample(sum * scale, decim, block, block_len, &mut on_event);
                }
            }
            SampleFormat::I24 => {
                const INV_I24: f32 = 1.0 / 8_388_608.0;
                let scale = INV_I24 * inv_ch;
                let ch_count = fmt.channels.min(fmt.block_align / 3);
                for frame_bytes in bytes.chunks_exact(fmt.block_align) {
                    let mut sum = 0.0f32;
                    for ch in 0..ch_count {
                        let off = ch * 3;
                        let raw = ((frame_bytes[off] as i32) << 8)
                            | ((frame_bytes[off + 1] as i32) << 16)
                            | ((frame_bytes[off + 2] as i32) << 24);
                        sum += (raw >> 8) as f32;
                    }
                    push_sample(sum * scale, decim, block, block_len, &mut on_event);
                }
            }
            SampleFormat::I32 => {
                const INV_I32: f32 = 1.0 / 2_147_483_648.0;
                let scale = INV_I32 * inv_ch;
                let ch_count = fmt.channels.min(fmt.block_align / 4);
                for frame_bytes in bytes.chunks_exact(fmt.block_align) {
                    let mut sum = 0.0f32;
                    for ch in 0..ch_count {
                        let off = ch * 4;
                        let v = i32::from_le_bytes([
                            frame_bytes[off],
                            frame_bytes[off + 1],
                            frame_bytes[off + 2],
                            frame_bytes[off + 3],
                        ]);
                        sum += v as f32;
                    }
                    push_sample(sum * scale, decim, block, block_len, &mut on_event);
                }
            }
        }
    }

    pub fn run_loopback_worker(
        stop: Arc<AtomicBool>,
        my_gen: u64,
        worker_gen: Arc<AtomicU64>,
        shared: Arc<Mutex<AudioSharedState>>,
        started: Instant,
    ) {
        let hr = unsafe { CoInitializeEx(null_mut(), COINIT_MULTITHREADED) };
        let should_uninit = hr == S_OK || hr == S_FALSE;
        if hr < 0 && hr != RPC_E_CHANGED_MODE {
            if worker_gen.load(Ordering::Acquire) == my_gen
                && let Ok(mut state) = shared.lock()
            {
                state.capturing = false;
                state.error = Some(format!("CoInitializeEx failed: 0x{:08X}", hr as u32));
            }
            return;
        }
        let _co_guard = CoInitGuard(should_uninit);

        while !stop.load(Ordering::Acquire) {
            match run_single_endpoint(&stop, my_gen, &worker_gen, &shared, started) {
                Ok(()) => {
                    // Clean exit (stop requested or default output changed).
                }
                Err(err) => {
                    if worker_gen.load(Ordering::Acquire) == my_gen
                        && let Ok(mut state) = shared.lock()
                    {
                        state.capturing = false;
                        state.error = Some(err);
                    }
                    // Back off briefly before retrying if audio service/device is unavailable.
                    for _ in 0..20 {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }

        if worker_gen.load(Ordering::Acquire) == my_gen
            && let Ok(mut state) = shared.lock()
        {
            state.capturing = false;
        }
    }

    fn activate_audio_client(device: *mut IMMDevice) -> Result<ComPtr<IAudioClient>, String> {
        unsafe {
            let mut raw: *mut c_void = null_mut();
            let hr = ((*(*device).lp_vtbl).activate)(
                device,
                &IID_I_AUDIO_CLIENT,
                CLSCTX_ALL,
                null_mut(),
                &mut raw,
            );
            if hr < 0 || raw.is_null() {
                return Err(format!("IAudioClient::Activate failed: 0x{:08X}", hr as u32));
            }
            Ok(ComPtr(raw as *mut IAudioClient))
        }
    }

    fn run_single_endpoint(
        stop: &AtomicBool,
        my_gen: u64,
        worker_gen: &AtomicU64,
        shared: &Mutex<AudioSharedState>,
        started: Instant,
    ) -> Result<(), String> {
        let enumerator = unsafe {
            let mut raw: *mut c_void = null_mut();
            let hr = CoCreateInstance(
                &CLSID_MM_DEVICE_ENUMERATOR,
                null_mut(),
                CLSCTX_ALL,
                &IID_IMM_DEVICE_ENUMERATOR,
                &mut raw,
            );
            if hr < 0 || raw.is_null() {
                return Err(format!("IMMDeviceEnumerator unavailable: 0x{:08X}", hr as u32));
            }
            ComPtr(raw as *mut IMMDeviceEnumerator)
        };

        let device = unsafe {
            let mut raw: *mut IMMDevice = null_mut();
            let hr = ((*(*enumerator.as_ptr()).lp_vtbl).get_default_audio_endpoint)(
                enumerator.as_ptr(),
                E_RENDER,
                E_CONSOLE,
                &mut raw,
            );
            if hr < 0 || raw.is_null() {
                return Err(format!("no default audio output device: 0x{:08X}", hr as u32));
            }
            ComPtr(raw)
        };
        let active_id = device_id_string(device.as_ptr());

        // Declare `event_guard` before `audio_client` so reverse drop order always runs
        // `IAudioClient::Release()` before `CloseHandle(raw_ev)` (MSDN SetEventHandle contract).
        let mut event_guard: Option<WinHandleGuard> = None;
        let mut audio_client = activate_audio_client(device.as_ptr())?;

        let mix_ptr = unsafe {
            let mut raw: *mut WaveFormatEx = null_mut();
            let hr = ((*(*audio_client.as_ptr()).lp_vtbl).get_mix_format)(
                audio_client.as_ptr(),
                &mut raw,
            );
            if hr < 0 || raw.is_null() {
                return Err(format!("GetMixFormat failed: 0x{:08X}", hr as u32));
            }
            CoTaskMemPtr(raw)
        };
        let mix_fmt = unsafe { parse_mix_format(mix_ptr.0)? };

        // Prefer event-driven WASAPI loopback to avoid 100 Hz polling during silence;
        // fall back cleanly to standard loopback polling if the driver rejects EVENTCALLBACK.
        // Scope fallback per endpoint device ID and never cache transient invalidation errors.
        static EVENT_MODE_FAILED: std::sync::OnceLock<
            Mutex<super::EventModeFallbackCache>,
        > = std::sync::OnceLock::new();
        let fallback_cache = EVENT_MODE_FAILED
            .get_or_init(|| Mutex::new(super::EventModeFallbackCache::default()));
        let skip_event_mode = fallback_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_failed(active_id.as_deref());
        let raw_ev = if skip_event_mode {
            null_mut()
        } else {
            unsafe { CreateEventW(null_mut(), 0, 0, null()) }
        };
        let mut failed_stage = "IAudioClient::Initialize(LOOPBACK)";
        let hr = if !raw_ev.is_null() {
            let hr_ev = unsafe {
                ((*(*audio_client.as_ptr()).lp_vtbl).initialize)(
                    audio_client.as_ptr(),
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                    1_000_000,
                    0,
                    mix_ptr.0,
                    null(),
                )
            };
            if hr_ev >= 0 {
                let hr_set = unsafe {
                    ((*(*audio_client.as_ptr()).lp_vtbl).set_event_handle)(
                        audio_client.as_ptr(),
                        raw_ev,
                    )
                };
                if hr_set >= 0 {
                    event_guard = Some(WinHandleGuard(raw_ev));
                    hr_ev
                } else {
                    unsafe { CloseHandle(raw_ev) };
                    fallback_cache
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .record_failure(active_id.as_deref(), hr_set);
                    failed_stage = "IAudioClient::SetEventHandle";
                    hr_set
                }
            } else {
                unsafe { CloseHandle(raw_ev) };
                fallback_cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .record_failure(active_id.as_deref(), hr_ev);
                // Re-activate a fresh IAudioClient before polling initialization because a
                // failed Initialize call can leave the previous instance rejecting reuse.
                audio_client = activate_audio_client(device.as_ptr())?;
                unsafe {
                    ((*(*audio_client.as_ptr()).lp_vtbl).initialize)(
                        audio_client.as_ptr(),
                        AUDCLNT_SHAREMODE_SHARED,
                        AUDCLNT_STREAMFLAGS_LOOPBACK,
                        1_000_000,
                        0,
                        mix_ptr.0,
                        null(),
                    )
                }
            }
        } else {
            unsafe {
                ((*(*audio_client.as_ptr()).lp_vtbl).initialize)(
                    audio_client.as_ptr(),
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    1_000_000,
                    0,
                    mix_ptr.0,
                    null(),
                )
            }
        };
        if hr < 0 {
            return Err(format!("{failed_stage} failed: 0x{:08X}", hr as u32));
        }

        let capture_client = unsafe {
            let mut raw: *mut c_void = null_mut();
            let hr = ((*(*audio_client.as_ptr()).lp_vtbl).get_service)(
                audio_client.as_ptr(),
                &IID_I_AUDIO_CAPTURE_CLIENT,
                &mut raw,
            );
            if hr < 0 || raw.is_null() {
                return Err(format!(
                    "GetService(IAudioCaptureClient) failed: 0x{:08X}",
                    hr as u32
                ));
            }
            ComPtr(raw as *mut IAudioCaptureClient)
        };

        let hr = unsafe { ((*(*audio_client.as_ptr()).lp_vtbl).start)(audio_client.as_ptr()) };
        if hr < 0 {
            return Err(format!("IAudioClient::Start failed: 0x{:08X}", hr as u32));
        }

        if worker_gen.load(Ordering::Acquire) == my_gen
            && let Ok(mut state) = shared.lock()
        {
            state.capturing = true;
            state.error = None;
        }

        let mut decim = MonoDecimator::new(mix_fmt.sample_rate);
        let eff_rate = decim.effective_rate(mix_fmt.sample_rate);
        let mut processor = SpectrumProcessor::new(eff_rate.max(DEFAULT_SAMPLE_RATE / 6));
        let mut block = [0.0f32; FFT_SIZE];
        let mut block_len = 0usize;
        let mut last_device_check = Instant::now();
        let mut last_audio_at: Option<Instant> = None;
        let mut in_silence = false;

        let result = loop {
            if stop.load(Ordering::Acquire) {
                break Ok(());
            }

            if last_device_check.elapsed() >= DEVICE_RECHECK_INTERVAL {
                last_device_check = Instant::now();
                if let Some(ref cur_id) = active_id {
                    let mut raw_def: *mut IMMDevice = null_mut();
                    let hr = unsafe {
                        ((*(*enumerator.as_ptr()).lp_vtbl).get_default_audio_endpoint)(
                            enumerator.as_ptr(),
                            E_RENDER,
                            E_CONSOLE,
                            &mut raw_def,
                        )
                    };
                    if hr >= 0 && !raw_def.is_null() {
                        let def_dev = ComPtr(raw_def);
                        if device_id_string(def_dev.as_ptr()).as_deref() != Some(cur_id.as_str()) {
                            // Default output changed (e.g. headphones plugged in): re-open.
                            break Ok(());
                        }
                    }
                }
            }

            let mut packet_frames: u32 = 0;
            let hr = unsafe {
                ((*(*capture_client.as_ptr()).lp_vtbl).get_next_packet_size)(
                    capture_client.as_ptr(),
                    &mut packet_frames,
                )
            };
            if hr == AUDCLNT_E_DEVICE_INVALIDATED {
                break Ok(());
            } else if hr < 0 {
                break Err(format!("GetNextPacketSize failed: 0x{:08X}", hr as u32));
            }

            if packet_frames == 0 {
                if last_audio_at.is_some_and(|t| t.elapsed() > super::AUDIO_SILENCE_DECAY_AFTER) {
                    if !in_silence {
                        in_silence = true;
                        block_len = 0;
                        decim.reset();
                    }
                    let decayed = processor.decay();
                    if worker_gen.load(Ordering::Acquire) == my_gen
                        && let Ok(mut state) = shared.lock()
                    {
                        state.frame = decayed;
                    }
                }
                if let Some(ref ev) = event_guard {
                    unsafe {
                        WaitForSingleObject(ev.0, 50);
                    }
                } else {
                    thread::sleep(Duration::from_millis(16));
                }
                continue;
            }

            in_silence = false;
            last_audio_at = Some(Instant::now());

            let mut latest_frame: Option<AudioFrame> = None;
            let mut burst_beat = false;
            while packet_frames > 0 && !stop.load(Ordering::Acquire) {
                let mut data_ptr: *const u8 = null();
                let mut num_frames: u32 = 0;
                let mut flags: u32 = 0;
                let hr = unsafe {
                    ((*(*capture_client.as_ptr()).lp_vtbl).get_buffer)(
                        capture_client.as_ptr(),
                        &mut data_ptr,
                        &mut num_frames,
                        &mut flags,
                        null_mut(),
                        null_mut(),
                    )
                };
                if hr == AUDCLNT_E_DEVICE_INVALIDATED {
                    let _ = unsafe {
                        ((*(*audio_client.as_ptr()).lp_vtbl).stop)(audio_client.as_ptr())
                    };
                    return Ok(());
                } else if hr < 0 {
                    let _ = unsafe {
                        ((*(*audio_client.as_ptr()).lp_vtbl).stop)(audio_client.as_ptr())
                    };
                    return Err(format!("GetBuffer failed: 0x{:08X}", hr as u32));
                }

                let silent = (flags & AUDCLNT_BUFFERFLAGS_SILENT) != 0;
                let now_secs = started.elapsed().as_secs_f32();
                consume_wasapi_packet(
                    data_ptr,
                    num_frames as usize,
                    silent,
                    &mix_fmt,
                    &mut decim,
                    &mut block,
                    &mut block_len,
                    |ev| {
                        let frame = match ev {
                            Some(blk) => processor.process_mono(blk, now_secs),
                            None => processor.decay(),
                        };
                        burst_beat |= frame.beat;
                        latest_frame = Some(AudioFrame {
                            beat: burst_beat,
                            ..frame
                        });
                    },
                );

                let _ = unsafe {
                    ((*(*capture_client.as_ptr()).lp_vtbl).release_buffer)(
                        capture_client.as_ptr(),
                        num_frames,
                    )
                };

                packet_frames = 0;
                let hr = unsafe {
                    ((*(*capture_client.as_ptr()).lp_vtbl).get_next_packet_size)(
                        capture_client.as_ptr(),
                        &mut packet_frames,
                    )
                };
                if hr < 0 {
                    break;
                }
            }

            // Publish once per packet burst instead of locking on every FFT block.
            if let Some(frame) = latest_frame
                && worker_gen.load(Ordering::Acquire) == my_gen
                && let Ok(mut state) = shared.lock()
            {
                state.frame = frame;
                state.last_packet = Some(Instant::now());
            }
        };

        let _ = unsafe { ((*(*audio_client.as_ptr()).lp_vtbl).stop)(audio_client.as_ptr()) };
        result
    }
}

// -----------------------------------------------------------------------------
// Unit tests
// -----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient_screen_frame() -> ScreenFrame {
        // 4x2 grid where R = x / 3 and G = y, B = 0.25.
        let mut pixels = Vec::with_capacity(8);
        for y in 0..2 {
            for x in 0..4 {
                pixels.push([x as f32 / 3.0, y as f32, 0.25]);
            }
        }
        ScreenFrame::from_grid(4, 2, pixels)
    }

    #[test]
    fn screen_sampling_and_mirroring() {
        let sampler = ScreenSampler::from_frame(gradient_screen_frame());

        // Top-left (0, 0) -> R=0.0, G=0.0, B=0.25
        let tl = sampler.sample([0.0, 0.0], false);
        assert!((tl[0] - 0.0).abs() < 1e-5);
        assert!((tl[1] - 0.0).abs() < 1e-5);
        assert!((tl[2] - 0.25).abs() < 1e-5);

        // Top-right (1, 0) -> R=1.0, G=0.0
        let tr = sampler.sample([1.0, 0.0], false);
        assert!((tr[0] - 1.0).abs() < 1e-5);
        assert!((tr[1] - 0.0).abs() < 1e-5);

        // Mirrored top-left samples the top-right pixel!
        let tl_mirrored = sampler.sample([0.0, 0.0], true);
        assert!((tl_mirrored[0] - 1.0).abs() < 1e-5);
        assert!((tl_mirrored[1] - 0.0).abs() < 1e-5);

        // Mirrored bottom-right samples the bottom-left pixel (R=0.0, G=1.0).
        let br_mirrored = sampler.sample([1.0, 1.0], true);
        assert!((br_mirrored[0] - 0.0).abs() < 1e-5);
        assert!((br_mirrored[1] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn screen_capture_runs_off_the_calling_thread() {
        let mut sampler = ScreenSampler::new();
        sampler.set_active(true);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut slowest = Duration::ZERO;
        // The capture thread delivers a frame, or reports why it cannot (e.g. no desktop on a
        // headless runner); either way the caller is never blocked by the capture itself.
        while !sampler.has_frame() && sampler.last_error().is_none() && Instant::now() < deadline {
            let t0 = Instant::now();
            sampler.refresh_if_due();
            slowest = slowest.max(t0.elapsed());
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            sampler.has_frame() || sampler.last_error().is_some(),
            "no frame and no error after 5 s"
        );
        assert!(slowest < Duration::from_millis(15), "refresh blocked for {slowest:?}");

        // Turning it off drops the frame and parks the thread; dropping joins it promptly.
        sampler.set_active(false);
        assert!(!sampler.has_frame());
        assert!(!sampler.refresh_if_due());
        let t0 = Instant::now();
        drop(sampler);
        assert!(t0.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn screen_sampling_bounds_clamping_and_inactive_empty() {
        let empty = ScreenSampler::new();
        assert!(!empty.is_active());
        assert_eq!(empty.sample([0.5, 0.5], false), [0.0, 0.0, 0.0]);

        let sampler = ScreenSampler::from_frame(gradient_screen_frame());
        // Out-of-bounds negative and >1 values clamp cleanly without panicking.
        assert_eq!(
            sampler.sample([-5.0, -2.0], false),
            sampler.sample([0.0, 0.0], false)
        );
        assert_eq!(
            sampler.sample([9.0, 4.0], false),
            sampler.sample([1.0, 1.0], false)
        );
        // Non-finite inputs clamp safely to 0.0.
        assert_eq!(
            sampler.sample([f32::NAN, f32::INFINITY], false),
            sampler.sample([0.0, 0.0], false)
        );

        // Saturation boost stays bounded to 0..=1.
        let ctx = InputContext::new(sampler.frame(), None);
        let boosted = ctx.sample_screen_boosted([1.0, 0.0], false, 100);
        for c in boosted {
            assert!((0.0..=1.0).contains(&c));
        }
        assert!(boosted[0] >= 0.99);
    }

    #[test]
    fn fft_spectrum_localizes_bass_and_treble_and_normalizes() {
        let mut proc = SpectrumProcessor::new(48_000);

        // 1) Pure 100 Hz bass sine wave.
        let bass_wave: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (2.0 * PI * 100.0 * i as f32 / 48_000.0).sin())
            .collect();
        let bass_frame = proc.process_mono(&bass_wave, 0.5);

        for &b in &bass_frame.bands {
            assert!(b.is_finite() && (0.0..=1.0).contains(&b));
        }
        assert!((0.0..=1.0).contains(&bass_frame.bass));
        assert!((0.0..=1.0).contains(&bass_frame.level));

        let low_energy: f32 = bass_frame.bands[0..6].iter().sum();
        let high_energy: f32 = bass_frame.bands[16..24].iter().sum();
        assert!(
            low_energy > high_energy * 4.0,
            "expected bass energy ({low_energy}) to dominate treble ({high_energy})"
        );
        assert!(bass_frame.bass > 0.2);

        // 2) Pure 6000 Hz treble sine wave on a fresh processor.
        let mut proc_hi = SpectrumProcessor::new(48_000);
        let treble_wave: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (2.0 * PI * 6_000.0 * i as f32 / 48_000.0).sin())
            .collect();
        let treble_frame = proc_hi.process_mono(&treble_wave, 0.5);
        let treble_low: f32 = treble_frame.bands[0..6].iter().sum();
        let treble_high: f32 = treble_frame.bands[16..24].iter().sum();
        assert!(
            treble_high > treble_low * 4.0,
            "expected treble energy ({treble_high}) to dominate bass ({treble_low})"
        );

        // 3) Silence decays smoothly toward 0 without NaNs.
        let decayed = proc.decay();
        assert!(decayed.bass < bass_frame.bass);
        assert!(!decayed.beat);
    }

    #[test]
    fn test_beat_generates_120_bpm_pulses_and_spectrum() {
        let mut analyzer = AudioAnalyzer::new();
        analyzer.set_test_beat(true);
        assert!(analyzer.is_test_beat());

        // Right on the beat (t = 0.0, 0.5, 1.0 s at 120 BPM).
        let on_beat_0 = analyzer.frame(0.0);
        let between_beats = analyzer.frame(0.35);
        let on_beat_1 = analyzer.frame(0.5);

        assert!(on_beat_0.beat, "expected beat flag at t=0.0");
        assert!(on_beat_1.beat, "expected beat flag at t=0.5 (120 BPM)");
        assert!(!between_beats.beat, "expected no beat flag at t=0.35");

        assert!(
            on_beat_0.bass > 0.9 && on_beat_1.bass > 0.9,
            "expected strong bass kick on beat"
        );
        assert!(
            between_beats.bass < 0.2,
            "expected bass decay between beats, got {}",
            between_beats.bass
        );

        for f in [on_beat_0, between_beats, on_beat_1] {
            for &b in &f.bands {
                assert!(b.is_finite() && (0.0..=1.0).contains(&b));
            }
            assert!((0.0..=1.0).contains(&f.level));
        }

        // InputContext helper wiring works cleanly.
        let ctx = InputContext::new(None, Some(on_beat_0));
        assert!(ctx.audio_beat());
        assert!((ctx.audio_bass() - on_beat_0.bass).abs() < 1e-6);
        assert!((ctx.audio_band(0.0) - on_beat_0.bands[0]).abs() < 1e-6);
        assert!((ctx.audio_band(1.0) - on_beat_0.bands[AUDIO_BANDS - 1]).abs() < 1e-6);
    }

    /// The packed real FFT must match a plain DFT of the same Hann-windowed block, including
    /// odd-length blocks and non-finite samples (treated as silence).
    #[test]
    fn real_fft_matches_naive_dft() {
        let plan = real_fft_plan();
        let full: Vec<f32> = (0..FFT_SIZE)
            .map(|i| match i {
                17 => f32::NAN,
                311 => f32::INFINITY,
                777 => f32::NEG_INFINITY,
                _ => {
                    let t = i as f32 / 48_000.0;
                    0.55 * (2.0 * PI * 95.0 * t).sin()
                        + 0.30 * (2.0 * PI * 1_120.0 * t).cos()
                        + 0.25 * (2.0 * PI * 6_400.0 * t).sin()
                }
            })
            .collect();
        for sig in [&full[..], &full[..517]] {
            let mut mags = [0.0f32; FFT_SIZE / 2 + 1];
            compute_real_fft_mags(sig, plan, 0, FFT_SIZE / 2, &mut mags);
            let x: Vec<f64> = (0..FFT_SIZE)
                .map(|i| match sig.get(i) {
                    Some(&s) if s.is_finite() => s as f64 * plan.window[i] as f64,
                    _ => 0.0,
                })
                .collect();
            for (k, &got) in mags.iter().enumerate() {
                let (mut re, mut im) = (0.0f64, 0.0f64);
                for (n, &v) in x.iter().enumerate() {
                    let ang = -2.0 * std::f64::consts::PI * (k * n) as f64 / FFT_SIZE as f64;
                    re += v * ang.cos();
                    im += v * ang.sin();
                }
                let want = (re * re + im * im).sqrt();
                assert!(
                    (got as f64 - want).abs() < 2e-3 * want.max(1.0),
                    "len={} bin={k}: fft={got} dft={want}",
                    sig.len()
                );
            }
        }
    }

    #[test]
    fn screen_error_backoff_scales_exponentially_and_caps_at_two_seconds() {
        assert_eq!(screen_error_backoff(0), Duration::from_millis(50));
        assert_eq!(screen_error_backoff(1), Duration::from_millis(100));
        assert_eq!(screen_error_backoff(2), Duration::from_millis(200));
        assert_eq!(screen_error_backoff(3), Duration::from_millis(400));
        assert_eq!(screen_error_backoff(4), Duration::from_millis(800));
        assert_eq!(screen_error_backoff(5), Duration::from_millis(1600));
        assert_eq!(screen_error_backoff(6), Duration::from_millis(2000));
        assert_eq!(screen_error_backoff(100), Duration::from_millis(2000));
    }

    #[test]
    fn high_sample_rate_192khz_decimation_preserves_sub_bass_and_treble_resolution() {
        assert_eq!(sample_rate_decimation(44_100), 1);
        assert_eq!(sample_rate_decimation(48_000), 1);
        assert_eq!(sample_rate_decimation(96_000), 2);
        assert_eq!(sample_rate_decimation(192_000), 4);

        let sr = 192_000u32;
        let mut decim = MonoDecimator::new(sr);
        let eff_rate = decim.effective_rate(sr);
        assert_eq!(eff_rate, 48_000);
        let mut proc_bass = SpectrumProcessor::new(eff_rate);

        // 80 Hz kick drum sine wave sampled at 192 kHz (4096 raw samples -> 1024 decimated)
        let mut decimated_bass = Vec::with_capacity(FFT_SIZE);
        for i in 0..(FFT_SIZE * decim.factor()) {
            let s = (2.0 * PI * 80.0 * i as f32 / sr as f32).sin();
            if let Some(d) = decim.push(s) {
                decimated_bass.push(d);
            }
        }
        assert_eq!(decimated_bass.len(), FFT_SIZE);
        let frame = proc_bass.process_mono(&decimated_bass, 0.5);
        // Sub-bass bands 0..4 must cleanly distinguish an 80 Hz tone (not collapse onto 187.5 Hz!)
        let sub_bass: f32 = frame.bands[0..4].iter().sum();
        let mid_high: f32 = frame.bands[8..24].iter().sum();
        assert!(
            sub_bass > mid_high * 3.0,
            "192 kHz 80 Hz tone should localize in sub-bass ({sub_bass}) vs mid/high ({mid_high})"
        );
        assert!(frame.bass > 0.25);
    }

    #[test]
    fn audio_stop_is_bounded_and_does_not_block_on_idle_analyzer() {
        let mut analyzer = AudioAnalyzer::new();
        let t0 = Instant::now();
        analyzer.stop();
        assert!(t0.elapsed() < Duration::from_millis(20));
    }

    #[test]
    fn event_mode_fallback_cache_is_scoped_bounded_and_skips_transient_errors() {
        let mut cache = EventModeFallbackCache::default();
        // Transient device-invalidated errors must never disable event mode.
        cache.record_failure(Some("dev-a"), AUDCLNT_E_DEVICE_INVALIDATED_CODE);
        assert!(!cache.is_failed(Some("dev-a")));

        // Permanent error only affects that endpoint, not others.
        cache.record_failure(Some("dev-a"), -2004287480);
        assert!(cache.is_failed(Some("dev-a")));
        assert!(!cache.is_failed(Some("dev-b")));
        assert!(!cache.is_failed(None));

        // Cache is bounded and evicts the oldest entry.
        for i in 0..MAX_EVENT_MODE_FALLBACK_IDS {
            cache.record_failure(Some(&format!("dev-{i}")), -2004287480);
        }
        assert!(!cache.is_failed(Some("dev-a")));
        assert!(cache.is_failed(Some(&format!("dev-{}", MAX_EVENT_MODE_FALLBACK_IDS - 1))));
    }

    #[test]
    fn spectrum_decay_resets_auto_gain_peak_during_silence() {
        let mut proc = SpectrumProcessor::new(48_000);
        let loud: Vec<f32> = (0..FFT_SIZE)
            .map(|i| (2.0 * PI * 440.0 * i as f32 / 48_000.0).sin())
            .collect();
        let _ = proc.process_mono(&loud, 0.0);
        let high_peak = proc.peak.iter().copied().fold(0.0f32, f32::max);
        assert!(high_peak > 0.05, "expected elevated auto-gain peak, got {high_peak}");

        for _ in 0..800 {
            let _ = proc.decay();
        }
        let decayed_peak = proc.peak.iter().copied().fold(0.0f32, f32::max);
        assert!(
            decayed_peak < high_peak * 0.25,
            "silence decay must lower stale auto-gain peak ({high_peak} -> {decayed_peak})"
        );
    }

    #[test]
    fn parse_mix_format_rejects_short_block_align_bad_channels_and_low_sample_rate() {
        let valid_ext = WaveFormatExtensible {
            format: WaveFormatEx {
                w_format_tag: WAVE_FORMAT_EXTENSIBLE,
                n_channels: 2,
                n_samples_per_sec: 48_000,
                n_avg_bytes_per_sec: 48_000 * 8,
                n_block_align: 8,
                w_bits_per_sample: 32,
                cb_size: 22,
            },
            w_valid_bits_per_sample: 32,
            dw_channel_mask: 0x3,
            sub_format: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
        };
        let parsed = unsafe { parse_mix_format(&raw const valid_ext.format) }.expect("valid ext");
        assert_eq!(parsed.channels, 2);
        assert_eq!(parsed.block_align, 8);
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.sample_format, SampleFormat::F32);

        // Malformed n_block_align < min_align (would have over-read WASAPI packet buffer!).
        let mut short_align = valid_ext;
        short_align.format.n_block_align = 4;
        assert!(unsafe { parse_mix_format(&raw const short_align.format) }.is_err());

        // n_channels == 0 and n_channels > 32 rejected.
        let mut zero_ch = valid_ext;
        zero_ch.format.n_channels = 0;
        assert!(unsafe { parse_mix_format(&raw const zero_ch.format) }.is_err());

        let mut too_many_ch = valid_ext;
        too_many_ch.format.n_channels = 33;
        too_many_ch.format.n_block_align = 33 * 4;
        assert!(unsafe { parse_mix_format(&raw const too_many_ch.format) }.is_err());

        // Sample rate < 8000 Hz rejected.
        let mut low_sr = valid_ext;
        low_sr.format.n_samples_per_sec = 4_000;
        assert!(unsafe { parse_mix_format(&raw const low_sr.format) }.is_err());
    }

    #[test]
    fn spectrum_processor_survives_huge_inf_nan_bursts_and_recovers_immediately() {
        let mut proc = SpectrumProcessor::new(48_000);

        let toxic: Vec<f32> = (0..FFT_SIZE)
            .map(|i| match i % 4 {
                0 => 1e30,
                1 => f32::INFINITY,
                2 => f32::NEG_INFINITY,
                _ => f32::NAN,
            })
            .collect();
        let toxic_frame = proc.process_mono(&toxic, 0.0);
        for &b in &toxic_frame.bands {
            assert!(b.is_finite() && (0.0..=1.0).contains(&b), "band poisoned: {b}");
        }
        assert!(toxic_frame.bass.is_finite() && (0.0..=1.0).contains(&toxic_frame.bass));
        assert!(toxic_frame.level.is_finite() && (0.0..=1.0).contains(&toxic_frame.level));
        for &p in &proc.peak {
            assert!(p.is_finite() && p < 1e4, "auto-gain peak blown out: {p}");
        }

        // Also inject direct non-finite peak corruption and verify decay + next frame heal immediately.
        proc.peak[0] = f32::INFINITY;
        proc.peak[1] = f32::NAN;
        let dec = proc.decay();
        assert!(dec.bass.is_finite() && dec.level.is_finite());
        assert!(proc.peak.iter().all(|p| p.is_finite()));

        // Normal 120 Hz sine wave right after the 1e30/INF/NaN burst must light up immediately.
        let normal: Vec<f32> = (0..FFT_SIZE)
            .map(|i| 0.7 * (2.0 * PI * 120.0 * i as f32 / 48_000.0).sin())
            .collect();
        let recovered = proc.process_mono(&normal, 0.05);
        for &b in &recovered.bands {
            assert!(b.is_finite() && (0.0..=1.0).contains(&b));
        }
        assert!(
            recovered.bass > 0.15 && recovered.level > 0.02,
            "auto-gain failed to recover immediately after 1e30/INF/NaN frame: {recovered:?}"
        );
    }
}
