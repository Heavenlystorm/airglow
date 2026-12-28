//! Motion engine: one clock for page transitions, overlay entrances, value tweens (count-ups,
//! gauge sweeps), chart reveals, live-graph glides, the accent flare and Aurora's living
//! backdrop.
//!
//! Views stay pure: every visual quantity is a function of the recorded events and
//! `Instant::now()`. `update()` only records events (`page_changed`, `overlay_opened`, `flare`,
//! `track`), and the app subscribes to frame ticks only while `wants_frames()` says something
//! is moving. Nothing animates while the window is hidden or unfocused, and the level follows
//! the user's Motion setting (`Full`, `Reduced`, `Off`, or Windows' "Animation effects").

use std::cell::Cell;
use std::time::Instant;

use airglow_core::config::MotionPref;

/// Resolved motion level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotionLevel {
    Full,
    Reduced,
    Off,
}

impl MotionLevel {
    pub fn resolve(pref: MotionPref) -> Self {
        match pref {
            MotionPref::Full => Self::Full,
            MotionPref::Reduced => Self::Reduced,
            MotionPref::Off => Self::Off,
            MotionPref::System => {
                if windows_animations_enabled() {
                    Self::Full
                } else {
                    Self::Off
                }
            }
        }
    }
}

/// Windows "Animation effects" (Settings → Accessibility → Visual effects).
#[cfg(windows)]
pub fn windows_animations_enabled() -> bool {
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut core::ffi::c_void, win_ini: u32) -> i32;
    }
    let mut enabled: i32 = 1;
    // SAFETY: SPI_GETCLIENTAREAANIMATION writes a single BOOL into the provided pointer.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    ok == 0 || enabled != 0
}

#[cfg(not(windows))]
pub fn windows_animations_enabled() -> bool {
    true
}

/// Cubic ease-out (fast start, soft landing).
#[inline(always)]
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let u = 1.0 - t;
    1.0 - u * u * u
}

/// Cubic ease-in-out.
#[inline(always)]
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let u = -2.0 * t + 2.0;
        1.0 - (u * u * u) * 0.5
    }
}

/// Ease-out with a small overshoot (playful settle for gauges and toggles).
#[inline(always)]
pub fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.25;
    let c3 = c1 + 1.0;
    let u = t - 1.0;
    let u2 = u * u;
    1.0 + c3 * (u2 * u) + c1 * u2
}

#[derive(Debug, Clone)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    dur: f32,
    done: Cell<bool>,
}

impl Tween {
    fn new(from: f32, to: f32, start: Instant, dur: f32) -> Self {
        let already_done = dur <= 0.0 || (to - from).abs() < f32::EPSILON;
        Self {
            from,
            to,
            start,
            dur,
            done: Cell::new(already_done),
        }
    }

    #[inline]
    fn value_at(&self, now: Instant) -> f32 {
        if self.done.get() {
            return self.to;
        }
        let elapsed = now.saturating_duration_since(self.start).as_secs_f32();
        if elapsed >= self.dur {
            self.done.set(true);
            return self.to;
        }
        let t = elapsed / self.dur.max(0.001);
        self.from + (self.to - self.from) * ease_out(t)
    }

    #[inline]
    fn is_done_at(&self, now: Instant) -> bool {
        if self.done.get() {
            return true;
        }
        if now.saturating_duration_since(self.start).as_secs_f32() >= self.dur {
            self.done.set(true);
            true
        } else {
            false
        }
    }
}

const KNOWN_SLOTS: usize = 11;

