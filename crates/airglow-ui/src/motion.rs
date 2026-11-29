//! Motion engine: one clock for page transitions, overlay entrances, value tweens (count-ups,
//! gauge sweeps), chart reveals, live-graph glides, the accent flare and Aurora's living
//! backdrop.
//!
//! Views stay pure: every visual quantity is a function of the recorded events and
//! `Instant::now()`. `update()` only records events (`page_changed`, `overlay_opened`, `flare`,
//! `track`), and the app subscribes to frame ticks only while `wants_frames()` says something
//! is moving. Nothing animates while the window is hidden or unfocused, and the level follows
//! the user's Motion setting (`Full`, `Reduced`, `Off`, or Windows' "Animation effects").

use std::collections::HashMap;
use std::time::{Duration, Instant};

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
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Cubic ease-in-out.
pub fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Ease-out with a small overshoot (playful settle for gauges and toggles).
pub fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.25;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

#[derive(Debug, Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: Instant,
    dur: f32,
}

impl Tween {
    fn value(&self, now: Instant) -> f32 {
        let t = now.duration_since(self.start).as_secs_f32() / self.dur.max(0.001);
        self.from + (self.to - self.from) * ease_out(t)
    }

    fn done(&self, now: Instant) -> bool {
        now.duration_since(self.start).as_secs_f32() >= self.dur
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
    page_since: Instant,
    overlay_since: Instant,
    toast_since: Instant,
    flare_since: Option<Instant>,
    sample_since: Instant,
    sample_secs: f32,
    tweens: HashMap<&'static str, Tween>,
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
            page_since: now,
            overlay_since: now,
            toast_since: now,
            flare_since: None,
            sample_since: now,
            sample_secs: 2.0,
            tweens: HashMap::new(),
            nav_from: 0,
            nav_to: 0,
        }
    }

    pub fn set_pref(&mut self, pref: MotionPref) {
        self.level = MotionLevel::resolve(pref);
    }

    fn scale(&self) -> f32 {
        match self.level {
            MotionLevel::Full => 1.0,
            MotionLevel::Reduced => 0.45,
            MotionLevel::Off => 0.0,
        }
    }

    fn progress(&self, since: Instant, secs: f32, now: Instant) -> f32 {
        let s = self.scale();
        if s == 0.0 {
            return 1.0;
        }
        (now.duration_since(since).as_secs_f32() / (secs * s)).clamp(0.0, 1.0)
    }

    // ---- events -----------------------------------------------------------------------

    /// A new page was opened: replay its entrance, chart reveals and count-ups.
    pub fn page_changed(&mut self, now: Instant) {
        self.page_since = now;
        if self.level == MotionLevel::Full {
            for tw in self.tweens.values_mut() {
                let to = tw.to;
                *tw = Tween {
                    from: 0.0,
                    to,
                    start: now,
                    dur: COUNT_SECS,
                };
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
        let p = self.progress(self.page_since, PAGE_SECS, Instant::now());
        if self.level == MotionLevel::Full {
            ease_out_back(p)
        } else {
            ease_out(p)
        }
    }

    /// A floating layer (palette, profile menu, shortcuts, toast) appeared.
    pub fn overlay_opened(&mut self, now: Instant) {
        self.overlay_since = now;
    }

    /// A toast appeared (its own clock, so it never restarts an open sheet's entrance).
    pub fn toast_opened(&mut self, now: Instant) {
        self.toast_since = now;
    }

    /// The window (re)opened: replay the page entrance without a stale navigation glide.
    pub fn window_opened(&mut self, now: Instant) {
        self.nav_from = self.nav_to;
        self.page_changed(now);
    }

    /// The lighting changed (profile, effect or colour): flare the backdrop and accents.
    pub fn flare(&mut self, now: Instant) {
        if self.level != MotionLevel::Off {
            self.flare_since = Some(now);
        }
    }

    /// A new telemetry sample arrived (drives live-graph glides).
    pub fn sample_arrived(&mut self, now: Instant) {
        let gap = now.duration_since(self.sample_since).as_secs_f32();
        if (0.5..6.0).contains(&gap) {
            self.sample_secs = self.sample_secs * 0.7 + gap * 0.3;
        }
        self.sample_since = now;
    }

    /// Feeds the latest raw value for `key`; the displayed value glides to it.
    pub fn track(&mut self, key: &'static str, value: f32, now: Instant) {
        if !value.is_finite() {
            return;
        }
        match self.tweens.get_mut(key) {
            Some(tw) => {
                if (tw.to - value).abs() < f32::EPSILON {
                    return;
                }
                let current = tw.value(now);
                *tw = Tween {
                    from: current,
                    to: value,
                    start: now,
                    dur: RETARGET_SECS,
                };
            }
            None => {
                self.tweens.insert(
                    key,
                    Tween {
                        from: if self.level == MotionLevel::Full { 0.0 } else { value },
                        to: value,
                        start: now,
                        dur: COUNT_SECS,
                    },
                );
            }
        }
    }

    // ---- reads (pure) -----------------------------------------------------------------

    /// Displayed value for `key` (falls back to `raw` when untracked or motion is off).
    pub fn value(&self, key: &str, raw: f32) -> f32 {
        if self.level == MotionLevel::Off {
            return raw;
        }
        match self.tweens.get(key) {
            Some(tw) => tw.value(Instant::now()),
            None => raw,
        }
    }

    /// Page entrance progress, eased (0 → 1).
    pub fn page(&self) -> f32 {
        ease_out(self.progress(self.page_since, PAGE_SECS, Instant::now()))
    }

    /// Staggered entrance for the `index`-th item on the page (tiles, rows), eased.
    pub fn stagger(&self, index: usize) -> f32 {
        let s = self.scale();
        if s == 0.0 {
            return 1.0;
        }
        let delay = Duration::from_secs_f32((index.min(12) as f32) * 0.045 * s);
        let start = self.page_since + delay;
        let now = Instant::now();
        if now < start {
            return 0.0;
        }
        ease_out(self.progress(start, PAGE_SECS * 1.2, now))
    }

    /// Chart draw-in progress for the `index`-th chart on the page (0 → 1).
    pub fn reveal(&self, index: usize) -> f32 {
        let s = self.scale();
        if s == 0.0 {
            return 1.0;
        }
        let start = self.page_since + Duration::from_secs_f32(0.12 + (index.min(12) as f32) * 0.05);
        let now = Instant::now();
        if now < start {
            return 0.0;
        }
        ease_in_out(self.progress(start, REVEAL_SECS, now))
    }

    /// Overlay entrance progress, eased (0 → 1).
    pub fn overlay(&self) -> f32 {
        ease_out(self.progress(self.overlay_since, OVERLAY_SECS, Instant::now()))
    }

    /// Toast entrance progress, eased (0 → 1).
    pub fn toast(&self) -> f32 {
        ease_out(self.progress(self.toast_since, OVERLAY_SECS, Instant::now()))
    }

    /// Flare intensity (1 at the moment of change → 0).
    pub fn flare_level(&self) -> f32 {
        match self.flare_since {
            Some(t0) if self.level != MotionLevel::Off => {
                let p = Instant::now().duration_since(t0).as_secs_f32() / FLARE_SECS;
                if p >= 1.0 { 0.0 } else { (1.0 - p).powi(2) }
            }
            _ => 0.0,
        }
    }

    /// Phase between telemetry samples (0 right after a sample → 1 at the next one).
    pub fn sample_phase(&self) -> f32 {
        if self.level == MotionLevel::Off {
            return 1.0;
        }
        (Instant::now().duration_since(self.sample_since).as_secs_f32() / self.sample_secs.max(0.5))
            .clamp(0.0, 1.0)
    }

    /// Seconds on the ambient clock (frozen when ambient motion is not allowed).
    pub fn seconds(&self) -> f32 {
        Instant::now().duration_since(self.epoch).as_secs_f32()
    }

    /// Continuous ambient motion (living backdrop, live-graph glides) is allowed.
    pub fn ambient(&self) -> bool {
        self.level == MotionLevel::Full && self.focused
    }

    /// Something transient is still moving.
    pub fn busy(&self) -> bool {
        if self.level == MotionLevel::Off || !self.focused {
            return false;
        }
        let now = Instant::now();
        let s = self.scale();
        let page_end = self.page_since + Duration::from_secs_f32((REVEAL_SECS + 0.8) * s);
        let overlay_end = self.overlay_since + Duration::from_secs_f32(OVERLAY_SECS * s + 0.05);
        let toast_end = self.toast_since + Duration::from_secs_f32(OVERLAY_SECS * s + 0.35);
        now < page_end
            || now < overlay_end
            || now < toast_end
            || self.flare_level() > 0.0
            || self.tweens.values().any(|tw| !tw.done(now))
    }

    /// The app should be ticking frames now (transients, or ambient motion on a page that
    /// shows it).
    pub fn wants_frames(&self, ambient_visible: bool) -> bool {
        self.busy() || (ambient_visible && self.ambient())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn unfocused_window_does_not_animate() {
        let mut m = Motion::new(MotionPref::Full);
        m.focused = false;
        m.page_changed(Instant::now());
        assert!(!m.busy());
        assert!(!m.wants_frames(true));
    }
}