#[inline(always)]
fn known_slot(key: &str) -> Option<usize> {
    let b = key.as_bytes();
    match (b.len(), b.first().copied()) {
        (8, Some(b'c')) => {
            if b == b"cpu_temp" {
                Some(0)
            } else if b == b"cpu_load" {
                Some(3)
            } else {
                None
            }
        }
        (8, Some(b'g')) => {
            if b == b"gpu_temp" {
                Some(1)
            } else if b == b"gpu_load" {
                Some(4)
            } else {
                None
            }
        }
        (8, Some(b's')) if b == b"ssd_temp" => Some(2),
        (8, Some(b'r')) if b == b"ram_load" => Some(5),
        (8, Some(b'n')) if b == b"net_down" => Some(9),
        (8, Some(b'f')) if b == b"fan_duty" => Some(10),
        (9, Some(b'c')) if b == b"cpu_power" => Some(6),
        (9, Some(b'g')) if b == b"gpu_power" => Some(7),
        (11, Some(b't')) if b == b"total_power" => Some(8),
        _ => None,
    }
}

const PAGE_SECS: f32 = 0.34;
const OVERLAY_SECS: f32 = 0.22;
const REVEAL_SECS: f32 = 0.95;
const COUNT_SECS: f32 = 0.9;
const RETARGET_SECS: f32 = 0.55;
const FLARE_SECS: f32 = 1.4;

#[derive(Debug)]
pub struct Motion {
    pub level: MotionLevel,
    /// Main window focused and visible.
    pub focused: bool,
    epoch: Instant,
    frame_now: Cell<Option<Instant>>,
    frame_page_elapsed: Cell<f32>,
    frame_overlay_elapsed: Cell<f32>,
    frame_toast_elapsed: Cell<f32>,
    frame_sample_phase: Cell<f32>,
    frame_seconds: Cell<f32>,
    frame_flare_level: Cell<f32>,
    page_since: Instant,
    overlay_since: Instant,
    toast_since: Instant,
    flare_since: Cell<Option<Instant>>,
    sample_since: Instant,
    sample_secs: f32,
    page_settled: Cell<bool>,
    overlay_settled: Cell<bool>,
    toast_settled: Cell<bool>,
    /// Fixed-slot storage for the 11 standard telemetry metrics (zero HashMap / SipHash overhead).
    slots: [Option<Tween>; KNOWN_SLOTS],
    /// Fallback storage for any custom/ad-hoc tween keys (empty in production).
    extra_tweens: Vec<(&'static str, Tween)>,
    /// Navigation slots (sidebar row index) the last page change came from and went to,
    /// for gliding indicators. Tabs use their sidebar order; settings sections use 100+n.
    pub nav_from: u16,
    pub nav_to: u16,
}

impl Motion {
    pub fn new(pref: MotionPref) -> Self {
        let now = Instant::now();
        Self {
            level: MotionLevel::resolve(pref),
            focused: true,
            epoch: now,
            frame_now: Cell::new(None),
            frame_page_elapsed: Cell::new(0.0),
            frame_overlay_elapsed: Cell::new(0.0),
            frame_toast_elapsed: Cell::new(0.0),
            frame_sample_phase: Cell::new(0.0),
            frame_seconds: Cell::new(0.0),
            frame_flare_level: Cell::new(0.0),
            page_since: now,
            overlay_since: now,
            toast_since: now,
            flare_since: Cell::new(None),
            sample_since: now,
            sample_secs: 2.0,
            page_settled: Cell::new(false),
            overlay_settled: Cell::new(false),
            toast_settled: Cell::new(false),
            slots: std::array::from_fn(|_| None),
            extra_tweens: Vec::new(),
            nav_from: 0,
            nav_to: 0,
        }
    }

    pub fn set_pref(&mut self, pref: MotionPref) {
        self.level = MotionLevel::resolve(pref);
        self.page_settled.set(false);
        self.overlay_settled.set(false);
        self.toast_settled.set(false);
    }

    /// Snapshots a single frame timestamp so all motion queries during one `view()` / tick
    /// share a coherent clock without calling `Instant::now()` repeatedly.
    #[inline]
    pub fn stamp(&mut self, now: Instant) {
        self.stamp_ref(now);
    }

    /// Immutable-receiver variant of [`Motion::stamp`] so `&self` callers (such as Iced's
    /// `view(&self)`) can snapshot a coherent frame clock once per render pass and precompute
    /// elapsed durations so dozens of per-widget motion queries avoid repeated `Instant` math.
    #[inline]
    pub fn stamp_ref(&self, now: Instant) {
        self.frame_now.set(Some(now));
        let s = self.scale();
        if !self.page_settled.get() {
            let pe = now.saturating_duration_since(self.page_since).as_secs_f32();
            self.frame_page_elapsed.set(pe);
            if s == 0.0 || pe >= self.page_full_end_secs(true) {
                self.page_settled.set(true);
            }
        }
        if !self.overlay_settled.get() {
            let oe = now.saturating_duration_since(self.overlay_since).as_secs_f32();
            self.frame_overlay_elapsed.set(oe);
            if s == 0.0 || oe >= OVERLAY_SECS * s {
                self.overlay_settled.set(true);
            }
        }
        if !self.toast_settled.get() {
            let te = now.saturating_duration_since(self.toast_since).as_secs_f32();
            self.frame_toast_elapsed.set(te);
            if s == 0.0 || te >= OVERLAY_SECS * s {
                self.toast_settled.set(true);
            }
        }
        let flare = if let Some(t0) = self.flare_since.get() {
            if self.level == MotionLevel::Off {
                0.0
            } else {
                let p = now.saturating_duration_since(t0).as_secs_f32() / FLARE_SECS;
                if p >= 1.0 {
                    self.flare_since.set(None);
                    0.0
                } else {
                    let u = 1.0 - p;
                    u * u
                }
            }
        } else {
            0.0
        };
        self.frame_flare_level.set(flare);
        let sp = if self.level == MotionLevel::Off {
            1.0
        } else {
            (now.saturating_duration_since(self.sample_since).as_secs_f32()
                / self.sample_secs.max(0.5))
            .clamp(0.0, 1.0)
        };
        self.frame_sample_phase.set(sp);
        self.frame_seconds
            .set(now.saturating_duration_since(self.epoch).as_secs_f32());
    }

    /// Clears any stamped frame timestamp so getters read `Instant::now()` directly again.
    #[inline]
    pub fn clear_stamp(&mut self) {
        self.frame_now.set(None);
    }

    #[inline]
    fn now(&self) -> Instant {
        self.frame_now.get().unwrap_or_else(Instant::now)
    }

    #[inline]
    fn advance_stamp(&self, now: Instant) {
        if let Some(f) = self.frame_now.get()
            && now > f
        {
            self.stamp_ref(now);
        }
    }

    #[inline]
    fn page_elapsed(&self) -> f32 {
        if self.frame_now.get().is_some() {
            self.frame_page_elapsed.get()
        } else {
            Instant::now()
                .saturating_duration_since(self.page_since)
                .as_secs_f32()
        }
    }

    #[inline]
    fn scale(&self) -> f32 {
        match self.level {
            MotionLevel::Full => 1.0,
            MotionLevel::Reduced => 0.45,
            MotionLevel::Off => 0.0,
        }
    }

    #[inline]
    fn page_full_end_secs(&self, has_charts: bool) -> f32 {
        let s = self.scale();
        let stagger_end = (12.0 * 0.045 + PAGE_SECS * 1.2) * s;
        if has_charts {
            // `reveal(index)` starts at `0.12 + index.min(12) * 0.05` and runs `REVEAL_SECS * s`.
            (0.72 + REVEAL_SECS * s).max(stagger_end)
        } else {
            stagger_end
        }
    }

    #[inline]
    fn get_tween(&self, key: &str) -> Option<&Tween> {
        if let Some(idx) = known_slot(key) {
            return self.slots[idx].as_ref();
        }
        self.extra_tweens
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, tw)| tw)
    }

    // ---- events -----------------------------------------------------------------------

    /// A new page was opened: replay its entrance, chart reveals and count-ups.
    pub fn page_changed(&mut self, now: Instant) {
        self.page_since = now;
        self.page_settled.set(false);
        self.frame_page_elapsed.set(0.0);
        self.advance_stamp(now);
        if self.level == MotionLevel::Full {
            for tw in self.slots.iter_mut().flatten() {
                let to = tw.to;
                *tw = Tween::new(0.0, to, now, COUNT_SECS);
            }
            for (_, tw) in &mut self.extra_tweens {
                let to = tw.to;
                *tw = Tween::new(0.0, to, now, COUNT_SECS);
            }
        }
    }

    /// Records where navigation went (see `nav_from` / `nav_to`) and replays the page entrance.
    pub fn navigated(&mut self, from: u16, to: u16, now: Instant) {
        self.nav_from = from;
        self.nav_to = to;
        self.page_changed(now);
    }

    /// Eased 0 → 1 progress of the navigation glide from `nav_from` to `nav_to`, with a
    /// gentle overshoot on Full motion.
    pub fn nav_glide(&self) -> f32 {
        let s = self.scale();
        if s == 0.0 || self.page_settled.get() {
            return 1.0;
        }
        let p = (self.page_elapsed() / (PAGE_SECS * s)).clamp(0.0, 1.0);
        if self.level == MotionLevel::Full {
            ease_out_back(p)
        } else {
            ease_out(p)
        }
    }

    /// A floating layer (palette, profile menu, shortcuts, toast) appeared.
    pub fn overlay_opened(&mut self, now: Instant) {
        self.overlay_since = now;
        self.overlay_settled.set(false);
        self.frame_overlay_elapsed.set(0.0);
        self.advance_stamp(now);
    }

    /// A toast appeared (its own clock, so it never restarts an open sheet's entrance).
    pub fn toast_opened(&mut self, now: Instant) {
        self.toast_since = now;
        self.toast_settled.set(false);
        self.frame_toast_elapsed.set(0.0);
        self.advance_stamp(now);
    }

    /// The window (re)opened: replay the page entrance without a stale navigation glide.
    pub fn window_opened(&mut self, now: Instant) {
        self.nav_from = self.nav_to;
        self.page_changed(now);
    }

    /// The lighting changed (profile, effect or colour): flare the backdrop and accents.
    pub fn flare(&mut self, now: Instant) {
        if self.level != MotionLevel::Off {
            self.flare_since.set(Some(now));
            self.frame_flare_level.set(1.0);
        }
        self.advance_stamp(now);
    }

    /// A new telemetry sample arrived (drives live-graph glides).
    pub fn sample_arrived(&mut self, now: Instant) {
        let gap = now.saturating_duration_since(self.sample_since).as_secs_f32();
        if (0.5..6.0).contains(&gap) {
            self.sample_secs = self.sample_secs * 0.7 + gap * 0.3;
        }
        self.sample_since = now;
        self.frame_sample_phase.set(0.0);
        self.advance_stamp(now);
    }

    /// Feeds the latest raw value for `key`; the displayed value glides to it.
    /// Applies a display-significance deadband for known telemetry keys in a single lookup so
    /// sub-digit float jitter never triggers continuous 60 FPS redraw storms.
    #[inline]
    pub fn track(&mut self, key: &'static str, value: f32, now: Instant) {
        if !value.is_finite() {
            return;
        }
        if let Some(idx) = known_slot(key) {
            if let Some(tw) = &self.slots[idx] {
                let eps = if idx == 9 {
                    (tw.to.abs() * 0.01).max(1024.0)
                } else {
                    0.25
                };
                if (tw.to - value).abs() < eps {
                    return;
                }
            }
            self.advance_stamp(now);
            match &mut self.slots[idx] {
                Some(tw) => {
                    let current = tw.value_at(now);
                    *tw = Tween::new(current, value, now, RETARGET_SECS);
                }
                slot @ None => {
                    let initial_from = if self.level == MotionLevel::Full {
                        0.0
                    } else {
                        value
                    };
                    *slot = Some(Tween::new(initial_from, value, now, COUNT_SECS));
                }
            }
            return;
        }
        self.advance_stamp(now);
        self.track_extra_with_epsilon(key, value, 0.01, now);
    }

    #[inline]
    fn track_extra_with_epsilon(
        &mut self,
        key: &'static str,
        value: f32,
        eps: f32,
        now: Instant,
    ) {
        if let Some((_, tw)) = self.extra_tweens.iter_mut().find(|(k, _)| *k == key) {
            if (tw.to - value).abs() < eps {
                return;
            }
            let current = tw.value_at(now);
            *tw = Tween::new(current, value, now, RETARGET_SECS);
        } else {
            let initial_from = if self.level == MotionLevel::Full {
                0.0
            } else {
                value
            };
            self.extra_tweens
                .push((key, Tween::new(initial_from, value, now, COUNT_SECS)));
        }
    }

    /// Sets `key` to `value` at once, with no glide. Used for readouts that are not on screen or
    /// while the window is unfocused, so they never show a stale number and never start a tween.
    pub fn snap(&mut self, key: &'static str, value: f32, now: Instant) {
        if !value.is_finite() {
            return;
        }
        self.advance_stamp(now);
        let settled = Tween::new(value, value, now, 0.0);
        if let Some(idx) = known_slot(key) {
            self.slots[idx] = Some(settled);
        } else if let Some((_, tw)) = self.extra_tweens.iter_mut().find(|(k, _)| *k == key) {
            *tw = settled;
        } else {
            self.extra_tweens.push((key, settled));
        }
    }

    /// Glides `key` to `value` when `animate` is set (see [`Self::track_with_epsilon`]),
    /// otherwise snaps it (see [`Self::snap`]).
    #[inline]
    pub fn feed(&mut self, key: &'static str, value: f32, epsilon: f32, animate: bool, now: Instant) {
        if animate {
            self.track_with_epsilon(key, value, epsilon, now);
        } else {
            self.snap(key, value, now);
        }
    }

    /// Feeds the latest raw value for `key` with an explicit change threshold `epsilon`.
    /// Updates smaller than `epsilon` do not restart the tween.
    #[inline]
    pub fn track_with_epsilon(&mut self, key: &'static str, value: f32, epsilon: f32, now: Instant) {
        if !value.is_finite() {
            return;
        }
        let eps = epsilon.max(f32::EPSILON);
        if let Some(idx) = known_slot(key) {
            if let Some(tw) = &self.slots[idx]
                && (tw.to - value).abs() < eps
            {
                return;
            }
            self.advance_stamp(now);
            match &mut self.slots[idx] {
                Some(tw) => {
                    let current = tw.value_at(now);
                    *tw = Tween::new(current, value, now, RETARGET_SECS);
                }
                slot @ None => {
                    let initial_from = if self.level == MotionLevel::Full {
                        0.0
                    } else {
                        value
                    };
                    *slot = Some(Tween::new(initial_from, value, now, COUNT_SECS));
                }
            }
            return;
        }
        self.advance_stamp(now);
        self.track_extra_with_epsilon(key, value, eps, now);
    }

    // ---- reads (pure) -----------------------------------------------------------------

    /// Displayed value for `key` (falls back to `raw` when untracked or motion is off).
    pub fn value(&self, key: &str, raw: f32) -> f32 {
        if self.level == MotionLevel::Off {
            return raw;
        }
        match self.get_tween(key) {
            Some(tw) if tw.done.get() => tw.to,
            Some(tw) => tw.value_at(self.now()),
            None => raw,
        }
    }

    /// Page entrance progress, eased (0 → 1).
    #[inline]
    pub fn page(&self) -> f32 {
        ease_out(self.page_time())
    }

    pub(crate) fn page_time(&self) -> f32 {
        let s = self.scale();
        if s == 0.0 || self.page_settled.get() {
            return 1.0;
        }
        (self.page_elapsed() / (PAGE_SECS * s)).clamp(0.0, 1.0)
    }

    /// Staggered entrance for the `index`-th item on the page (tiles, rows), eased.
    #[inline]
    pub fn stagger(&self, index: usize) -> f32 {
        let s = self.scale();
        if s == 0.0 || self.page_settled.get() {
            return 1.0;
        }
        let elapsed = self.page_elapsed();
        let delay = (index.min(12) as f32) * 0.045 * s;
        if elapsed <= delay {
            return 0.0;
        }
        ease_out(((elapsed - delay) / (PAGE_SECS * 1.2 * s)).min(1.0))
    }

    /// Chart draw-in progress for the `index`-th chart on the page (0 → 1).
    #[inline]
    pub fn reveal(&self, index: usize) -> f32 {
        let s = self.scale();
        if s == 0.0 || self.page_settled.get() {
            return 1.0;
        }
        let elapsed = self.page_elapsed();
        let delay = 0.12 + (index.min(12) as f32) * 0.05;
        if elapsed <= delay {
            return 0.0;
        }
        ease_in_out(((elapsed - delay) / (REVEAL_SECS * s)).min(1.0))
    }

    /// Overlay entrance progress, eased (0 → 1).
    #[inline]
    pub fn overlay(&self) -> f32 {
        let s = self.scale();
        if s == 0.0 || self.overlay_settled.get() {
            return 1.0;
        }
        let elapsed = if self.frame_now.get().is_some() {
            self.frame_overlay_elapsed.get()
        } else {
            Instant::now()
                .saturating_duration_since(self.overlay_since)
                .as_secs_f32()
        };
        let p = (elapsed / (OVERLAY_SECS * s)).clamp(0.0, 1.0);
        if p >= 1.0 {
            self.overlay_settled.set(true);
            return 1.0;
        }
        ease_out(p)
    }

    /// Toast entrance progress, eased (0 → 1).
    #[inline]
    pub fn toast(&self) -> f32 {
        let s = self.scale();
        if s == 0.0 || self.toast_settled.get() {
            return 1.0;
        }
        let elapsed = if self.frame_now.get().is_some() {
            self.frame_toast_elapsed.get()
        } else {
            Instant::now()
                .saturating_duration_since(self.toast_since)
                .as_secs_f32()
        };
        let p = (elapsed / (OVERLAY_SECS * s)).clamp(0.0, 1.0);
        if p >= 1.0 {
            self.toast_settled.set(true);
            return 1.0;
        }
        ease_out(p)
    }

    #[inline]
    fn flare_level_at(&self, now: Instant) -> f32 {
        match self.flare_since.get() {
            Some(t0) if self.level != MotionLevel::Off => {
                let p = now.saturating_duration_since(t0).as_secs_f32() / FLARE_SECS;
                if p >= 1.0 {
                    self.flare_since.set(None);
                    0.0
                } else {
                    let u = 1.0 - p;
                    u * u
                }
            }
            _ => 0.0,
        }
    }

    /// Flare intensity (1 at the moment of change → 0).
    #[inline]
    pub fn flare_level(&self) -> f32 {
        if self.level == MotionLevel::Off || self.flare_since.get().is_none() {
            return 0.0;
        }
        if self.frame_now.get().is_some() {
            return self.frame_flare_level.get();
        }
        self.flare_level_at(Instant::now())
    }

    /// Phase between telemetry samples (0 right after a sample → 1 at the next one).
    #[inline]
    pub fn sample_phase(&self) -> f32 {
        if self.level == MotionLevel::Off {
            return 1.0;
        }
        if self.frame_now.get().is_some() {
            return self.frame_sample_phase.get();
        }
        (Instant::now()
            .saturating_duration_since(self.sample_since)
            .as_secs_f32()
            / self.sample_secs.max(0.5))
        .clamp(0.0, 1.0)
    }

    /// Seconds on the ambient clock (frozen when ambient motion is not allowed).
    #[inline]
    pub fn seconds(&self) -> f32 {
        if self.frame_now.get().is_some() {
            return self.frame_seconds.get();
        }
        Instant::now()
            .saturating_duration_since(self.epoch)
            .as_secs_f32()
    }

    /// Continuous ambient motion (living backdrop, live-graph glides) is allowed.
    pub fn ambient(&self) -> bool {
        self.level == MotionLevel::Full && self.focused
    }

    /// Something transient relevant to the current view is still moving.
    /// - `tracks_visible`: whether tracked telemetry readouts/gauges are visible on this view.
    /// - `has_charts`: whether staggered chart reveals are visible on this view.
    pub fn busy_for(&self, tracks_visible: bool, has_charts: bool) -> bool {
        if self.level == MotionLevel::Off || !self.focused {
            return false;
        }
        let s = self.scale();
        let need_now = !self.page_settled.get()
            || !self.overlay_settled.get()
            || !self.toast_settled.get()
            || self.flare_since.get().is_some()
            || (tracks_visible
                && (self.slots.iter().flatten().any(|tw| !tw.done.get())
                    || self.extra_tweens.iter().any(|(_, tw)| !tw.done.get())));
        if !need_now {
            return false;
        }
        let now = self.now();

        if !self.page_settled.get() {
            let page_elapsed = now.saturating_duration_since(self.page_since).as_secs_f32();
            if page_elapsed >= self.page_full_end_secs(true) {
                self.page_settled.set(true);
            } else if page_elapsed < self.page_full_end_secs(has_charts) {
                return true;
            }
        }
        if !self.overlay_settled.get() {
            let ov_elapsed = now.saturating_duration_since(self.overlay_since).as_secs_f32();
            if ov_elapsed >= OVERLAY_SECS * s + 0.02 {
                self.overlay_settled.set(true);
            } else {
                return true;
            }
        }
        if !self.toast_settled.get() {
            let toast_elapsed = now.saturating_duration_since(self.toast_since).as_secs_f32();
            if toast_elapsed >= OVERLAY_SECS * s + 0.02 {
                self.toast_settled.set(true);
            } else {
                return true;
            }
        }
        if self.flare_since.get().is_some() && self.flare_level_at(now) > 0.0 {
            return true;
        }
        if tracks_visible {
            if self
                .slots
                .iter()
                .flatten()
                .any(|tw| !tw.is_done_at(now))
            {
                return true;
            }
            if self
                .extra_tweens
                .iter()
                .any(|(_, tw)| !tw.is_done_at(now))
            {
                return true;
            }
        }
        false
    }

    /// Something transient is still moving.
    pub fn busy(&self) -> bool {
        self.busy_for(true, true)
    }

    /// The app should be ticking frames now (transients, or ambient motion on a page that
    /// shows it).
    #[inline]
    pub fn wants_frames(&self, ambient_visible: bool) -> bool {
        (ambient_visible && self.ambient()) || self.busy()
    }

    /// Recommended frame interval (in milliseconds) honoring `ui_fps_cap`:
    /// - Transient animations (`busy_for`): `cap_ms` (16/33/66 ms)
    /// - Live gliding charts (`has_charts` + ambient): `cap_ms.max(33)` (≤30 FPS)
    /// - Ultra-slow Aurora sky drift alone (`aurora_sky_live` + ambient): `cap_ms.max(90)` (~11 FPS)
    /// - Otherwise `None` (0 idle wakeups).
    pub fn recommended_tick_ms(
        &self,
        tracks_visible: bool,
        has_charts: bool,
        aurora_sky_live: bool,
        ui_fps_cap: u32,
    ) -> Option<u64> {
        if self.level == MotionLevel::Off || !self.focused {
            return None;
        }
        let cap_ms = match ui_fps_cap {
            1..=15 => 66,
            16..=30 => 33,
            _ => 16,
        };
        if self.busy_for(tracks_visible, has_charts) {
            return Some(cap_ms);
        }
        if !self.ambient() {
            return None;
        }
        if has_charts {
            return Some(cap_ms.max(33));
        }
        if aurora_sky_live {
            return Some(cap_ms.max(90));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn easing_hits_endpoints() {
        for f in [ease_out, ease_in_out, ease_out_back] {
            assert!(f(0.0).abs() < 1e-5);
            assert!((f(1.0) - 1.0).abs() < 1e-5);
        }
        assert!(ease_out_back(0.8) > 1.0, "overshoots before settling");
    }

    #[test]
    fn off_level_is_instant() {
        let mut m = Motion::new(MotionPref::Off);
        let now = Instant::now();
        m.track("cpu", 50.0, now);
        m.page_changed(now);
        assert_eq!(m.value("cpu", 50.0), 50.0);
        assert_eq!(m.page(), 1.0);
        assert_eq!(m.reveal(3), 1.0);
        assert!(!m.busy());
    }

    #[test]
    fn full_level_counts_up_then_settles() {
        let mut m = Motion::new(MotionPref::Full);
        let t0 = Instant::now() - Duration::from_secs(5);
        m.track("cpu", 50.0, t0);
        // Long after the tween, the displayed value has landed.
        assert!((m.value("cpu", 50.0) - 50.0).abs() < 1e-3);
        m.track("cpu", 70.0, Instant::now());
        let v = m.value("cpu", 70.0);
        assert!((50.0..=70.0).contains(&v));
    }

    #[test]
    fn snapped_readouts_show_the_new_value_without_a_tween() {
        let mut m = Motion::new(MotionPref::Full);
        let now = Instant::now();
        m.track_with_epsilon("cpu_temp", 50.0, 0.4, now);
        m.track_with_epsilon("custom", 1.0, 0.01, now);
        // A readout fed while hidden or unfocused lands at once and keeps nothing busy.
        m.feed("cpu_temp", 63.0, 0.4, false, now);
        m.feed("custom", 9.0, 0.01, false, now);
        m.feed("never_tracked", 4.0, 0.01, false, now);
        assert_eq!(m.value("cpu_temp", 0.0), 63.0);
        assert_eq!(m.value("custom", 0.0), 9.0);
        assert_eq!(m.value("never_tracked", 0.0), 4.0);
        assert!(m.slots.iter().flatten().all(|tw| tw.done.get()));
        assert!(m.extra_tweens.iter().all(|(_, tw)| tw.done.get()));
        // Gliding again starts from the snapped value, not the stale one.
        m.feed("cpu_temp", 70.0, 0.4, true, now);
        let v = m.value("cpu_temp", 70.0);
        assert!((63.0..=70.0).contains(&v), "glide starts at the snapped value: {v}");
    }

    #[test]
    fn unfocused_window_does_not_animate() {
        let mut m = Motion::new(MotionPref::Full);
        m.focused = false;
        m.page_changed(Instant::now());
        assert!(!m.busy());
        assert!(!m.wants_frames(true));
        assert_eq!(m.recommended_tick_ms(true, true, true, 60), None);
    }

    #[test]
    fn jitter_within_deadband_does_not_retrigger_busy_and_recommended_tick_scales() {
        let mut m = Motion::new(MotionPref::Full);
        let t0 = Instant::now();
        m.page_changed(t0);
        m.track("cpu_load", 36.0, t0);
        // After entrance & tween settle
        let t1 = t0 + Duration::from_secs(3);
        m.stamp(t1);
        assert!(!m.busy_for(true, true));
        // Sub-display jitter (±0.05) should not restart the tween
        m.track("cpu_load", 36.05, t1);
        assert!(!m.busy_for(true, true));
        // Aurora-only ambient drift gets ~90ms interval, honoring Eco cap
        assert_eq!(m.recommended_tick_ms(false, false, true, 60), Some(90));
        assert_eq!(m.recommended_tick_ms(false, true, true, 60), Some(33));
        assert_eq!(m.recommended_tick_ms(false, true, true, 15), Some(66));
        assert_eq!(m.recommended_tick_ms(false, false, false, 60), None);
        // Real jump starts tween; hidden tabs (`tracks_visible = false`) stay idle!
        m.track("cpu_load", 48.0, t1);
        assert!(m.busy_for(true, false));
        assert!(!m.busy_for(false, false));
        assert_eq!(m.recommended_tick_ms(false, false, false, 60), None);
    }
}
