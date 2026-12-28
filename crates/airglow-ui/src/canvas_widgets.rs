//! GPU-rendered instrument widgets, Living-Light animated graphs with interactive hover probes
//! and smart `canvas::Cache` separation, all 16 live-animated effect artworks, header glow strip,
//! and cached 13-design miniature UI previews honoring `accent_override`.

use std::cell::{Cell, RefCell};
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};

use airglow_core::config::{CurvePoint, DesignId, DesignPalette, SAFETY_TEMP, TempUnit};

/// Fast non-cryptographic 64-bit FNV-1a hasher for per-frame canvas cache keys (~6× faster than SipHash).
struct Fnv1aHasher(u64);

impl Fnv1aHasher {
    #[inline]
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
}

impl Default for Fnv1aHasher {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl Hasher for Fnv1aHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

type DefaultHasher = Fnv1aHasher;
use airglow_core::effects::EffectId;
use iced::mouse;
use iced::widget::canvas::{
    self, Action, Event, Fill, Frame, Geometry, Gradient, LineCap, LineDash, LineJoin, Path,
    Stroke, gradient, path::Arc,
};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme};

use crate::theme::{glass_fill, glass_shade, rgb, rgba};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PaletteVisualsKey {
    ground: u32,
    panel: u32,
    well: u32,
    line: u32,
    ink: u32,
    ink_2: u32,
    ink_3: u32,
    brass: u32,
    brass_hi: u32,
    warm: u32,
    ok: u32,
    is_light: bool,
    square_corners: bool,
    radius_bits: u32,
}

impl PaletteVisualsKey {
    #[inline]
    fn from_palette(p: DesignPalette) -> Self {
        Self {
            ground: p.ground,
            panel: p.panel,
            well: p.well,
            line: p.line,
            ink: p.ink,
            ink_2: p.ink_2,
            ink_3: p.ink_3,
            brass: p.brass,
            brass_hi: p.brass_hi,
            warm: p.warm,
            ok: p.ok,
            is_light: p.is_light,
            square_corners: p.square_corners,
            radius_bits: p.radius_panel.to_bits(),
        }
    }
}

#[allow(dead_code)]
#[derive(Default)]
pub struct CachedLayerState {
    cache: canvas::Cache,
    key: Cell<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BrandMarkKey {
    w_half: i32,
    h_half: i32,
    palette: PaletteVisualsKey,
    accent_override: Option<[u8; 3]>,
}

#[derive(Default)]
pub struct BrandMarkState {
    cache: canvas::Cache,
    key: Cell<Option<BrandMarkKey>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeaderGlowBaseKey {
    w_half: i32,
    h_half: i32,
    palette: PaletteVisualsKey,
    accent_override: Option<[u8; 3]>,
    lights_on: bool,
    ambient_q: [u8; 3],
    animated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeaderGlowShimmerKey {
    w_half: i32,
    h_half: i32,
    phase_q: i32,
}

#[derive(Default)]
pub struct HeaderGlowState {
    base_cache: canvas::Cache,
    base_key: Cell<Option<HeaderGlowBaseKey>>,
    shimmer_cache: canvas::Cache,
    shimmer_key: Cell<Option<HeaderGlowShimmerKey>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RingStaticKey {
    face: GaugeFace,
    w_half: i32,
    h_half: i32,
    accent: u32,
    show_halo: bool,
    accent_override: Option<[u8; 3]>,
    palette: PaletteVisualsKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RingArcKey {
    static_key: RingStaticKey,
    arc_half_pct: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RingTextKey {
    w_half: i32,
    h_half: i32,
    val_int: u8,
    accent: u32,
    accent_override: Option<[u8; 3]>,
    palette: PaletteVisualsKey,
}

#[derive(Default)]
pub struct RingGaugeState {
    static_cache: canvas::Cache,
    static_key: Cell<Option<RingStaticKey>>,
    arc_cache: canvas::Cache,
    arc_key: Cell<Option<RingArcKey>>,
    text_cache: canvas::Cache,
    text_key: Cell<Option<RingTextKey>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SegmentedBarKey {
    w_half: i32,
    h_half: i32,
    lit: usize,
    segments: usize,
    accent: u32,
    accent_override: Option<[u8; 3]>,
    palette: PaletteVisualsKey,
}

#[derive(Default)]
pub struct SegmentedBarState {
    cache: canvas::Cache,
    key: Cell<Option<SegmentedBarKey>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BarMeterKey {
    w_half: i32,
    h_half: i32,
    frac_q: i32,
    accent: u32,
    accent_override: Option<[u8; 3]>,
    show_halo: bool,
    shimmer_q: i32,
    palette: PaletteVisualsKey,
}

#[derive(Default)]
pub struct BarMeterState {
    cache: canvas::Cache,
    key: Cell<Option<BarMeterKey>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EffectThumbKey {
    w_half: i32,
    h_half: i32,
    effect: EffectId,
    color: [u8; 3],
    secondary: [u8; 3],
    palette: PaletteVisualsKey,
    accent_override: Option<[u8; 3]>,
    selected: bool,
    animated: bool,
    t_q: i32,
}

#[derive(Default)]
pub struct EffectThumbState {
    cache: canvas::Cache,
    key: Cell<Option<EffectThumbKey>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DesignPreviewKey {
    chapters_dark: bool,
    w_half: i32,
    h_half: i32,
    design: DesignId,
    accent_override: Option<[u8; 3]>,
    selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DesignPreviewBorderKey {
    w_half: i32,
    h_half: i32,
    design: DesignId,
    accent_override: Option<[u8; 3]>,
    pulse_q: i32,
}

#[derive(Default)]
pub struct DesignPreviewState {
    static_cache: canvas::Cache,
    static_key: Cell<Option<DesignPreviewKey>>,
    border_cache: canvas::Cache,
    border_key: Cell<Option<DesignPreviewBorderKey>>,
}

#[allow(dead_code)]
#[derive(Default)]
pub struct PulseGraphState {
    cache: canvas::Cache,
    key: Cell<u64>,
    hover_pos: Option<Point>,
}

#[derive(Default)]
pub struct PowerGraphState {
    static_cache: canvas::Cache,
    static_key: Cell<u64>,
    curves_cache: canvas::Cache,
    curves_key: Cell<u64>,
    heads_cache: canvas::Cache,
    heads_key: Cell<u64>,
    probe_cache: canvas::Cache,
    probe_key: Cell<u64>,
    cpu_glide: GlideTracker,
    gpu_glide: GlideTracker,
    hover_pos: Option<Point>,
}

/// Sparkline layers: grid (static), body (redrawn when samples change or the glide steps) and
/// tail + live head (cheap, redrawn every frame only while gliding or pulsing).
#[derive(Default)]
pub struct SparklineState {
    grid: canvas::Cache,
    grid_key: Cell<u64>,
    body: canvas::Cache,
    body_key: Cell<u64>,
    head: canvas::Cache,
    head_key: Cell<u64>,
    glide: GlideTracker,
}

#[derive(Default)]
pub struct MiniFanCurveState {
    static_cache: canvas::Cache,
    static_key: Cell<u64>,
    curve_cache: canvas::Cache,
    curve_key: Cell<u64>,
    probe_cache: canvas::Cache,
    probe_key: Cell<u64>,
    fan_cache: canvas::Cache,
    fan_key: Cell<u64>,
}

// ---------------------------------------------------------------------------
// Motion for live instruments. Views compute a `ChartMotion` from the app's motion clock and
// wrap a canvas with `.moving(m)`; the plain canvas draws the settled state, so every other
// caller renders exactly as before. Animated layers key their caches on the motion values,
// static layers (grids, labels) never do, so nothing re-tessellates once motion settles.
// ---------------------------------------------------------------------------

/// Animation state handed to a live instrument for one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChartMotion {
    /// Draw-in progress of the (first) series, eased 0 → 1.
    pub reveal: f32,
    /// Draw-in progress of a second series (dual graphs), eased 0 → 1.
    pub reveal_b: f32,
    /// Phase between telemetry samples (0 right after one arrived → 1); graphs glide by one
    /// sample step over it. 1 holds the graph still.
    pub phase: f32,
    /// Ambient clock in seconds for the live-dot pulse, when ambient motion is allowed.
    pub pulse: Option<f32>,
    /// Extra sweep on gauges for the entrance overshoot, in percent points.
    pub overshoot: f32,
}

impl ChartMotion {
    pub const SETTLED: Self = Self {
        reveal: 1.0,
        reveal_b: 1.0,
        phase: 1.0,
        pulse: None,
        overshoot: 0.0,
    };
}

impl Default for ChartMotion {
    fn default() -> Self {
        Self::SETTLED
    }
}

/// A canvas program drawn with motion (see `ChartMotion`).
pub struct Moving<P> {
    inner: P,
    motion: ChartMotion,
}

/// Remembers the last sample set a live graph drew, to tell a filling history (new samples
/// appended, the x scale compresses) from a full one (oldest sample dropped, it scrolls), and
/// caches sample min/max/peak_idx so steady frames skip O(N) scans.
/// Stores the previous sample slice verbatim and compares bit-for-bit so reused heap addresses
/// (e.g. Windows LFH ABA on same-size allocations) can never serve stale stats.
#[derive(Default)]
struct GlideTracker {
    initialized: Cell<bool>,
    key: Cell<u64>,
    len: Cell<usize>,
    last_samples: RefCell<Vec<f32>>,
    growing: Cell<bool>,
    s_min: Cell<f32>,
    s_max: Cell<f32>,
    peak_idx: Cell<usize>,
}

/// Match GlideTracker's bitwise change detection. Quantizing to tenths
/// aliased small energy costs and saturated network speeds above 100 kB/s.
#[inline]
fn hash_samples_fnv(samples: &[f32]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325 ^ (samples.len() as u64);
    for &v in samples {
        h ^= u64::from(v.to_bits());
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

impl GlideTracker {
    /// Returns `(sample_key, growing, s_min, s_max, peak_idx)` without relying on pointer
    /// identity (safe across in-place updates and allocator address reuse).
    fn observe_stats(&self, samples: &[f32]) -> (u64, bool, f32, f32, usize) {
        let len = samples.len();
        let cached_key = self.key.get();
        if self.initialized.get() && self.len.get() == len {
            let prev = self.last_samples.borrow();
            if prev.len() == len
                && prev
                    .iter()
                    .zip(samples.iter())
                    .all(|(&a, &b)| a.to_bits() == b.to_bits())
            {
                return (
                    cached_key,
                    self.growing.get(),
                    self.s_min.get(),
                    self.s_max.get(),
                    self.peak_idx.get(),
                );
            }
        }

        let prev_len = self.len.get();
        let key = hash_samples_fnv(samples);
        {
            let mut prev = self.last_samples.borrow_mut();
            prev.clear();
            prev.extend_from_slice(samples);
        }
        if !self.initialized.get() || cached_key != key || prev_len != len {
            self.growing.set(prev_len != 0 && len > prev_len);
        }
        self.initialized.set(true);
        self.len.set(len);
        self.key.set(key);
        let mut s_min = f32::INFINITY;
        let mut s_max = f32::NEG_INFINITY;
        let mut peak_idx = 0usize;
        for (i, &v) in samples.iter().enumerate() {
            if v < s_min {
                s_min = v;
            }
            if v > s_max {
                s_max = v;
                peak_idx = i;
            }
        }
        self.s_min.set(s_min);
        self.s_max.set(s_max);
        self.peak_idx.set(peak_idx);
        (
            key,
            self.growing.get(),
            self.s_min.get(),
            self.s_max.get(),
            self.peak_idx.get(),
        )
    }
}

/// Quantizes a glide phase so the graph body moves in steps of at most half a pixel (the
/// body re-tessellates only a few times per sample; the head glides every frame).
fn quantize_phase(phase: f32, n: usize, width: f32) -> f32 {
    if phase >= 0.999 || n < 3 {
        return 1.0;
    }
    let step_px = width / (n - 1) as f32;
    let steps = (step_px / 0.5).ceil().clamp(1.0, 24.0);
    ((phase.clamp(0.0, 1.0) * steps).floor() / steps).min(1.0)
}

/// Lays out a live series: every sample but the newest forms the body (x positions glided by
/// `body_phase`); the head sits on the right edge, rising from the previous reading to the
/// newest as `phase` runs 0 → 1. `reveal` < 1 cuts the line at that fraction of the width,
/// with the head riding the cut like a pen. `None` when nothing is visible yet.
#[allow(clippy::too_many_arguments)]
fn layout_live_series(
    ys: &[f32],
    left: f32,
    width: f32,
    phase: f32,
    body_phase: f32,
    growing: bool,
    reveal: f32,
) -> Option<(Vec<Point>, Point)> {
    let n = ys.len();
    if n < 2 || reveal <= 0.001 {
        return None;
    }
    let right = left + width;
    let ph = if n < 3 { 1.0 } else { phase.clamp(0.0, 1.0) };
    let bph = if n < 3 { 1.0 } else { body_phase.clamp(0.0, 1.0) };
    let x_at = |i: usize| -> f32 {
        if bph >= 0.999 {
            left + i as f32 / (n - 1) as f32 * width
        } else if growing {
            left + i as f32 * width / ((n - 2) as f32 + bph)
        } else {
            left + (i as f32 + 1.0 - bph) * width / (n - 1) as f32
        }
    };
    let mut body: Vec<Point> = (0..n - 1).map(|i| Point::new(x_at(i), ys[i])).collect();
    let head = Point::new(right, ys[n - 2] + (ys[n - 1] - ys[n - 2]) * ph);
    while body.len() > 1 && body.last().is_some_and(|p| p.x > head.x - 0.35) {
        body.pop();
    }
    if body.len() == 1 && body[0].x > head.x - 0.35 {
        body.clear();
    }

    if reveal >= 0.999 {
        return Some((body, head));
    }

    let cut = left + width * reveal.clamp(0.0, 1.0);
    let mut kept: Vec<Point> = Vec::with_capacity(body.len());
    let mut prev: Option<Point> = None;
    for pt in body.iter().copied().chain(std::iter::once(head)) {
        if pt.x <= cut {
            kept.push(pt);
            prev = Some(pt);
            continue;
        }
        let tip = match prev {
            Some(a) => {
                let f = ((cut - a.x) / (pt.x - a.x).max(1e-3)).clamp(0.0, 1.0);
                Point::new(cut, a.y + (pt.y - a.y) * f)
            }
            None => Point::new(cut, pt.y),
        };
        return Some((kept, tip));
    }
    let tip = kept.pop().unwrap_or(head);
    Some((kept, tip))
}

/// O(1), zero-allocation equivalent of the last `<= 2` body points + `head` from
/// `layout_live_series` when `reveal >= 0.999`.
#[allow(clippy::too_many_arguments)]
fn live_series_tail_fast<F: Fn(usize) -> f32>(
    n: usize,
    y_at: F,
    left: f32,
    width: f32,
    phase: f32,
    body_phase: f32,
    growing: bool,
) -> Option<([Point; 2], usize, Point)> {
    if n < 2 {
        return None;
    }
    let right = left + width;
    let ph = if n < 3 { 1.0 } else { phase.clamp(0.0, 1.0) };
    let bph = if n < 3 { 1.0 } else { body_phase.clamp(0.0, 1.0) };
    let x_at = |i: usize| -> f32 {
        if bph >= 0.999 {
            left + i as f32 / (n - 1) as f32 * width
        } else if growing {
            left + i as f32 * width / ((n - 2) as f32 + bph)
        } else {
            left + (i as f32 + 1.0 - bph) * width / (n - 1) as f32
        }
    };
    let y_prev = y_at(n - 2);
    let y_last = y_at(n - 1);
    let head = Point::new(right, y_prev + (y_last - y_prev) * ph);
    let cutoff = head.x - 0.35;
    let mut last_idx = n - 2;
    while last_idx > 0 && x_at(last_idx) > cutoff {
        last_idx -= 1;
    }
    if x_at(last_idx) > cutoff {
        return Some(([Point::ORIGIN; 2], 0, head));
    }
    if last_idx == 0 {
        let p0 = Point::new(x_at(0), y_at(0));
        Some(([p0, Point::ORIGIN], 1, head))
    } else {
        let p0 = Point::new(x_at(last_idx - 1), y_at(last_idx - 1));
        let p1 = Point::new(x_at(last_idx), y_at(last_idx));
        Some(([p0, p1], 2, head))
    }
}

/// Tail segment of a live series, from the body's last point to the head, leaving the body
/// with the body's own end tangent so the two pieces join smoothly. `None` when too short.
fn live_tail_path(body: &[Point], head: Point, close_bottom_y: Option<f32>) -> Option<Path> {
    let p0 = *body.last()?;
    let dx = head.x - p0.x;
    if dx < 0.25 {
        return None;
    }
    let chord = (head.y - p0.y) / dx;
    let m0 = if body.len() >= 2 {
        let a = body[body.len() - 2];
        (p0.y - a.y) / (p0.x - a.x).max(0.001)
    } else {
        chord
    };
    let c0 = Point::new(p0.x + dx / 3.0, p0.y + m0 * dx / 3.0);
    let c1 = Point::new(head.x - dx / 3.0, head.y - chord * dx / 3.0);
    Some(Path::new(|b| {
        if let Some(by) = close_bottom_y {
            b.move_to(Point::new(p0.x, by));
            b.line_to(p0);
        } else {
            b.move_to(p0);
        }
        b.bezier_curve_to(c0, c1, head);
        if let Some(by) = close_bottom_y {
            b.line_to(Point::new(head.x, by));
            b.close();
        }
    }))
}

/// Breathing level (0..1) of a live dot on the ambient clock.
fn breath(t: f32) -> f32 {
    0.5 + 0.5 * (t * std::f32::consts::TAU / 2.4).sin()
}

/// Soft ring that leaves a live head when a new sample lands: (radius scale, alpha) or `None`
/// once it has faded.
fn sample_ripple(phase: f32) -> Option<(f32, f32)> {
    let k = phase / 0.42;
    if !(0.0..1.0).contains(&k) {
        return None;
    }
    let ease = 1.0 - (1.0 - k).powi(3);
    Some((1.5 + 2.6 * ease, (1.0 - k).powi(2)))
}

/// Draws the pulse decoration around a live head: a breathing glow and a ripple for each new
/// sample. Only called while ambient motion is allowed.
fn draw_live_pulse(frame: &mut Frame, head: Point, head_r: f32, col: Color, t: f32, phase: f32) {
    let s = breath(t);
    frame.fill(
        &Path::circle(head, head_r * (2.3 + 0.9 * s)),
        Color {
            a: 0.05 + 0.07 * s,
            ..col
        },
    );
    if let Some((scale, a)) = sample_ripple(phase) {
        frame.stroke(
            &Path::circle(head, head_r * scale),
            Stroke::default()
                .with_color(Color { a: 0.42 * a, ..col })
                .with_width(1.0),
        );
    }
}

fn hash_palette_visuals(p: DesignPalette, h: &mut DefaultHasher) {
    p.ground.hash(h);
    p.panel.hash(h);
    p.well.hash(h);
    p.line.hash(h);
    p.ink.hash(h);
    p.ink_2.hash(h);
    p.ink_3.hash(h);
    p.brass.hash(h);
    p.brass_hi.hash(h);
    p.warm.hash(h);
    p.ok.hash(h);
    p.is_light.hash(h);
    p.square_corners.hash(h);
    p.radius_panel.to_bits().hash(h);
}

/// Aurora (frosted glass) is the only design on this ground. Glass instruments swap opaque
/// wells and tracks for white light at low alpha so the aurora backdrop glows through.
fn is_aurora_palette(p: DesignPalette) -> bool {
    p.ground == 0x08070e && !p.is_light
}

fn is_firefly_palette(p: DesignPalette) -> bool {
    p.ground == 0x221d30 || (p.radius_panel >= 15.0 && !is_aurora_palette(p))
}

/// Geist Light for big readings inside glass instruments.
fn glass_numeral_font() -> iced::Font {
    crate::theme::numeral_light(DesignId::Aurora)
}

/// Geist (Regular) for glass captions.
fn glass_label_font() -> iced::Font {
    crate::theme::ui_font(DesignId::Aurora)
}

/// Frosted readout pill for glass charts: smoky translucent body, faint top sheen, hairline
/// light edge and a soft contact shadow.
fn glass_pill(frame: &mut Frame, origin: Point, size: Size, radius: f32, edge: Color) {
    glass_pill_faded(frame, origin, size, radius, edge, 1.0);
}

/// `glass_pill` at partial opacity (entrances).
fn glass_pill_faded(
    frame: &mut Frame,
    origin: Point,
    size: Size,
    radius: f32,
    edge: Color,
    alpha: f32,
) {
    let rad = iced::border::Radius::from(radius);
    frame.fill(
        &Path::rounded_rectangle(Point::new(origin.x, origin.y + 1.5), size, rad),
        Color::from_rgba(0.0, 0.0, 0.02, 0.22 * alpha),
    );
    let body = Path::rounded_rectangle(origin, size, rad);
    frame.fill(&body, Color::from_rgba(0.035, 0.03, 0.06, 0.78 * alpha));
    let sheen = gradient::Linear::new(origin, Point::new(origin.x, origin.y + size.height))
        .add_stop(0.0, glass_fill(0.10 * alpha))
        .add_stop(0.5, glass_fill(0.03 * alpha))
        .add_stop(1.0, glass_fill(0.0));
    frame.fill(&body, Fill::from(Gradient::Linear(sheen)));
    frame.stroke(
        &body,
        Stroke::default()
            .with_color(Color {
                a: edge.a * alpha,
                ..edge
            })
            .with_width(1.0),
    );
}

fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

fn resolve_accent(p: DesignPalette, accent_override: Option<[u8; 3]>) -> (Color, Color) {
    if let Some([r, g, b]) = accent_override {
        let base = Color::from_rgb8(r, g, b);
        (base, mix_color(base, Color::WHITE, 0.28))
    } else {
        (rgb(p.brass), rgb(p.brass_hi))
    }
}

fn resolve_semantic_or_accent(
    color_hex: u32,
    p: DesignPalette,
    accent_override: Option<[u8; 3]>,
) -> Color {
    if let Some([r, g, b]) = accent_override
        && (color_hex == p.brass || color_hex == p.brass_hi)
    {
        let base = Color::from_rgb8(r, g, b);
        return if color_hex == p.brass_hi {
            mix_color(base, Color::WHITE, 0.26)
        } else {
            base
        };
    }
    rgb(color_hex)
}

fn fill_radial_glow(
    frame: &mut Frame,
    center: Point,
    max_r: f32,
    color: Color,
    peak_alpha: f32,
    steps: usize,
) {
    if max_r <= 0.5 || peak_alpha <= 0.002 {
        return;
    }
    let n = steps.max(3);
    for i in (0..n).rev() {
        let f = (i + 1) as f32 / n as f32;
        let r = max_r * f;
        let layer_a = (peak_alpha / n as f32) * (1.28 - f * 0.88).max(0.14) * 1.45;
        frame.fill(
            &Path::circle(center, r),
            Color {
                a: layer_a.clamp(0.0, 0.72),
                ..color
            },
        );
    }
}

/// Fritsch–Carlson monotonic cubic Hermite tangents (never overshoots readings).
/// Single-pass scalar recurrence (1 Vec instead of 3).
fn monotonic_tangents(pts: &[Point]) -> Vec<f32> {
    let n = pts.len();
    let mut m = vec![0.0_f32; n];
    if n < 2 {
        return m;
    }
    let mut h_prev = (pts[1].x - pts[0].x).max(0.001);
    let mut d_prev = (pts[1].y - pts[0].y) / h_prev;
    m[0] = d_prev;
    for i in 1..n - 1 {
        let h_cur = (pts[i + 1].x - pts[i].x).max(0.001);
        let d_cur = (pts[i + 1].y - pts[i].y) / h_cur;
        if d_prev * d_cur <= 0.0 {
            m[i] = 0.0;
        } else {
            let a = 2.0 * h_cur + h_prev;
            let b = h_cur + 2.0 * h_prev;
            m[i] = (a + b) / (a / d_prev + b / d_cur);
        }
        h_prev = h_cur;
        d_prev = d_cur;
    }
    m[n - 1] = d_prev;
    m
}

fn build_smooth_path_with_tangents(
    pts: &[Point],
    m: &[f32],
    close_bottom_y: Option<f32>,
) -> Path {
    Path::new(|b| {
        if let Some(by) = close_bottom_y {
            b.move_to(Point::new(pts[0].x, by));
            b.line_to(pts[0]);
        } else {
            b.move_to(pts[0]);
        }
        for i in 0..pts.len() - 1 {
            let p0 = pts[i];
            let p1 = pts[i + 1];
            let dx = (p1.x - p0.x) / 3.0;
            let c0 = Point::new(p0.x + dx, p0.y + m[i] * dx);
            let c1 = Point::new(p1.x - dx, p1.y - m[i + 1] * dx);
            b.bezier_curve_to(c0, c1, p1);
        }
        if let Some(by) = close_bottom_y {
            b.line_to(Point::new(pts[pts.len() - 1].x, by));
            b.close();
        }
    })
}

fn build_smooth_curve_path(pts: &[Point], close_bottom_y: Option<f32>) -> Path {
    let m = monotonic_tangents(pts);
    build_smooth_path_with_tangents(pts, &m, close_bottom_y)
}

/// Builds both the closed area-wash path and the open stroke path sharing one tangent pass.
fn build_smooth_area_and_stroke(pts: &[Point], bottom_y: f32) -> (Path, Path) {
    let m = monotonic_tangents(pts);
    (
        build_smooth_path_with_tangents(pts, &m, Some(bottom_y)),
        build_smooth_path_with_tangents(pts, &m, None),
    )
}

fn sample_interpolated(samples: &[f32], frac: f32) -> Option<f32> {
    if samples.is_empty() {
        return None;
    }
    if samples.len() == 1 {
        return Some(samples[0]);
    }
    let idx_f = frac.clamp(0.0, 1.0) * (samples.len() - 1) as f32;
    let i0 = (idx_f.floor() as usize).min(samples.len() - 1);
    let i1 = (i0 + 1).min(samples.len() - 1);
    let t = idx_f - i0 as f32;
    Some(samples[i0] + (samples[i1] - samples[i0]) * t)
}

fn sample_point_at_frac(pts: &[Point], frac: f32) -> Option<Point> {
    if pts.is_empty() {
        return None;
    }
    if pts.len() == 1 {
        return Some(pts[0]);
    }
    let idx_f = frac.clamp(0.0, 1.0) * (pts.len() - 1) as f32;
    let i0 = (idx_f.floor() as usize).min(pts.len() - 1);
    let i1 = (i0 + 1).min(pts.len() - 1);
    let t = idx_f - i0 as f32;
    Some(Point::new(
        pts[i0].x + (pts[i1].x - pts[i0].x) * t,
        pts[i0].y + (pts[i1].y - pts[i0].y) * t,
    ))
}

#[allow(dead_code)]
fn draw_dotted_guide(frame: &mut Frame, x0: f32, x1: f32, y: f32, color: Color) {
    frame.stroke(
        &Path::line(Point::new(x0, y), Point::new(x1, y)),
        Stroke {
            style: canvas::Style::Solid(color),
            width: 1.0,
            line_dash: LineDash {
                segments: &[2.5, 4.5],
                offset: 0,
            },
            ..Stroke::default()
        },
    );
}

/// Renders Airglow's signature Living-Light curve (smooth monotonic cubic Bezier, rich 3-stop
/// vertical wash, 3-pass neon tube bloom, pale white inner core, traveling shimmer glint,
/// optional responsive peak pip, and glowing live head + ripple).
#[allow(clippy::too_many_arguments)]
fn draw_living_light_series(
    frame: &mut Frame,
    pts: &[Point],
    plot_top: f32,
    plot_bottom: f32,
    plot_left: f32,
    plot_w: f32,
    col: Color,
    fill_alpha: f32,
    stroke_w: f32,
    dashed: bool,
    show_ripple: bool,
    anim_t: f32,
    glow_strength: f32,
) {
    if pts.len() < 2 {
        return;
    }

    let plot_h = (plot_bottom - plot_top).max(12.0);
    let orb_scale = ((plot_h / 54.0).sqrt() * (plot_w / 180.0).clamp(0.75, 1.35).sqrt())
        .clamp(0.82, 1.75);

    // 1. Rich 3-stop vertical gradient area wash + smooth stroke sharing one tangent pass
    let curve = if fill_alpha > 0.005 {
        let (area, curve) = build_smooth_area_and_stroke(pts, plot_bottom);
        let wash = gradient::Linear::new(Point::new(0.0, plot_top), Point::new(0.0, plot_bottom))
            .add_stop(0.0, Color { a: fill_alpha, ..col })
            .add_stop(0.58, Color { a: fill_alpha * 0.36, ..col })
            .add_stop(1.0, Color { a: 0.0, ..col });
        frame.fill(&area, Fill::from(Gradient::Linear(wash)));
        curve
    } else {
        build_smooth_curve_path(pts, None)
    };

    // 2. 3-pass soft neon bloom (responsive to container size)
    if glow_strength > 0.05 {
        for &(w, a) in &[
            (11.0_f32 * orb_scale, 0.052_f32),
            (6.4 * orb_scale, 0.105),
            (3.5 * orb_scale, 0.21),
        ] {
            frame.stroke(
                &curve,
                Stroke {
                    style: canvas::Style::Solid(Color {
                        a: (a * glow_strength).clamp(0.0, 0.45),
                        ..col
                    }),
                    width: w,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
            );
        }
    }

    // 3. Crisp main colored stroke
    let mut main_stroke = Stroke {
        style: canvas::Style::Solid(col),
        width: stroke_w,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if dashed {
        main_stroke.line_dash = LineDash {
            segments: &[5.0, 4.0],
            offset: 0,
        };
    }
    frame.stroke(&curve, main_stroke);

    // 4. Pale white inner lit-tube core
    if glow_strength > 0.05 && !dashed {
        frame.stroke(
            &curve,
            Stroke {
                style: canvas::Style::Solid(Color::from_rgba(1.0, 1.0, 1.0, 0.34 * glow_strength)),
                width: (0.85 * orb_scale.sqrt()).clamp(0.75, 1.35),
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
        );
    }

    // 5. Periodic traveling shimmer glint sweeping left-to-right every ~6.2s
    if glow_strength > 0.05 && plot_w > 24.0 {
        let cycle = (anim_t * 0.16).fract();
        if cycle < 0.28 {
            let sh = cycle / 0.28;
            let centre = plot_left + plot_w * (-0.08 + 1.16 * sh);
            let band = (plot_w * 0.18).max(36.0);
            let sweep = gradient::Linear::new(
                Point::new(centre - band, 0.0),
                Point::new(centre + band, 0.0),
            )
            .add_stop(0.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0))
            .add_stop(0.5, Color::from_rgba(1.0, 1.0, 1.0, 0.52 * glow_strength))
            .add_stop(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0));
            frame.stroke(
                &curve,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(sweep)),
                    width: stroke_w + 1.0,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
            );
        }
    }

    // 5b. Subtle peak marker orb on wide / tall graphs (when peak isn't the live head)
    if show_ripple && pts.len() >= 6 && plot_w >= 165.0 && plot_h >= 40.0 {
        let mut peak_idx = 0usize;
        let mut peak_y = f32::INFINITY;
        for (i, pt) in pts.iter().enumerate() {
            if pt.y < peak_y {
                peak_y = pt.y;
                peak_idx = i;
            }
        }
        if peak_idx > 0 && peak_idx + 1 < pts.len() {
            let peak_pt = pts[peak_idx];
            let peak_r = (2.2 * orb_scale).clamp(1.8, 3.6);
            if glow_strength > 0.05 {
                fill_radial_glow(frame, peak_pt, peak_r * 3.0, col, 0.30 * glow_strength, 3);
            }
            frame.stroke(
                &Path::circle(peak_pt, peak_r + 1.2),
                Stroke::default()
                    .with_color(Color { a: 0.45, ..col })
                    .with_width(0.9),
            );
            frame.fill(
                &Path::circle(peak_pt, peak_r * 0.78),
                mix_color(col, Color::WHITE, 0.55),
            );
        }
    }

    // 6. Glowing live head + expanding ripple ring (scaled smoothly with tile size)
    let head = pts[pts.len() - 1];
    let head_r = (2.6 * orb_scale).clamp(2.2, 4.4);
    if glow_strength > 0.05 {
        fill_radial_glow(
            frame,
            head,
            (11.5 * orb_scale).clamp(9.0, 20.0),
            col,
            0.55 * glow_strength,
            5,
        );
        if show_ripple {
            let rip = (anim_t * 0.52).fract();
            if rip < 0.55 {
                let k = rip / 0.55;
                let ease = 1.0 - (1.0 - k).powi(3);
                let rr = head_r + (10.5 * orb_scale) * ease;
                let ra = (1.0 - k).powi(2) * 0.44 * glow_strength;
                frame.stroke(
                    &Path::circle(head, rr),
                    Stroke::default()
                        .with_color(Color { a: ra, ..col })
                        .with_width((1.0 * orb_scale.sqrt()).clamp(0.9, 1.6)),
                );
            }
        }
    }
    let core_col = if glow_strength > 0.05 {
        mix_color(col, Color::WHITE, 0.72)
    } else {
        col
    };
    frame.fill(&Path::circle(head, head_r), core_col);
}

/// Aurora brand mark: the same horizon, limb and airglow arc, with the arc drawn as a ribbon of
/// aurora light (glacier mint into the live accent into rose) over a soft accent bloom.
fn draw_glass_brand_mark(
    frame: &mut Frame,
    s: f32,
    cx: f32,
    cy: f32,
    accent: Color,
    accent_hi: Color,
    body: Color,
) {
    let mint = Color::from_rgb8(139, 232, 208);
    let rose = Color::from_rgb8(255, 156, 200);
    fill_radial_glow(frame, Point::new(cx, cy - s * 0.18), s * 0.46, accent, 0.26, 4);

    let horizon_l = Point::new(cx - s * 0.43, cy);
    let horizon_r = Point::new(cx + s * 0.43, cy);
    let horizon_g = gradient::Linear::new(horizon_l, horizon_r)
        .add_stop(0.0, Color { a: 0.25, ..body })
        .add_stop(0.25, body)
        .add_stop(0.75, body)
        .add_stop(1.0, Color { a: 0.25, ..body });
    frame.stroke(
        &Path::line(horizon_l, horizon_r),
        Stroke {
            style: canvas::Style::Gradient(Gradient::Linear(horizon_g)),
            width: 1.6,
            line_cap: LineCap::Round,
            ..Stroke::default()
        },
    );

    let limb = Path::new(|b| {
        b.move_to(Point::new(cx - s * 0.21, cy));
        b.arc(Arc {
            center: Point::new(cx, cy),
            radius: s * 0.21,
            start_angle: iced::Radians(PI),
            end_angle: iced::Radians(2.0 * PI),
        });
        b.close();
    });
    frame.fill(&limb, body);

    let arc_path = Path::new(|b| {
        b.arc(Arc {
            center: Point::new(cx, cy),
            radius: s * 0.37,
            start_angle: iced::Radians(196.0_f32.to_radians()),
            end_angle: iced::Radians(344.0_f32.to_radians()),
        });
    });
    frame.stroke(
        &arc_path,
        Stroke::default()
            .with_color(Color { a: 0.24, ..accent })
            .with_width(5.2)
            .with_line_cap(LineCap::Round),
    );
    let ribbon = gradient::Linear::new(
        Point::new(cx - s * 0.37, cy),
        Point::new(cx + s * 0.37, cy),
    )
    .add_stop(0.0, mix_color(accent_hi, mint, 0.55))
    .add_stop(0.5, accent_hi)
    .add_stop(1.0, mix_color(accent_hi, rose, 0.50));
    frame.stroke(
        &arc_path,
        Stroke {
            style: canvas::Style::Gradient(Gradient::Linear(ribbon)),
            width: 2.0,
            line_cap: LineCap::Round,
            ..Stroke::default()
        },
    );
    frame.stroke(
        &arc_path,
        Stroke::default()
            .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.50))
            .with_width(0.7)
            .with_line_cap(LineCap::Round),
    );
}

/// Crisp horizon, planet limb, and layered luminous 557.7 nm airglow arc.
pub struct BrandMarkCanvas {
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
}

impl<Message> canvas::Program<Message> for BrandMarkCanvas {
    type State = BrandMarkState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let key = BrandMarkKey {
            w_half: (bounds.width * 2.0).round() as i32,
            h_half: (bounds.height * 2.0).round() as i32,
            palette: PaletteVisualsKey::from_palette(self.palette),
            accent_override: self.accent_override,
        };
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }

        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let s = bounds.width.min(bounds.height);
            let cx = bounds.width * 0.5;
            let cy = bounds.height * 0.72;
            let firefly = is_firefly_palette(self.palette);
            let (accent, accent_hi) = resolve_accent(self.palette, self.accent_override);
            let body = rgb(self.palette.ink);
            if is_aurora_palette(self.palette) {
                draw_glass_brand_mark(frame, s, cx, cy, accent, accent_hi, body);
                return;
            }
            let glow = if self.accent_override.is_some() {
                mix_color(accent, Color::from_rgb8(165, 222, 206), 0.35)
            } else if firefly {
                Color::from_rgb8(165, 222, 206)
            } else {
                Color::from_rgb8(110, 240, 160)
            };

            fill_radial_glow(
                frame,
                Point::new(cx, cy - s * 0.16),
                s * 0.48,
                if firefly || self.accent_override.is_some() {
                    accent
                } else {
                    glow
                },
                0.24,
                4,
            );

            let horizon =
                Path::line(Point::new(cx - s * 0.42, cy), Point::new(cx + s * 0.42, cy));
            frame.stroke(
                &horizon,
                Stroke::default()
                    .with_color(body)
                    .with_width(1.8)
                    .with_line_cap(LineCap::Round),
            );

            let limb = Path::new(|b| {
                b.move_to(Point::new(cx - s * 0.21, cy));
                b.arc(Arc {
                    center: Point::new(cx, cy),
                    radius: s * 0.21,
                    start_angle: iced::Radians(PI),
                    end_angle: iced::Radians(2.0 * PI),
                });
                b.close();
            });
            frame.fill(&limb, body);

            let arc_path = Path::new(|b| {
                b.arc(Arc {
                    center: Point::new(cx, cy),
                    radius: s * 0.37,
                    start_angle: iced::Radians(196.0_f32.to_radians()),
                    end_angle: iced::Radians(344.0_f32.to_radians()),
                });
            });
            frame.stroke(
                &arc_path,
                Stroke::default()
                    .with_color(Color { a: 0.20, ..glow })
                    .with_width(5.6)
                    .with_line_cap(LineCap::Round),
            );
            frame.stroke(
                &arc_path,
                Stroke::default()
                    .with_color(glow)
                    .with_width(2.0)
                    .with_line_cap(LineCap::Round),
            );
            frame.stroke(
                &arc_path,
                Stroke::default()
                    .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.42))
                    .with_width(0.8)
                    .with_line_cap(LineCap::Round),
            );
        });

        vec![geom]
    }
}

/// Full-width 2px luminous accent hairline directly beneath the Appbar (honors `accent_override`).
pub struct HeaderGlowCanvas {
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub ambient_rgb: [u8; 3],
    pub lights_on: bool,
    pub anim_t: f32,
    pub animated: bool,
}

impl HeaderGlowCanvas {
    fn resolve_stops(&self) -> (Color, Color, Color) {
        let p = self.palette;
        let firefly = is_firefly_palette(p);
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);

        let amb = if self.lights_on {
            Color::from_rgb8(
                self.ambient_rgb[0],
                self.ambient_rgb[1],
                self.ambient_rgb[2],
            )
        } else {
            accent
        };

        let left_col = if self.accent_override.is_some() {
            Color { a: 0.62, ..accent }
        } else if firefly {
            Color::from_rgba8(242, 169, 196, 0.58)
        } else {
            Color { a: 0.38, ..accent }
        };
        let mid_col = if self.lights_on {
            Color {
                a: 0.74,
                ..if self.accent_override.is_some() {
                    mix_color(amb, accent_hi, 0.45)
                } else {
                    amb
                }
            }
        } else if self.accent_override.is_some() {
            Color {
                a: 0.70,
                ..accent_hi
            }
        } else if firefly {
            Color::from_rgba8(255, 195, 139, 0.65)
        } else {
            Color {
                a: 0.55,
                ..accent_hi
            }
        };
        let right_col = if firefly {
            Color::from_rgba8(165, 222, 206, 0.52)
        } else if self.accent_override.is_some() {
            Color { a: 0.48, ..accent }
        } else {
            rgba(p.line, 0.35)
        };
        (left_col, mid_col, right_col)
    }
}

impl<Message> canvas::Program<Message> for HeaderGlowCanvas {
    type State = HeaderGlowState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let w = bounds.width.max(10.0);
        let h = bounds.height.max(1.0);
        let w_half = (w * 2.0).round() as i32;
        let h_half = (h * 2.0).round() as i32;

        let bkey = HeaderGlowBaseKey {
            w_half,
            h_half,
            palette: PaletteVisualsKey::from_palette(self.palette),
            accent_override: self.accent_override,
            lights_on: self.lights_on,
            ambient_q: if self.lights_on {
                [
                    self.ambient_rgb[0] / 8,
                    self.ambient_rgb[1] / 8,
                    self.ambient_rgb[2] / 8,
                ]
            } else {
                [0, 0, 0]
            },
            animated: self.animated,
        };
        if state.base_key.get() != Some(bkey) {
            state.base_cache.clear();
            state.base_key.set(Some(bkey));
        }
        let base_geom = state.base_cache.draw(renderer, bounds.size(), |frame| {
            let (left_col, mid_col, right_col) = self.resolve_stops();
            let base = if !self.animated {
                let center_glint = mix_color(
                    mid_col,
                    Color::from_rgba(1.0, 0.96, 0.92, mid_col.a),
                    0.28,
                );
                gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0))
                    .add_stop(0.0, Color { a: 0.06, ..left_col })
                    .add_stop(0.20, left_col)
                    .add_stop(0.42, mid_col)
                    .add_stop(0.50, center_glint)
                    .add_stop(0.58, mid_col)
                    .add_stop(0.80, right_col)
                    .add_stop(1.0, Color { a: 0.06, ..right_col })
            } else {
                gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0))
                    .add_stop(0.0, Color { a: 0.08, ..left_col })
                    .add_stop(0.24, left_col)
                    .add_stop(0.52, mid_col)
                    .add_stop(0.80, right_col)
                    .add_stop(1.0, Color { a: 0.08, ..right_col })
            };
            frame.fill(
                &Path::rectangle(Point::ORIGIN, Size::new(w, h)),
                Fill::from(Gradient::Linear(base)),
            );
        });

        if !self.animated {
            return vec![base_geom];
        }

        // Quantized gentle traveling shimmer (~24 Hz) so static base gradient stays cached.
        let phase = (self.anim_t * 0.11).fract();
        let phase_q = (phase * 180.0).round() as i32;
        let skey = HeaderGlowShimmerKey {
            w_half,
            h_half,
            phase_q,
        };
        if state.shimmer_key.get() != Some(skey) {
            state.shimmer_cache.clear();
            state.shimmer_key.set(Some(skey));
        }
        let shimmer_geom = state.shimmer_cache.draw(renderer, bounds.size(), |frame| {
            let p_q = phase_q as f32 / 180.0;
            let sx = w * (-0.15 + 1.3 * p_q);
            let bw = (w * 0.16).max(90.0);
            let shimmer =
                gradient::Linear::new(Point::new(sx - bw, 0.0), Point::new(sx + bw, 0.0))
                    .add_stop(0.0, Color::from_rgba(1.0, 0.96, 0.92, 0.0))
                    .add_stop(0.5, Color::from_rgba(1.0, 0.96, 0.92, 0.55))
                    .add_stop(1.0, Color::from_rgba(1.0, 0.96, 0.92, 0.0));
            frame.fill(
                &Path::rectangle(Point::ORIGIN, Size::new(w, h)),
                Fill::from(Gradient::Linear(shimmer)),
            );
        });

        vec![base_geom, shimmer_geom]
    }
}

/// Overview Masthead Living-Light Pulse Strip with cached horizon guide & interactive cursor
/// hover probe (`"CPU 48°C · GPU 38°C"`).
#[allow(dead_code)]
pub struct PulseGraphCanvas<'a> {
    pub series_a: &'a [f32],
    pub series_b: &'a [f32],
    pub color_a: u32,
    pub color_b: u32,
    pub temp_unit: TempUnit,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub anim_t: f32,
}

impl<'a, Message> canvas::Program<Message> for PulseGraphCanvas<'a> {
    type State = PulseGraphState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::CursorLeft) => {
                if state.hover_pos.take().is_some() {
                    return Some(Action::request_redraw());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let next = cursor.position_in(bounds);
                if next != state.hover_pos
                    && (self.series_a.len() >= 2
                        || self.series_b.len() >= 2
                        || state.hover_pos.is_some())
                {
                    state.hover_pos = next;
                    return Some(Action::request_redraw());
                }
            }
            _ => {}
        }
        None
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let w = bounds.width.max(24.0);
        let h = bounds.height.max(18.0);
        let pad_x = 8.0;
        let pad_y = 5.0;
        let plot_w = (w - pad_x * 2.0).max(8.0);
        let plot_h = (h - pad_y * 2.0).max(6.0);
        let p = self.palette;
        let glow = if p.square_corners { 0.35 } else { 1.0 };

        // Cached static midpoint horizon guide
        let mut hasher = DefaultHasher::new();
        ((w * 2.0).round() as i32).hash(&mut hasher);
        ((h * 2.0).round() as i32).hash(&mut hasher);
        p.ink_3.hash(&mut hasher);
        let key = hasher.finish();
        if state.key.get() != key {
            state.cache.clear();
            state.key.set(key);
        }
        let static_geom = state.cache.draw(renderer, bounds.size(), |frame| {
            // Subtle dotted baseline + midpoint reference guides (plus quartile guides when tall)
            let base_y = h - 1.5;
            draw_dotted_guide(frame, pad_x, pad_x + plot_w, base_y, rgba(p.line, 0.28));
            let mid_y = pad_y + plot_h * 0.50;
            draw_dotted_guide(frame, pad_x, pad_x + plot_w, mid_y, rgba(p.ink_3, 0.16));
            if h >= 64.0 {
                let hi_y = pad_y + plot_h * 0.22;
                let lo_y = pad_y + plot_h * 0.78;
                draw_dotted_guide(frame, pad_x, pad_x + plot_w, hi_y, rgba(p.ink_3, 0.10));
                draw_dotted_guide(frame, pad_x, pad_x + plot_w, lo_y, rgba(p.ink_3, 0.10));
            }
        });

        let mut frame = Frame::new(renderer, bounds.size());
        let col_a = resolve_semantic_or_accent(self.color_a, p, self.accent_override);
        let col_b = resolve_semantic_or_accent(self.color_b, p, self.accent_override);
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);

        let to_pts = |samples: &[f32], phase_bias: f32| -> Vec<Point> {
            if samples.len() >= 2 {
                let mut lo = f32::INFINITY;
                let mut hi = f32::NEG_INFINITY;
                for &v in samples {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                let mid = (lo + hi) * 0.5;
                let span = (hi - lo).max(12.0);
                let lo_adj = mid - span * 0.55;
                let max_i = (samples.len() - 1) as f32;
                samples
                    .iter()
                    .enumerate()
                    .map(|(i, &v)| {
                        let x = pad_x + (i as f32 / max_i) * plot_w;
                        let n = ((v - lo_adj) / (span * 1.1)).clamp(0.10, 0.90);
                        let y = pad_y + (1.0 - n) * plot_h;
                        Point::new(x, y)
                    })
                    .collect()
            } else {
                let count = 16;
                (0..count)
                    .map(|i| {
                        let f = i as f32 / (count - 1) as f32;
                        let wave = 0.5
                            + 0.16 * (f * 4.5 - self.anim_t * 0.8 + phase_bias).sin()
                            + 0.06 * (f * 9.0 + self.anim_t * 0.4).cos();
                        Point::new(pad_x + f * plot_w, pad_y + (1.0 - wave) * plot_h)
                    })
                    .collect()
            }
        };

        let scale_h = (h / 44.0).clamp(0.85, 1.85);
        let pts_b = to_pts(self.series_b, 1.4);
        draw_living_light_series(
            &mut frame,
            &pts_b,
            pad_y,
            h - 1.5,
            pad_x,
            plot_w,
            col_b,
            0.14,
            (1.6 * scale_h.sqrt()).clamp(1.4, 2.4),
            false,
            false,
            self.anim_t + 1.8,
            glow * 0.85,
        );

        let pts_a = to_pts(self.series_a, 0.0);
        draw_living_light_series(
            &mut frame,
            &pts_a,
            pad_y,
            h - 1.5,
            pad_x,
            plot_w,
            col_a,
            0.26,
            (2.0 * scale_h.sqrt()).clamp(1.8, 3.0),
            false,
            true,
            self.anim_t,
            glow,
        );

        // Interactive cursor hover probe (hairline + intersection dots + compact frosted pill)
        if let Some(hpos) = cursor.position_in(bounds)
            && hpos.x >= pad_x
            && hpos.x <= pad_x + plot_w
            && (self.series_a.len() >= 2 || self.series_b.len() >= 2)
        {
            let frac = ((hpos.x - pad_x) / plot_w).clamp(0.0, 1.0);
            let px = pad_x + frac * plot_w;

            // Vertical probe hairline
            let probe_g = gradient::Linear::new(Point::new(px, 1.0), Point::new(px, h - 1.0))
                .add_stop(0.0, rgba(p.ink, 0.12))
                .add_stop(0.5, rgba(p.ink, 0.55))
                .add_stop(1.0, rgba(p.ink, 0.16));
            frame.stroke(
                &Path::line(Point::new(px, 1.0), Point::new(px, h - 1.0)),
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(probe_g)),
                    width: 1.0,
                    ..Stroke::default()
                },
            );

            // Intersection glowing dots
            if let Some(pt_b) = sample_point_at_frac(&pts_b, frac) {
                fill_radial_glow(&mut frame, pt_b, 6.5, col_b, 0.50, 3);
                frame.fill(&Path::circle(pt_b, 2.5), mix_color(col_b, Color::WHITE, 0.6));
            }
            if let Some(pt_a) = sample_point_at_frac(&pts_a, frac) {
                fill_radial_glow(&mut frame, pt_a, 7.0, col_a, 0.55, 3);
                frame.fill(&Path::circle(pt_a, 2.7), mix_color(col_a, Color::WHITE, 0.65));
            }

            // Compact readout pill
            let va = sample_interpolated(self.series_a, frac);
            let vb = sample_interpolated(self.series_b, frac);
            let tip = match (va, vb) {
                (Some(a), Some(b)) => format!(
                    "CPU {} · GPU {}",
                    self.temp_unit.format_temp(a),
                    self.temp_unit.format_temp(b)
                ),
                (Some(a), None) => format!("CPU {}", self.temp_unit.format_temp(a)),
                (None, Some(b)) => format!("GPU {}", self.temp_unit.format_temp(b)),
                (None, None) => String::new(),
            };
            if !tip.is_empty() {
                let pill_h = 18.0;
                let pill_w = (tip.len() as f32 * 5.6 + 12.0).min(w - 10.0);
                let tx = if px + 10.0 + pill_w > w - 4.0 {
                    (px - pill_w - 8.0).max(4.0)
                } else {
                    px + 8.0
                };
                let ty = ((h - pill_h) * 0.5).clamp(1.0, (h - pill_h - 1.0).max(1.0));
                let pill = Path::rounded_rectangle(
                    Point::new(tx, ty),
                    Size::new(pill_w, pill_h),
                    iced::border::Radius::from(5.0),
                );
                frame.fill(&pill, rgba(p.ground, 0.94));
                frame.stroke(
                    &pill,
                    Stroke::default()
                        .with_color(Color { a: 0.65, ..accent })
                        .with_width(0.95),
                );
                frame.fill_text(canvas::Text {
                    content: tip,
                    position: Point::new(tx + 6.0, ty + 3.0),
                    color: accent_hi,
                    size: iced::Pixels(9.8),
                    ..canvas::Text::default()
                });
            }
        }

        vec![static_geom, frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.position_in(bounds).is_some()
            && (self.series_a.len() >= 2 || self.series_b.len() >= 2)
        {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Lush full-bleed Living-Light instrument area chart used in Overview & Fans cards.
pub struct SparklineCanvas<'a> {
    pub samples: &'a [f32],
    pub min_val: f32,
    pub max_val: f32,
    pub color: u32,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub anim_t: f32,
    pub show_halo: bool,
}

impl<'a> SparklineCanvas<'a> {
    /// Draws with motion: left-to-right draw-in, a glide between samples and a live-dot pulse.
    pub fn moving(self, motion: ChartMotion) -> Moving<Self> {
        Moving {
            inner: self,
            motion,
        }
    }

    fn draw_with(
        &self,
        state: &SparklineState,
        renderer: &Renderer,
        bounds: Rectangle,
        motion: ChartMotion,
    ) -> Vec<Geometry> {
        let w = bounds.width.max(8.0);
        let h = bounds.height.max(8.0);
        let pad_l = if w >= 260.0 { 3.0 } else { 1.5 };
        let pad_r = (w * 0.030).clamp(7.0, 13.0);
        let pad_top = (h * 0.10).clamp(4.0, 10.0);
        let plot_bottom = (h - 1.5).max(pad_top + 4.0);
        let plot_w = (w - pad_l - pad_r).max(6.0);
        let plot_h = (plot_bottom - pad_top).max(4.0);
        let right_x = pad_l + plot_w;
        let stroke_col = resolve_semantic_or_accent(self.color, self.palette, self.accent_override);
        let glow = if !self.show_halo {
            0.0
        } else if self.palette.square_corners {
            0.25
        } else {
            0.88
        };
        let glass = is_aurora_palette(self.palette);
        let scale_h = (h / 48.0).clamp(0.82, 1.65);
        let stroke_w = if glass {
            (1.6 * scale_h.sqrt()).clamp(1.5, 2.1)
        } else {
            (1.85 * scale_h.sqrt()).clamp(1.6, 2.6)
        };
        let head_r = (2.6 * scale_h.sqrt()).clamp(2.2, 3.8);
        let reveal = motion.reveal.clamp(0.0, 1.0);
        // The area wash follows the line in, a beat behind it.
        let fill_k = reveal * reveal;

        // Value → y mapping: steady readings sit in the mid-band, wide excursions span the
        // full height. Min/max/peak_idx are cached in `GlideTracker` and only recomputed when
        // the sample slice actually changes.
        let n = self.samples.len();
        let (sample_key, growing, s_min, s_max, peak_idx) =
            state.glide.observe_stats(self.samples);
        let raw_range = if n >= 2 { (s_max - s_min).max(0.0) } else { 0.0 };
        let eff_min = self.min_val.min(s_min);
        let eff_max = self.max_val.max(s_max);
        let global_span = (eff_max - eff_min).max(1.0);
        let wide_excursion = raw_range / global_span >= 0.22;
        let global_mid_norm =
            (((s_min + s_max) * 0.5 - eff_min) / global_span).clamp(0.0, 1.0);
        let visual_center = 0.40 + global_mid_norm * 0.34;
        let local_span = raw_range.max(global_span * 0.12).max(2.5);
        let local_mid = (s_min + s_max) * 0.5;
        let inv_raw_range = 1.0 / raw_range.max(1.0);
        let inv_local_span = 1.0 / local_span;
        let map_val_y = |v: f32| -> f32 {
            let norm = if wide_excursion {
                0.08 + ((v - s_min) * inv_raw_range).clamp(0.0, 1.0) * 0.82
            } else {
                (visual_center + ((v - local_mid) * inv_local_span) * 0.56).clamp(0.14, 0.88)
            };
            pad_top + (1.0 - norm) * plot_h
        };
        // `map_val_y` decreases monotonically with `v`, so min y is at `s_max`.
        let grad_top = if n >= 2 {
            map_val_y(s_max).min(plot_bottom - 4.0)
        } else {
            plot_bottom - 4.0
        };
        let body_phase = quantize_phase(motion.phase, n, plot_w);

        let build_full_layout = || -> Option<(Vec<Point>, Point)> {
            if n < 2 || reveal <= 0.001 {
                return None;
            }
            let ys: Vec<f32> = self.samples.iter().map(|&v| map_val_y(v)).collect();
            layout_live_series(&ys, pad_l, plot_w, motion.phase, body_phase, growing, reveal)
        };

        let draw_grid = |frame: &mut Frame| {
            // Soft ambient radial wash in the bottom-right corner when halos are enabled
            if self.show_halo && !self.palette.square_corners && w >= 48.0 && h >= 22.0 {
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.83, h * 0.86),
                    w.min(h * 2.4) * 0.64,
                    stroke_col,
                    if self.palette.is_light { 0.065 } else { 0.13 },
                    5,
                );
            }

            // Two subtle reference gridlines (25% and 75% height) + quiet baseline
            let dotted_col = if self.palette.is_light {
                Color::from_rgba(0.12, 0.12, 0.10, 0.11)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.075)
            };
            let base_col = if self.palette.is_light {
                Color::from_rgba(0.12, 0.12, 0.10, 0.10)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.06)
            };
            if plot_h >= 18.0 {
                for frac in [0.25_f32, 0.75] {
                    let gy = pad_top + plot_h * frac;
                    if glass {
                        // Glass: whisper-quiet solid light hairlines instead of dotted guides.
                        frame.stroke(
                            &Path::line(Point::new(pad_l, gy), Point::new(right_x, gy)),
                            Stroke::default().with_color(glass_fill(0.05)).with_width(1.0),
                        );
                    } else {
                        draw_dotted_guide(frame, pad_l, right_x, gy, dotted_col);
                    }
                }
            }
            frame.stroke(
                &Path::line(Point::new(pad_l, plot_bottom), Point::new(right_x, plot_bottom)),
                Stroke::default()
                    .with_color(if glass { glass_fill(0.09) } else { base_col })
                    .with_width(1.0),
            );
        };

        let wash = || {
            gradient::Linear::new(Point::new(0.0, grad_top), Point::new(0.0, plot_bottom))
                .add_stop(
                    0.0,
                    Color {
                        a: if glass { 0.24 } else { 0.26 } * fill_k,
                        ..stroke_col
                    },
                )
                .add_stop(
                    0.38,
                    Color {
                        a: if glass { 0.075 } else { 0.15 } * fill_k,
                        ..stroke_col
                    },
                )
                .add_stop(
                    0.74,
                    Color {
                        a: if glass { 0.012 } else { 0.055 } * fill_k,
                        ..stroke_col
                    },
                )
                .add_stop(1.0, Color { a: 0.0, ..stroke_col })
        };
        let main_style = || {
            if glass {
                // Glass: the trace fades in from the past (left) and brightens toward "now".
                let trace = gradient::Linear::new(Point::new(pad_l, 0.0), Point::new(right_x, 0.0))
                    .add_stop(0.0, Color { a: 0.30, ..stroke_col })
                    .add_stop(0.30, stroke_col)
                    .add_stop(1.0, mix_color(stroke_col, Color::WHITE, 0.22));
                canvas::Style::Gradient(Gradient::Linear(trace))
            } else {
                canvas::Style::Solid(stroke_col)
            }
        };

        // Area wash, halo and main stroke through `pts`. `split` marks a body that a separate
        // tail continues: its halo then ends square so the joint never doubles up.
        let draw_series = |frame: &mut Frame, pts: &[Point], split: bool| {
            if pts.len() < 2 {
                return;
            }
            let curve = if fill_k > 0.004 {
                let (area, curve) = build_smooth_area_and_stroke(pts, plot_bottom);
                frame.fill(&area, Fill::from(Gradient::Linear(wash())));
                curve
            } else {
                build_smooth_curve_path(pts, None)
            };
            if glass && glow <= 0.05 {
                // A single soft halo keeps the line luminous on glass without the full bloom.
                frame.stroke(
                    &curve,
                    Stroke {
                        style: canvas::Style::Solid(Color { a: 0.14, ..stroke_col }),
                        width: stroke_w * 3.2,
                        line_cap: if split { LineCap::Butt } else { LineCap::Round },
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }
            if glow > 0.05 {
                let bloom_cap = if split { LineCap::Butt } else { LineCap::Round };
                for &(bw, ba) in &[
                    (9.5 * scale_h.sqrt(), 0.055_f32),
                    (5.2 * scale_h.sqrt(), 0.12),
                    (3.0 * scale_h.sqrt(), 0.22),
                ] {
                    frame.stroke(
                        &curve,
                        Stroke {
                            style: canvas::Style::Solid(Color {
                                a: (ba * glow).clamp(0.0, 0.42),
                                ..stroke_col
                            }),
                            width: bw,
                            line_cap: bloom_cap,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        },
                    );
                }
            }
            frame.stroke(
                &curve,
                Stroke {
                    style: main_style(),
                    width: stroke_w,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
            );
            if glow > 0.05 && !self.palette.is_light {
                frame.stroke(
                    &curve,
                    Stroke {
                        style: canvas::Style::Solid(Color::from_rgba(1.0, 1.0, 1.0, 0.34 * glow)),
                        width: (0.85 * scale_h.sqrt()).clamp(0.75, 1.25),
                        line_cap: if split { LineCap::Butt } else { LineCap::Round },
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }

            // Subtle peak marker on the highest reading (glass skips a peak sitting on the
            // faded left edge), once the line has drawn past it.
            if raw_range > 1.5
                && peak_idx + 1 < n
                && peak_idx < pts.len()
                && !(glass && peak_idx == 0)
            {
                let peak_pt = pts[peak_idx];
                if (right_x - peak_pt.x).abs() > 9.0 {
                    let peak_r = (2.1 * scale_h.sqrt()).clamp(1.8, 3.2);
                    if glow > 0.05 {
                        fill_radial_glow(frame, peak_pt, peak_r * 3.4, stroke_col, 0.32 * glow, 4);
                    }
                    frame.stroke(
                        &Path::circle(peak_pt, peak_r + 1.3),
                        Stroke::default()
                            .with_color(Color { a: 0.52, ..stroke_col })
                            .with_width(0.95),
                    );
                    frame.fill(
                        &Path::circle(peak_pt, peak_r * 0.82),
                        mix_color(stroke_col, Color::WHITE, 0.62),
                    );
                }
            }
        };

        let draw_head = |frame: &mut Frame, head: Point| {
            if glow > 0.05 {
                let pulse = 0.5 + 0.5 * (self.anim_t * 2.6).sin();
                fill_radial_glow(
                    frame,
                    head,
                    (11.5 * scale_h.sqrt()).clamp(9.0, 18.0),
                    stroke_col,
                    0.56 * glow,
                    5,
                );
                // Outer breathing halo ring
                frame.stroke(
                    &Path::circle(head, head_r * (2.25 + 0.42 * pulse)),
                    Stroke::default()
                        .with_color(Color {
                            a: (0.34 - 0.14 * pulse) * glow,
                            ..stroke_col
                        })
                        .with_width(0.95),
                );
                // Mid crisp concentric ring
                frame.stroke(
                    &Path::circle(head, head_r * 1.52),
                    Stroke::default()
                        .with_color(Color {
                            a: 0.65 * glow,
                            ..mix_color(stroke_col, Color::WHITE, 0.35)
                        })
                        .with_width(1.05),
                );
            } else if let Some(t) = motion.pulse {
                draw_live_pulse(frame, head, head_r, stroke_col, t, motion.phase);
            }
            if glass && glow <= 0.05 {
                // Glass live head: faint accent halo ring around a bright white-hot core.
                frame.fill(&Path::circle(head, head_r * 2.4), Color { a: 0.16, ..stroke_col });
                frame.stroke(
                    &Path::circle(head, head_r * 1.55),
                    Stroke::default()
                        .with_color(Color { a: 0.55, ..stroke_col })
                        .with_width(1.0),
                );
            }
            frame.fill(
                &Path::circle(head, head_r),
                if (glow > 0.05 || glass) && !self.palette.is_light {
                    mix_color(stroke_col, Color::WHITE, 0.78)
                } else {
                    stroke_col
                },
            );
        };

        let draw_flat = |frame: &mut Frame| {
            let flat_y = pad_top + plot_h * 0.54;
            let end_x = pad_l + plot_w * reveal;
            if end_x > pad_l + 0.5 {
                frame.stroke(
                    &Path::line(Point::new(pad_l, flat_y), Point::new(end_x, flat_y)),
                    Stroke::default()
                        .with_color(rgba(self.palette.line, 0.5))
                        .with_width(1.2),
                );
                frame.fill(&Path::circle(Point::new(end_x, flat_y), 2.5), stroke_col);
            }
        };

        let mut style_hasher = DefaultHasher::new();
        ((w * 2.0).round() as i32).hash(&mut style_hasher);
        ((h * 2.0).round() as i32).hash(&mut style_hasher);
        hash_palette_visuals(self.palette, &mut style_hasher);
        self.show_halo.hash(&mut style_hasher);
        self.color.hash(&mut style_hasher);
        self.accent_override.hash(&mut style_hasher);
        let grid_key = style_hasher.finish();
        let style_key = grid_key;

        if state.grid_key.get() != grid_key {
            state.grid.clear();
            state.grid_key.set(grid_key);
        }
        let grid_geom = state.grid.draw(renderer, bounds.size(), draw_grid);

        // Body: everything but the newest segment. `ys` and `layout_live_series` are computed
        // lazily ONLY on cache miss (zero per-frame Vec allocs on cache hit!).
        let mut body_hasher = DefaultHasher::new();
        style_key.hash(&mut body_hasher);
        sample_key.hash(&mut body_hasher);
        self.min_val.to_bits().hash(&mut body_hasher);
        self.max_val.to_bits().hash(&mut body_hasher);
        body_phase.to_bits().hash(&mut body_hasher);
        growing.hash(&mut body_hasher);
        reveal.to_bits().hash(&mut body_hasher);
        let body_key = body_hasher.finish();
        let mut full_layout: Option<Option<(Vec<Point>, Point)>> = None;
        if state.body_key.get() != body_key {
            state.body.clear();
            state.body_key.set(body_key);
        }
        let body_geom = state.body.draw(renderer, bounds.size(), |frame| {
            if n >= 2 {
                let layout = full_layout.get_or_insert_with(build_full_layout);
                if let Some((body, _)) = layout {
                    draw_series(frame, body, true);
                }
            } else {
                draw_flat(frame);
            }
        });

        // Tail + live head (plus occasional halo shimmer): O(1) tail lookup when `reveal >= 0.999`
        // so gliding and pulsing frames allocate ZERO Vecs!
        let pulse_q = motion.pulse.map(|t| {
            (
                (breath(t) * 48.0).round() as i32,
                sample_ripple(motion.phase).map(|(s, a)| ((s * 32.0) as i32, (a * 32.0) as i32)),
            )
        });
        let shimmer_cycle = (self.anim_t * 0.16).fract();
        let halo_q = (glow > 0.05).then(|| {
            let pulse = ((0.5 + 0.5 * (self.anim_t * 2.6).sin()) * 32.0).round() as i32;
            let shimmer = (shimmer_cycle < 0.30 && plot_w > 32.0)
                .then(|| ((shimmer_cycle / 0.30) * 48.0).round() as i32);
            (pulse, shimmer)
        });
        let fast_tail = if reveal >= 0.999 {
            live_series_tail_fast(
                n,
                |i| map_val_y(self.samples[i]),
                pad_l,
                plot_w,
                motion.phase,
                body_phase,
                growing,
            )
        } else {
            None
        };
        let mut head_hasher = DefaultHasher::new();
        style_key.hash(&mut head_hasher);
        pulse_q.hash(&mut head_hasher);
        halo_q.hash(&mut head_hasher);
        if halo_q.is_some_and(|(_, sh)| sh.is_some()) {
            sample_key.hash(&mut head_hasher);
        }
        ((fill_k * 200.0).round() as i32).hash(&mut head_hasher);
        if let Some((tail_pts, tail_cnt, head)) = fast_tail {
            for pt in tail_pts[..tail_cnt].iter().chain(std::iter::once(&head)) {
                ((pt.x * 4.0).round() as i32).hash(&mut head_hasher);
                ((pt.y * 4.0).round() as i32).hash(&mut head_hasher);
            }
        } else if reveal > 0.001 && n >= 2 {
            let layout = full_layout.get_or_insert_with(build_full_layout);
            if let Some((body, head)) = layout {
                for pt in body.iter().rev().take(2).chain(std::iter::once(&*head)) {
                    ((pt.x * 4.0).round() as i32).hash(&mut head_hasher);
                    ((pt.y * 4.0).round() as i32).hash(&mut head_hasher);
                }
            }
        }
        let head_key = head_hasher.finish();
        if state.head_key.get() != head_key {
            state.head.clear();
            state.head_key.set(head_key);
        }
        let head_geom = state.head.draw(renderer, bounds.size(), |frame| {
            if n < 2 || reveal <= 0.001 {
                return;
            }
            let (tail_slice_buf, tail_cnt, head) = if let Some((buf, cnt, h)) = fast_tail {
                (buf, cnt, h)
            } else {
                let layout = full_layout.get_or_insert_with(build_full_layout);
                let Some((body, h)) = layout else {
                    return;
                };
                let mut buf = [Point::ORIGIN; 2];
                let cnt = body.len().min(2);
                for (dst, src) in buf[..cnt].iter_mut().zip(&body[body.len() - cnt..]) {
                    *dst = *src;
                }
                (buf, cnt, *h)
            };
            let tail_body = &tail_slice_buf[..tail_cnt];
            if fill_k > 0.004
                && let Some(area) = live_tail_path(tail_body, head, Some(plot_bottom))
            {
                frame.fill(&area, Fill::from(Gradient::Linear(wash())));
            }
            if let Some(tail) = live_tail_path(tail_body, head, None) {
                if glass && glow <= 0.05 {
                    frame.stroke(
                        &tail,
                        Stroke {
                            style: canvas::Style::Solid(Color { a: 0.14, ..stroke_col }),
                            width: stroke_w * 3.2,
                            line_cap: LineCap::Butt,
                            ..Stroke::default()
                        },
                    );
                }
                if glow > 0.05 {
                    for &(bw, ba) in &[
                        (9.5 * scale_h.sqrt(), 0.055_f32),
                        (5.2 * scale_h.sqrt(), 0.12),
                        (3.0 * scale_h.sqrt(), 0.22),
                    ] {
                        frame.stroke(
                            &tail,
                            Stroke {
                                style: canvas::Style::Solid(Color {
                                    a: (ba * glow).clamp(0.0, 0.42),
                                    ..stroke_col
                                }),
                                width: bw,
                                line_cap: LineCap::Butt,
                                line_join: LineJoin::Round,
                                ..Stroke::default()
                            },
                        );
                    }
                }
                frame.stroke(
                    &tail,
                    Stroke {
                        style: main_style(),
                        width: stroke_w,
                        line_cap: LineCap::Butt,
                        ..Stroke::default()
                    },
                );
                if glow > 0.05 && !self.palette.is_light {
                    frame.stroke(
                        &tail,
                        Stroke {
                            style: canvas::Style::Solid(Color::from_rgba(
                                1.0,
                                1.0,
                                1.0,
                                0.34 * glow,
                            )),
                            width: (0.85 * scale_h.sqrt()).clamp(0.75, 1.25),
                            line_cap: LineCap::Butt,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        },
                    );
                }
            }
            // Periodic traveling shimmer glint along the curve (only during the 30% sweep window)
            if glow > 0.05 && plot_w > 32.0 && shimmer_cycle < 0.30 {
                let layout = full_layout.get_or_insert_with(build_full_layout);
                if let Some((body, h)) = layout {
                    let mut pts = Vec::with_capacity(body.len() + 1);
                    pts.extend_from_slice(body);
                    pts.push(*h);
                    if pts.len() >= 2 {
                        let curve = build_smooth_curve_path(&pts, None);
                        let sh = shimmer_cycle / 0.30;
                        let centre = pad_l + plot_w * (-0.08 + 1.16 * sh);
                        let band = (plot_w * 0.18).max(34.0);
                        let sweep = gradient::Linear::new(
                            Point::new(centre - band, 0.0),
                            Point::new(centre + band, 0.0),
                        )
                        .add_stop(0.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0))
                        .add_stop(0.5, Color::from_rgba(1.0, 1.0, 1.0, 0.48 * glow))
                        .add_stop(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0));
                        frame.stroke(
                            &curve,
                            Stroke {
                                style: canvas::Style::Gradient(Gradient::Linear(sweep)),
                                width: stroke_w + 0.8,
                                line_cap: LineCap::Round,
                                line_join: LineJoin::Round,
                                ..Stroke::default()
                            },
                        );
                    }
                }
            }
            draw_head(frame, head);
        });

        vec![grid_geom, body_geom, head_geom]
    }
}

impl<'a, Message> canvas::Program<Message> for SparklineCanvas<'a> {
    type State = SparklineState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.draw_with(state, renderer, bounds, ChartMotion::SETTLED)
    }
}

impl<'a, Message> canvas::Program<Message> for Moving<SparklineCanvas<'a>> {
    type State = SparklineState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.inner.draw_with(state, renderer, bounds, self.motion)
    }
}

/// Precision multi-ring 270° tachometer dial scaling dynamically to 92% of bounds with
/// 28 radial precision ticks, glowing primary C-arc, tip jewel, concentric inner hairline,
/// soft 8% radial core glow, and live readout on medium/large dials.
pub struct RingGaugeCanvas {
    pub face: GaugeFace,
    pub percent: f32,
    pub accent: u32,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub show_halo: bool,
}

/// Alias for `RingGaugeCanvas` used by responsive Overview `Gauge` tiles.
#[allow(dead_code)]
pub type RadialGaugeCanvas = RingGaugeCanvas;

/// The tile already prints its reading and unit. Put a hardware symbol in
/// the dial instead of repeating the value as a (sometimes unrelated) percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GaugeFace {
    Processor,
    Graphics,
    Meter,
}

pub(crate) fn draw_gauge_face(frame: &mut Frame, center: Point, size: f32, face: GaugeFace, ink: Color) {
    let k = size / 100.0;
    let at = |x: f32, y: f32| Point::new(center.x + x * k, center.y + y * k);
    let line = Stroke::default()
        .with_width((1.5 * k).max(1.0))
        .with_line_cap(LineCap::Round)
        .with_color(ink);
    let shape = Path::new(|b| match face {
        GaugeFace::Processor => {
            for r in [10.0, 5.0] {
                b.rounded_rectangle(
                    at(-r, -r),
                    Size::new(2.0 * r * k, 2.0 * r * k),
                    (2.0 * k).into(),
                );
            }
            for side in [-1.0, 1.0] {
                for pin in [-5.0, 0.0, 5.0] {
                    b.move_to(at(pin, 10.0 * side));
                    b.line_to(at(pin, 13.0 * side));
                    b.move_to(at(10.0 * side, pin));
                    b.line_to(at(13.0 * side, pin));
                }
            }
        }
        GaugeFace::Graphics => {
            b.rounded_rectangle(
                at(-13.0, -8.0),
                Size::new(26.0 * k, 15.0 * k),
                (2.0 * k).into(),
            );
            b.move_to(at(-16.0, -11.0));
            b.line_to(at(-13.0, -11.0));
            b.line_to(at(-13.0, 10.0));
            for x in [-6.0, 6.0] {
                b.move_to(at(x + 4.0, -0.5));
                b.circle(at(x, -0.5), 4.0 * k);
            }
            b.move_to(at(-7.0, 10.0));
            b.line_to(at(4.0, 10.0));
        }
        GaugeFace::Meter => {
            b.move_to(at(-14.0, 1.0));
            for (x, y) in [
                (-7.0, 1.0),
                (-3.0, -10.0),
                (3.0, 10.0),
                (7.0, 1.0),
                (14.0, 1.0),
            ] {
                b.line_to(at(x, y));
            }
        }
    });
    frame.stroke(&shape, line);
}

/// Build all graduations in one path. The track and the hardware mark stay
/// cached while the short arc follows incoming samples.
fn draw_glass_dial(frame: &mut Frame, bounds: Rectangle, face: GaugeFace, ink: Color) {
    let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
    let size = bounds.width.min(bounds.height);
    let ticks = Path::new(|b| {
        for i in 0..=40 {
            let (s, c) = (PI * (0.75 + 1.5 * i as f32 / 40.0)).sin_cos();
            let inner = if i % 5 == 0 { 0.415 } else { 0.445 };
            b.move_to(Point::new(
                center.x + c * size * inner,
                center.y + s * size * inner,
            ));
            b.line_to(Point::new(
                center.x + c * size * 0.47,
                center.y + s * size * 0.47,
            ));
        }
    });
    frame.stroke(
        &ticks,
        Stroke::default()
            .with_width(1.2)
            .with_color(glass_fill(0.35)),
    );
    draw_glass_arc(frame, bounds, 100.0, glass_fill(0.105));
    draw_gauge_face(frame, center, size, face, ink);
}

fn draw_glass_arc(frame: &mut Frame, bounds: Rectangle, percent: f32, color: Color) {
    let size = bounds.width.min(bounds.height);
    let arc = Path::new(|b| {
        b.arc(Arc {
            center: Point::new(bounds.width * 0.5, bounds.height * 0.5),
            radius: size * 0.34,
            start_angle: iced::Radians(0.75 * PI),
            end_angle: iced::Radians(PI * (0.75 + 1.5 * percent / 100.0)),
        })
    });
    frame.stroke(
        &arc,
        Stroke::default()
            .with_width((size * 0.066).clamp(3.0, 10.0))
            .with_line_cap(LineCap::Round)
            .with_color(color),
    );
}

impl<Message> canvas::Program<Message> for RingGaugeCanvas {
    type State = RingGaugeState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.draw_with(state, renderer, bounds, 0.0)
    }
}

impl<Message> canvas::Program<Message> for Moving<RingGaugeCanvas> {
    type State = RingGaugeState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.inner
            .draw_with(state, renderer, bounds, self.motion.overshoot)
    }
}

impl RingGaugeCanvas {
    /// Draws with motion: `ChartMotion::overshoot` carries the arc past the reading while
    /// the entrance sweep settles; the reading itself never overshoots.
    pub fn moving(self, motion: ChartMotion) -> Moving<Self> {
        Moving {
            inner: self,
            motion,
        }
    }

    fn draw_with(
        &self,
        state: &RingGaugeState,
        renderer: &Renderer,
        bounds: Rectangle,
        overshoot: f32,
    ) -> Vec<Geometry> {
        let val_pct = self.percent.clamp(0.0, 100.0);
        let val_int = val_pct.round() as u8;
        let arc_percent = (self.percent + overshoot).clamp(0.0, 100.0);
        // 0.5% arc quantization (~1.35° on 270°): smooth while cutting tween re-tessellations.
        let arc_half_pct = (arc_percent * 2.0).round() as i32;
        let arc_q = arc_half_pct as f32 * 0.5;
        let pal_key = PaletteVisualsKey::from_palette(self.palette);
        let w_half = (bounds.width * 2.0).round() as i32;
        let h_half = (bounds.height * 2.0).round() as i32;

        let skey = RingStaticKey {
            face: self.face,
            w_half,
            h_half,
            accent: self.accent,
            show_halo: self.show_halo,
            accent_override: self.accent_override,
            palette: pal_key,
        };
        let akey = RingArcKey {
            static_key: skey,
            arc_half_pct,
        };
        let tkey = RingTextKey {
            w_half,
            h_half,
            val_int,
            accent: self.accent,
            accent_override: self.accent_override,
            palette: pal_key,
        };

        let glass = is_aurora_palette(self.palette);
        let col = resolve_semantic_or_accent(self.accent, self.palette, self.accent_override);

        // Layer 1 (STATIC CACHED): lens/core glow, unlit ticks, background track, "Active" label
        if state.static_key.get() != Some(skey) {
            state.static_cache.clear();
            state.static_key.set(Some(skey));
        }
        let static_geom = state.static_cache.draw(renderer, bounds.size(), |frame| {
            if glass {
                draw_glass_dial(frame, bounds, self.face, rgb(self.palette.ink_2));
                return;
            }
            let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
            let size = bounds.width.min(bounds.height).max(28.0);
            let outer_r = size * 0.46;
            let start = 135.0_f32.to_radians();
            let sweep = 270.0_f32.to_radians();
            let firefly = is_firefly_palette(self.palette);
            let cap = if self.palette.square_corners {
                LineCap::Butt
            } else {
                LineCap::Round
            };
            const TICKS: usize = 28;
            let show_ticks = size >= 44.0;
            let tick_major_len = if show_ticks {
                (size * 0.052).clamp(2.6, 7.6)
            } else {
                0.0
            };
            let tick_minor_len = (size * 0.034).clamp(1.8, 5.0);
            let unlit_tick_col = if firefly {
                Color::from_rgba8(138, 122, 162, 0.28)
            } else if self.palette.is_light {
                Color::from_rgba(0.12, 0.12, 0.10, 0.16)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.14)
            };
            if show_ticks {
                let minor_w = (size * 0.0095).clamp(0.85, 1.55);
                let major_w = (size * 0.0135).clamp(1.15, 2.2);
                let minor_ticks = Path::new(|b| {
                    for i in 0..TICKS {
                        if i % 9 == 0 {
                            continue;
                        }
                        let tf = i as f32 / (TICKS - 1) as f32;
                        let (sa, ca) = (start + sweep * tf).sin_cos();
                        let t_len = if i % 3 == 0 {
                            (tick_minor_len + tick_major_len) * 0.5
                        } else {
                            tick_minor_len
                        };
                        b.move_to(Point::new(
                            center.x + ca * (outer_r - t_len),
                            center.y + sa * (outer_r - t_len),
                        ));
                        b.line_to(Point::new(center.x + ca * outer_r, center.y + sa * outer_r));
                    }
                });
                let major_ticks = Path::new(|b| {
                    for i in (0..TICKS).step_by(9) {
                        let tf = i as f32 / (TICKS - 1) as f32;
                        let (sa, ca) = (start + sweep * tf).sin_cos();
                        b.move_to(Point::new(
                            center.x + ca * (outer_r - tick_major_len),
                            center.y + sa * (outer_r - tick_major_len),
                        ));
                        b.line_to(Point::new(center.x + ca * outer_r, center.y + sa * outer_r));
                    }
                });
                frame.stroke(
                    &minor_ticks,
                    Stroke::default()
                        .with_color(unlit_tick_col)
                        .with_width(minor_w)
                        .with_line_cap(LineCap::Round),
                );
                frame.stroke(
                    &major_ticks,
                    Stroke::default()
                        .with_color(Color {
                            a: (unlit_tick_col.a * 1.45).min(0.48),
                            ..unlit_tick_col
                        })
                        .with_width(major_w)
                        .with_line_cap(LineCap::Round),
                );
            }

            let ring_gap = if show_ticks {
                (size * 0.030).clamp(2.0, 4.6)
            } else {
                1.5
            };
            let stroke_w = (size * 0.058).clamp(4.4, 9.0);
            let radius = (outer_r - tick_major_len - ring_gap - stroke_w * 0.5).max(8.0);
            let inner_gap = (size * 0.044).clamp(2.6, 6.4);
            let inner_r = (radius - stroke_w * 0.5 - inner_gap).max(4.0);
            if self.show_halo && !self.palette.square_corners && inner_r >= 10.0 {
                fill_radial_glow(frame, center, inner_r * 1.04, col, 0.085, 5);
            }
            if inner_r >= 14.0 {
                let inner_arc = Path::new(|b| {
                    b.arc(Arc {
                        center,
                        radius: inner_r,
                        start_angle: iced::Radians(start),
                        end_angle: iced::Radians(start + sweep),
                    });
                });
                let hair_col = if self.palette.is_light {
                    Color::from_rgba(0.12, 0.12, 0.10, 0.14)
                } else {
                    Color {
                        a: 0.18,
                        ..mix_color(rgb(self.palette.ink_3), col, 0.35)
                    }
                };
                frame.stroke(
                    &inner_arc,
                    Stroke::default()
                        .with_color(hair_col)
                        .with_width(1.0)
                        .with_line_cap(LineCap::Round),
                );
            }
            let track_col = if firefly {
                Color::from_rgba8(64, 54, 86, 0.78)
            } else if self.palette.is_light {
                Color::from_rgba(0.12, 0.12, 0.10, 0.12)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.10)
            };
            let track = Path::new(|b| {
                b.arc(Arc {
                    center,
                    radius,
                    start_angle: iced::Radians(start),
                    end_angle: iced::Radians(start + sweep),
                });
            });
            frame.stroke(
                &track,
                Stroke::default()
                    .with_color(track_col)
                    .with_width(stroke_w)
                    .with_line_cap(cap),
            );
            if (outer_r >= 50.0 || radius >= 54.0) && inner_r >= 26.0 {
                frame.fill_text(canvas::Text {
                    content: "Active".to_string(),
                    position: Point::new(center.x, center.y + inner_r * 0.54),
                    color: rgba(self.palette.ink_3, 0.68),
                    size: iced::Pixels((inner_r * 0.22).clamp(8.0, 10.5)),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        });

        // Layer 2 (ARC CACHED): lit ticks + active C-arc + tip jewel
        if state.arc_key.get() != Some(akey) {
            state.arc_cache.clear();
            state.arc_key.set(Some(akey));
        }
        let arc_geom = state.arc_cache.draw(renderer, bounds.size(), |frame| {
            if arc_q <= 0.0 {
                return;
            }
            if glass {
                draw_glass_arc(frame, bounds, arc_q, col);
                return;
            }
            let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
            let size = bounds.width.min(bounds.height).max(28.0);
            let outer_r = size * 0.46;
            let start = 135.0_f32.to_radians();
            let sweep = 270.0_f32.to_radians();
            let col_hi =
                mix_color(col, Color::WHITE, if self.palette.is_light { 0.08 } else { 0.34 });
            let glow = if !self.show_halo {
                0.0
            } else if self.palette.square_corners {
                0.18
            } else {
                0.90
            };
            let cap = if self.palette.square_corners {
                LineCap::Butt
            } else {
                LineCap::Round
            };
            let val_frac = (arc_q / 100.0).clamp(0.0, 1.0);
            const TICKS: usize = 28;
            let show_ticks = size >= 44.0;
            let tick_major_len = if show_ticks {
                (size * 0.052).clamp(2.6, 7.6)
            } else {
                0.0
            };
            let tick_minor_len = (size * 0.034).clamp(1.8, 5.0);
            if show_ticks && arc_q > 0.35 {
                for i in 0..TICKS {
                    let tf = i as f32 / (TICKS - 1) as f32;
                    if tf > val_frac + 0.008 {
                        break;
                    }
                    let (sa, ca) = (start + sweep * tf).sin_cos();
                    let is_major = i % 9 == 0;
                    let t_len = if is_major {
                        tick_major_len
                    } else if i % 3 == 0 {
                        (tick_minor_len + tick_major_len) * 0.5
                    } else {
                        tick_minor_len
                    };
                    let p_out = Point::new(center.x + ca * outer_r, center.y + sa * outer_r);
                    let p_in = Point::new(
                        center.x + ca * (outer_r - t_len),
                        center.y + sa * (outer_r - t_len),
                    );
                    let tick_w = if is_major {
                        (size * 0.0135).clamp(1.15, 2.2)
                    } else {
                        (size * 0.0095).clamp(0.85, 1.55)
                    };
                    if glow > 0.2 && size >= 84.0 && (is_major || i % 3 == 0) {
                        frame.stroke(
                            &Path::line(p_in, p_out),
                            Stroke::default()
                                .with_color(Color {
                                    a: 0.22 * glow,
                                    ..col
                                })
                                .with_width(tick_w * 2.4)
                                .with_line_cap(LineCap::Round),
                        );
                    }
                    let lit_col = if is_major {
                        col_hi
                    } else {
                        mix_color(col, col_hi, tf * 0.7)
                    };
                    frame.stroke(
                        &Path::line(p_in, p_out),
                        Stroke::default()
                            .with_color(lit_col)
                            .with_width(tick_w)
                            .with_line_cap(LineCap::Round),
                    );
                }
            }

            let ring_gap = if show_ticks {
                (size * 0.030).clamp(2.0, 4.6)
            } else {
                1.5
            };
            let stroke_w = (size * 0.058).clamp(4.4, 9.0);
            let radius = (outer_r - tick_major_len - ring_gap - stroke_w * 0.5).max(8.0);
            let arc_frac = val_frac;
            let end = start + sweep * arc_frac;
            let active_arc = Path::new(|b| {
                b.arc(Arc {
                    center,
                    radius,
                    start_angle: iced::Radians(start),
                    end_angle: iced::Radians(end),
                });
            });
            if glow > 0.05 {
                frame.stroke(
                    &active_arc,
                    Stroke::default()
                        .with_color(Color {
                            a: 0.10 * glow,
                            ..col
                        })
                        .with_width(stroke_w * 2.55)
                        .with_line_cap(cap),
                );
                frame.stroke(
                    &active_arc,
                    Stroke::default()
                        .with_color(Color {
                            a: 0.22 * glow,
                            ..col
                        })
                        .with_width(stroke_w * 1.62)
                        .with_line_cap(cap),
                );
            }
            let (ss, sc) = start.sin_cos();
            let (es, ec) = end.sin_cos();
            let start_pt = Point::new(center.x + sc * radius, center.y + ss * radius);
            let tip_pt = Point::new(center.x + ec * radius, center.y + es * radius);
            let arc_grad = gradient::Linear::new(
                start_pt,
                if (tip_pt.x - start_pt.x).hypot(tip_pt.y - start_pt.y) > 4.0 {
                    tip_pt
                } else {
                    Point::new(center.x + radius, center.y - radius)
                },
            )
            .add_stop(0.0, mix_color(col, rgb(self.palette.ground), 0.10))
            .add_stop(0.55, col)
            .add_stop(1.0, col_hi);
            frame.stroke(
                &active_arc,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(arc_grad)),
                    width: stroke_w,
                    line_cap: cap,
                    ..Stroke::default()
                },
            );
            if glow > 0.05 && !self.palette.is_light && arc_frac > 0.05 {
                frame.stroke(
                    &active_arc,
                    Stroke::default()
                        .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.28 * glow))
                        .with_width((stroke_w * 0.20).clamp(0.9, 1.8))
                        .with_line_cap(cap),
                );
            }
            if !self.palette.square_corners {
                if glow > 0.05 {
                    fill_radial_glow(
                        frame,
                        tip_pt,
                        stroke_w * 1.75,
                        col_hi,
                        0.48 * glow,
                        4,
                    );
                }
                frame.fill(
                    &Path::circle(tip_pt, (stroke_w * 0.36).clamp(1.8, 3.6)),
                    if glow > 0.05 {
                        mix_color(col_hi, Color::WHITE, 0.72)
                    } else {
                        col_hi
                    },
                );
            }
        });

        if glass {
            return vec![static_geom, arc_geom];
        }

        // Layer 3 (TEXT CACHED BY INTEGER %): overshoot frames never re-shape cosmic-text!
        if state.text_key.get() != Some(tkey) {
            state.text_cache.clear();
            state.text_key.set(Some(tkey));
        }
        let text_geom = state.text_cache.draw(renderer, bounds.size(), |frame| {
            let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
            let size = bounds.width.min(bounds.height).max(28.0);
            let outer_r = size * 0.46;
            let show_ticks = size >= 44.0;
            let tick_major_len = if show_ticks {
                (size * 0.052).clamp(2.6, 7.6)
            } else {
                0.0
            };
            let ring_gap = if show_ticks {
                (size * 0.030).clamp(2.0, 4.6)
            } else {
                1.5
            };
            let stroke_w = (size * 0.058).clamp(4.4, 9.0);
            let radius = (outer_r - tick_major_len - ring_gap - stroke_w * 0.5).max(8.0);
            let inner_gap = (size * 0.044).clamp(2.6, 6.4);
            let inner_r = (radius - stroke_w * 0.5 - inner_gap).max(4.0);
            if outer_r >= 50.0 || radius >= 54.0 {
                let col_hi =
                    mix_color(col, Color::WHITE, if self.palette.is_light { 0.08 } else { 0.34 });
                let pct_font_sz = (inner_r * 0.50).clamp(13.5, 24.0);
                frame.fill_text(canvas::Text {
                    content: format!("{val_int}%"),
                    position: Point::new(center.x, center.y - inner_r * 0.05),
                    color: mix_color(rgb(self.palette.ink), col_hi, 0.18),
                    size: iced::Pixels(pct_font_sz),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        });

        vec![static_geom, arc_geom, text_geom]
    }
}

/// Dual-series Living-Light Power Draw chart with cached grid/labels and interactive cursor
/// hover probe (`"CPU 74 W · GPU 112 W"`).
pub struct PowerGraphCanvas<'a> {
    pub cpu_w: &'a [f32],
    pub gpu_w: &'a [f32],
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub anim_t: f32,
    pub show_halo: bool,
}

/// Body of a living-light series without halos (the cached part of a glided graph): area wash,
/// main stroke and the optional peak marker.
#[allow(clippy::too_many_arguments)]
fn draw_plain_series_body(
    frame: &mut Frame,
    body: &[Point],
    total_len: usize,
    peak_idx: usize,
    plot_top: f32,
    plot_bottom: f32,
    plot_w: f32,
    col: Color,
    fill_alpha: f32,
    stroke_w: f32,
    dashed: bool,
    show_peak: bool,
) {
    if body.len() < 2 {
        return;
    }
    let plot_h = (plot_bottom - plot_top).max(12.0);
    let orb_scale = ((plot_h / 54.0).sqrt() * (plot_w / 180.0).clamp(0.75, 1.35).sqrt())
        .clamp(0.82, 1.75);
    let curve = if fill_alpha > 0.005 {
        let (area, curve) = build_smooth_area_and_stroke(body, plot_bottom);
        let wash = gradient::Linear::new(Point::new(0.0, plot_top), Point::new(0.0, plot_bottom))
            .add_stop(0.0, Color { a: fill_alpha, ..col })
            .add_stop(0.58, Color { a: fill_alpha * 0.36, ..col })
            .add_stop(1.0, Color { a: 0.0, ..col });
        frame.fill(&area, Fill::from(Gradient::Linear(wash)));
        curve
    } else {
        build_smooth_curve_path(body, None)
    };
    let mut main_stroke = Stroke {
        style: canvas::Style::Solid(col),
        width: stroke_w,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    if dashed {
        main_stroke.line_dash = LineDash {
            segments: &[5.0, 4.0],
            offset: 0,
        };
    }
    frame.stroke(&curve, main_stroke);

    // Peak marker on the highest reading (never the live head), once drawn past it.
    if show_peak && total_len >= 6 && plot_w >= 165.0 && plot_h >= 40.0
        && peak_idx > 0
        && peak_idx + 1 < total_len
        && peak_idx < body.len()
    {
        let peak_pt = body[peak_idx];
        let peak_r = (2.2 * orb_scale).clamp(1.8, 3.6);
        frame.stroke(
            &Path::circle(peak_pt, peak_r + 1.2),
            Stroke::default()
                .with_color(Color { a: 0.45, ..col })
                .with_width(0.9),
        );
        frame.fill(
            &Path::circle(peak_pt, peak_r * 0.78),
            mix_color(col, Color::WHITE, 0.55),
        );
    }
}

/// Tail and live head of a living-light series without halos (redrawn while it glides).
#[allow(clippy::too_many_arguments)]
fn draw_plain_series_head(
    frame: &mut Frame,
    body: &[Point],
    head: Point,
    plot_top: f32,
    plot_bottom: f32,
    plot_w: f32,
    col: Color,
    fill_alpha: f32,
    stroke_w: f32,
    dashed: bool,
    motion: ChartMotion,
) {
    let plot_h = (plot_bottom - plot_top).max(12.0);
    let orb_scale = ((plot_h / 54.0).sqrt() * (plot_w / 180.0).clamp(0.75, 1.35).sqrt())
        .clamp(0.82, 1.75);
    if fill_alpha > 0.005
        && let Some(area) = live_tail_path(body, head, Some(plot_bottom))
    {
        let wash = gradient::Linear::new(Point::new(0.0, plot_top), Point::new(0.0, plot_bottom))
            .add_stop(0.0, Color { a: fill_alpha, ..col })
            .add_stop(0.58, Color { a: fill_alpha * 0.36, ..col })
            .add_stop(1.0, Color { a: 0.0, ..col });
        frame.fill(&area, Fill::from(Gradient::Linear(wash)));
    }
    if let Some(tail) = live_tail_path(body, head, None) {
        let mut tail_stroke = Stroke {
            style: canvas::Style::Solid(col),
            width: stroke_w,
            line_cap: LineCap::Butt,
            ..Stroke::default()
        };
        if dashed {
            tail_stroke.line_dash = LineDash {
                segments: &[5.0, 4.0],
                offset: 0,
            };
        }
        frame.stroke(&tail, tail_stroke);
    }
    let head_r = (2.6 * orb_scale).clamp(2.2, 4.4);
    if let Some(t) = motion.pulse {
        draw_live_pulse(frame, head, head_r, col, t, motion.phase);
    }
    frame.fill(&Path::circle(head, head_r), col);
}

/// Shared by the plot and its legend, including overridden accents.
pub(crate) fn power_graph_colors(p: DesignPalette, accent: Option<[u8; 3]>) -> (u32, u32) {
    if crate::chapters::is_wind(p) {
        crate::chapters::wind_colors(!p.is_light)
    } else if is_aurora_palette(p) {
        (crate::theme::AURORA_MINT, crate::theme::AURORA_LILAC)
    } else if is_firefly_palette(p) {
        let gpu = accent.map_or(0xd1b9f0, |c| {
            crate::theme::mix_hex(crate::theme::rgb_arr_to_hex(c), 0xd7c3f5, 0.35)
        });
        (0xa5dece, gpu)
    } else {
        (
            accent.map_or(p.brass, crate::theme::rgb_arr_to_hex),
            p.ink_2,
        )
    }
}

// Histories grow independently and skip missing readings. They have no
// timestamps, so a fixed duration would be misleading after launch or gaps.
fn power_history_label(cpu: usize, gpu: usize) -> String {
    match (cpu, gpu) {
        (0, 0) => "Waiting for power data".into(),
        (a, b) if a > 0 && b > 0 && a != b => format!("Samples · CPU {a} / GPU {b}"),
        (a, b) if a.max(b) == 1 => "1 sample".into(),
        (a, b) => format!("{} samples", a.max(b)),
    }
}

pub(crate) fn power_graph_max_watts(peak: f32) -> f32 {
    if !peak.is_finite() || peak <= 250.0 {
        250.0
    } else if peak <= 420.0 {
        420.0
    } else {
        // Dynamic 100 W ceiling tiers with ~8% headroom so 450–1000+ W rigs never clip.
        ((peak * 1.08 / 100.0).ceil() * 100.0).max(500.0)
    }
}

impl<'a> PowerGraphCanvas<'a> {
    /// Draws with motion: both series draw in (GPU a beat after CPU), glide between samples,
    /// and their live heads pulse while ambient motion is allowed.
    pub fn moving(self, motion: ChartMotion) -> Moving<Self> {
        Moving {
            inner: self,
            motion,
        }
    }

    fn draw_with(
        &self,
        state: &PowerGraphState,
        renderer: &Renderer,
        bounds: Rectangle,
        cursor: mouse::Cursor,
        motion: ChartMotion,
    ) -> Vec<Geometry> {
        let p = self.palette;
        let glass = is_aurora_palette(p);
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);
        let w = bounds.width.max(24.0);
        let h = bounds.height.max(24.0);
        let (cpu_key, cpu_growing, _cpu_min, cpu_max, cpu_peak_idx) =
            state.cpu_glide.observe_stats(self.cpu_w);
        let (gpu_key, gpu_growing, _gpu_min, gpu_max, _gpu_peak_idx) =
            state.gpu_glide.observe_stats(self.gpu_w);
        let peak = 250.0_f32
            .max(if self.cpu_w.is_empty() { 0.0 } else { cpu_max })
            .max(if self.gpu_w.is_empty() { 0.0 } else { gpu_max });
        let max_w: f32 = power_graph_max_watts(peak);

        let gutter_r = if w < 210.0 { 44.0 } else { 58.0 };
        let plot_left = 8.0;
        let show_count = h >= 58.0 || (self.cpu_w.is_empty() && self.gpu_w.is_empty());
        let plot_top = 9.0;
        let plot_bottom = (h - if show_count { 17.0 } else { 5.0 }).max(plot_top + 10.0);
        let plot_h = plot_bottom - plot_top;
        let plot_right = (w - gutter_r).max(plot_left + 16.0);
        let span_w = (plot_right - plot_left - 10.0).max(8.0);

        // Layer 1 (CACHED): Well backdrop, dotted reference lines & wattage labels
        let mut hasher = DefaultHasher::new();
        ((w * 2.0).round() as i32).hash(&mut hasher);
        ((h * 2.0).round() as i32).hash(&mut hasher);
        (max_w as u32).hash(&mut hasher);
        self.cpu_w.len().hash(&mut hasher);
        self.gpu_w.len().hash(&mut hasher);
        p.well.hash(&mut hasher);
        p.line.hash(&mut hasher);
        p.ink_3.hash(&mut hasher);
        p.is_light.hash(&mut hasher);
        p.square_corners.hash(&mut hasher);
        let key = hasher.finish();
        if state.static_key.get() != key {
            state.static_cache.clear();
            state.static_key.set(key);
        }

        let static_geom = state.static_cache.draw(renderer, bounds.size(), |frame| {
            let guide_col = if p.is_light {
                Color::from_rgba(0.12, 0.12, 0.10, 0.10)
            } else if glass {
                glass_fill(0.075)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.065)
            };

            // Whisper-quiet solid hairlines matching ref-overview.png (no nested card border!)
            frame.stroke(
                &Path::line(
                    Point::new(plot_left, plot_bottom),
                    Point::new(plot_right, plot_bottom),
                ),
                Stroke::default().with_color(guide_col).with_width(1.0),
            );

            let mid = (max_w * 0.5).round();
            for watts in [mid, max_w.round()] {
                let y = plot_top + (1.0 - watts / max_w) * plot_h;
                frame.stroke(
                    &Path::line(Point::new(plot_left, y), Point::new(plot_right, y)),
                    Stroke::default().with_color(guide_col).with_width(1.0),
                );
                if watts == mid && plot_h < 28.0 {
                    continue;
                }
                frame.fill_text(canvas::Text {
                    content: format!("{watts:.0} W"),
                    position: Point::new(
                        (plot_right + 8.0).min(w - (gutter_r - 6.0)),
                        (y - 6.5).max(1.0),
                    ),
                    color: rgb(p.ink_3),
                    size: iced::Pixels(if w < 210.0 { 9.5 } else { 11.0 }),
                    font: if glass {
                        glass_label_font()
                    } else {
                        iced::Font::default()
                    },
                    ..canvas::Text::default()
                });
            }

            if !show_count {
                return;
            }
            frame.fill_text(canvas::Text {
                content: power_history_label(self.cpu_w.len(), self.gpu_w.len()),
                position: Point::new(plot_left, (h - 14.0).max(2.0)),
                color: rgba(p.ink_3, 0.85),
                size: iced::Pixels(10.5),
                font: if glass {
                    glass_label_font()
                } else {
                    iced::Font::default()
                },
                ..canvas::Text::default()
            });
        });

        let hover_pos = cursor
            .position_in(bounds)
            .filter(|hpos| hpos.x >= plot_left && hpos.x <= plot_left + span_w);

        let (cpu, gpu) = power_graph_colors(p, self.accent_override);
        let (cpu_col, gpu_col) = (rgb(cpu), rgb(gpu));
        let glow = if !self.show_halo {
            0.0
        } else if p.square_corners {
            0.35
        } else {
            1.0
        };
        let scale_h = (plot_h / 72.0).clamp(0.85, 1.75);
        let gpu_stroke_w = (1.75 * scale_h.sqrt()).clamp(1.5, 2.5);
        let cpu_stroke_w = (2.05 * scale_h.sqrt()).clamp(1.8, 3.0);
        let reveal_cpu = motion.reveal.clamp(0.0, 1.0);
        let reveal_gpu = motion.reveal_b.clamp(0.0, 1.0);

        let to_y = |val: f32| plot_top + (1.0 - (val / max_w).clamp(0.0, 1.0)) * plot_h;
        let cpu_n = self.cpu_w.len();
        let gpu_n = self.gpu_w.len();
        let cpu_bph = quantize_phase(motion.phase, cpu_n, span_w);
        let gpu_bph = quantize_phase(motion.phase, gpu_n, span_w);
        let build_series_layout =
            |samples: &[f32], bph: f32, growing: bool, reveal: f32| -> Option<(Vec<Point>, Point)> {
                if samples.len() < 2 || reveal <= 0.001 {
                    return None;
                }
                let ys: Vec<f32> = samples.iter().map(|&v| to_y(v)).collect();
                layout_live_series(&ys, plot_left, span_w, motion.phase, bph, growing, reveal)
            };

        // A lone sample: a flat reference line at its level.
        let draw_singles = |frame: &mut Frame| {
            if self.gpu_w.len() == 1 && reveal_gpu > 0.001 {
                let y = to_y(self.gpu_w[0]);
                let end_x = plot_left + span_w * reveal_gpu;
                frame.stroke(
                    &Path::line(Point::new(plot_left, y), Point::new(end_x, y)),
                    Stroke {
                        style: canvas::Style::Solid(Color { a: 0.55, ..gpu_col }),
                        width: 1.5,
                        line_dash: LineDash {
                            segments: &[4.0, 4.0],
                            offset: 0,
                        },
                        ..Stroke::default()
                    },
                );
                frame.fill(&Path::circle(Point::new(end_x, y), 2.5), gpu_col);
            }
            if self.cpu_w.len() == 1 && reveal_cpu > 0.001 {
                let y = to_y(self.cpu_w[0]);
                let end_x = plot_left + span_w * reveal_cpu;
                frame.stroke(
                    &Path::line(Point::new(plot_left, y), Point::new(end_x, y)),
                    Stroke::default()
                        .with_color(Color { a: 0.72, ..cpu_col })
                        .with_width(1.8),
                );
                frame.fill(&Path::circle(Point::new(end_x, y), 2.8), cpu_col);
            }
        };

        // Interactive cursor hover probe (hairline + glowing intersection dots + wattage pill).
        // Evaluates intersection directly from sample slices with zero Vec clones!
        let draw_probe = |frame: &mut Frame| {
            let Some(hpos) = hover_pos else {
                return;
            };
            let has_cpu = cpu_n >= 2 && reveal_cpu > 0.001;
            let has_gpu = gpu_n >= 2 && reveal_gpu > 0.001;
            if !has_cpu && !has_gpu {
                return;
            }
            let frac = ((hpos.x - plot_left) / span_w).clamp(0.0, 1.0);
            let px = plot_left + frac * span_w;

            let probe_g = gradient::Linear::new(
                Point::new(px, plot_top),
                Point::new(px, plot_bottom),
            )
            .add_stop(0.0, rgba(p.ink, 0.12))
            .add_stop(0.4, rgba(p.ink, 0.50))
            .add_stop(1.0, rgba(p.ink, 0.14));
            frame.stroke(
                &Path::line(Point::new(px, plot_top), Point::new(px, plot_bottom)),
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(probe_g)),
                    width: 1.0,
                    ..Stroke::default()
                },
            );

            let cv = sample_interpolated(self.cpu_w, frac).filter(|_| has_cpu);
            let gv = sample_interpolated(self.gpu_w, frac).filter(|_| has_gpu);
            let mut anchor_y = hpos.y;
            if has_gpu
                && let Some(g) = gv
            {
                let pt = Point::new(px, to_y(g));
                if self.show_halo {
                    fill_radial_glow(frame, pt, 7.0, gpu_col, 0.50, 3);
                }
                frame.fill(&Path::circle(pt, 2.8), mix_color(gpu_col, Color::WHITE, 0.60));
                anchor_y = pt.y;
            }
            if has_cpu
                && let Some(c) = cv
            {
                let pt = Point::new(px, to_y(c));
                if self.show_halo {
                    fill_radial_glow(frame, pt, 7.5, cpu_col, 0.55, 3);
                }
                frame.fill(&Path::circle(pt, 3.0), mix_color(cpu_col, Color::WHITE, 0.65));
                anchor_y = anchor_y.min(pt.y);
            }

            let tip = match (cv, gv) {
                (Some(c), Some(g)) => format!("CPU {c:.0} W · GPU {g:.0} W"),
                (Some(c), None) => format!("CPU {c:.0} W"),
                (None, Some(g)) => format!("GPU {g:.0} W"),
                (None, None) => String::new(),
            };
            if !tip.is_empty() {
                let pill_h = 19.0;
                let pill_w = (tip.len() as f32 * 5.7 + 14.0).min(w - 12.0);
                let tx = if px + 10.0 + pill_w > plot_right - 2.0 {
                    (px - pill_w - 8.0).max(4.0)
                } else {
                    px + 8.0
                };
                let ty = (anchor_y - pill_h - 6.0)
                    .clamp(plot_top, (plot_bottom - pill_h - 2.0).max(plot_top));
                if glass {
                    glass_pill(
                        frame,
                        Point::new(tx, ty),
                        Size::new(pill_w, pill_h),
                        pill_h * 0.5,
                        glass_fill(0.16),
                    );
                } else {
                    let pill = Path::rounded_rectangle(
                        Point::new(tx, ty),
                        Size::new(pill_w, pill_h),
                        iced::border::Radius::from(5.5),
                    );
                    frame.fill(&pill, rgba(p.raised, 0.94));
                    frame.stroke(
                        &pill,
                        Stroke::default()
                            .with_color(Color { a: 0.68, ..accent })
                            .with_width(1.0),
                    );
                }
                frame.fill_text(canvas::Text {
                    content: tip,
                    position: Point::new(tx + 7.0, ty + 3.0),
                    color: if glass { rgb(p.ink) } else { accent_hi },
                    size: iced::Pixels(10.0),
                    ..canvas::Text::default()
                });
            }
        };

        if glow > 0.05 {
            // Halo graphs shimmer every frame anyway: one live frame.
            let mut frame = Frame::new(renderer, bounds.size());
            if let Some((mut pts, head)) =
                build_series_layout(self.gpu_w, gpu_bph, gpu_growing, reveal_gpu)
            {
                pts.push(head);
                draw_living_light_series(
                    &mut frame,
                    &pts,
                    plot_top,
                    plot_bottom,
                    plot_left,
                    span_w,
                    gpu_col,
                    0.15 * reveal_gpu * reveal_gpu,
                    gpu_stroke_w,
                    true,
                    false,
                    self.anim_t + 2.1,
                    glow * 0.82,
                );
            }
            if let Some((mut pts, head)) =
                build_series_layout(self.cpu_w, cpu_bph, cpu_growing, reveal_cpu)
            {
                pts.push(head);
                draw_living_light_series(
                    &mut frame,
                    &pts,
                    plot_top,
                    plot_bottom,
                    plot_left,
                    span_w,
                    cpu_col,
                    0.28 * reveal_cpu * reveal_cpu,
                    cpu_stroke_w,
                    false,
                    true,
                    self.anim_t,
                    glow,
                );
            }
            draw_singles(&mut frame);
            draw_probe(&mut frame);
            return vec![static_geom, frame.into_geometry()];
        }

        // Layer 2 (CACHED): both series up to their newest segment.
        // Zero Vec allocations when `curves_cache` hits!
        let mut style_hasher = DefaultHasher::new();
        ((w * 2.0).round() as i32).hash(&mut style_hasher);
        ((h * 2.0).round() as i32).hash(&mut style_hasher);
        (max_w as u32).hash(&mut style_hasher);
        hash_palette_visuals(p, &mut style_hasher);
        self.accent_override.hash(&mut style_hasher);
        let style_key = style_hasher.finish();

        let mut c_hasher = DefaultHasher::new();
        style_key.hash(&mut c_hasher);
        cpu_key.hash(&mut c_hasher);
        gpu_key.hash(&mut c_hasher);
        cpu_bph.to_bits().hash(&mut c_hasher);
        gpu_bph.to_bits().hash(&mut c_hasher);
        (cpu_growing, gpu_growing).hash(&mut c_hasher);
        reveal_cpu.to_bits().hash(&mut c_hasher);
        reveal_gpu.to_bits().hash(&mut c_hasher);
        let c_key = c_hasher.finish();
        let mut cpu_layout_cache: Option<Option<(Vec<Point>, Point)>> = None;
        let mut gpu_layout_cache: Option<Option<(Vec<Point>, Point)>> = None;
        if state.curves_key.get() != c_key {
            state.curves_cache.clear();
            state.curves_key.set(c_key);
        }
        let curves_geom = state.curves_cache.draw(renderer, bounds.size(), |frame| {
            let gpu_l = gpu_layout_cache.get_or_insert_with(|| {
                build_series_layout(self.gpu_w, gpu_bph, gpu_growing, reveal_gpu)
            });
            if let Some((body, _)) = gpu_l {
                draw_plain_series_body(
                    frame,
                    body,
                    gpu_n,
                    0,
                    plot_top,
                    plot_bottom,
                    span_w,
                    gpu_col,
                    0.15 * reveal_gpu * reveal_gpu,
                    gpu_stroke_w,
                    true,
                    false,
                );
            }
            let cpu_l = cpu_layout_cache.get_or_insert_with(|| {
                build_series_layout(self.cpu_w, cpu_bph, cpu_growing, reveal_cpu)
            });
            if let Some((body, _)) = cpu_l {
                draw_plain_series_body(
                    frame,
                    body,
                    cpu_n,
                    cpu_peak_idx,
                    plot_top,
                    plot_bottom,
                    span_w,
                    cpu_col,
                    0.28 * reveal_cpu * reveal_cpu,
                    cpu_stroke_w,
                    false,
                    true,
                );
            }
            draw_singles(frame);
        });

        // Layer 3: newest segments and live heads — O(1) zero-allocation tail when settled!
        let cpu_fast_tail = if reveal_cpu >= 0.999 {
            live_series_tail_fast(
                cpu_n,
                |i| to_y(self.cpu_w[i]),
                plot_left,
                span_w,
                motion.phase,
                cpu_bph,
                cpu_growing,
            )
        } else {
            None
        };
        let gpu_fast_tail = if reveal_gpu >= 0.999 {
            live_series_tail_fast(
                gpu_n,
                |i| to_y(self.gpu_w[i]),
                plot_left,
                span_w,
                motion.phase,
                gpu_bph,
                gpu_growing,
            )
        } else {
            None
        };

        let mut h_hasher = DefaultHasher::new();
        style_key.hash(&mut h_hasher);
        motion
            .pulse
            .map(|t| {
                (
                    (breath(t) * 48.0).round() as i32,
                    sample_ripple(motion.phase)
                        .map(|(s, a)| ((s * 32.0) as i32, (a * 32.0) as i32)),
                )
            })
            .hash(&mut h_hasher);
        ((reveal_cpu * 200.0).round() as i32).hash(&mut h_hasher);
        ((reveal_gpu * 200.0).round() as i32).hash(&mut h_hasher);
        if let Some((buf, cnt, head)) = cpu_fast_tail {
            for pt in buf[..cnt].iter().chain(std::iter::once(&head)) {
                ((pt.x * 4.0).round() as i32).hash(&mut h_hasher);
                ((pt.y * 4.0).round() as i32).hash(&mut h_hasher);
            }
        } else if cpu_n >= 2 && reveal_cpu > 0.001 {
            let cpu_l = cpu_layout_cache.get_or_insert_with(|| {
                build_series_layout(self.cpu_w, cpu_bph, cpu_growing, reveal_cpu)
            });
            if let Some((body, head)) = cpu_l {
                for pt in body.iter().rev().take(2).chain(std::iter::once(&*head)) {
                    ((pt.x * 4.0).round() as i32).hash(&mut h_hasher);
                    ((pt.y * 4.0).round() as i32).hash(&mut h_hasher);
                }
            }
        }
        if let Some((buf, cnt, head)) = gpu_fast_tail {
            for pt in buf[..cnt].iter().chain(std::iter::once(&head)) {
                ((pt.x * 4.0).round() as i32).hash(&mut h_hasher);
                ((pt.y * 4.0).round() as i32).hash(&mut h_hasher);
            }
        } else if gpu_n >= 2 && reveal_gpu > 0.001 {
            let gpu_l = gpu_layout_cache.get_or_insert_with(|| {
                build_series_layout(self.gpu_w, gpu_bph, gpu_growing, reveal_gpu)
            });
            if let Some((body, head)) = gpu_l {
                for pt in body.iter().rev().take(2).chain(std::iter::once(&*head)) {
                    ((pt.x * 4.0).round() as i32).hash(&mut h_hasher);
                    ((pt.y * 4.0).round() as i32).hash(&mut h_hasher);
                }
            }
        }
        let h_key = h_hasher.finish();
        if state.heads_key.get() != h_key {
            state.heads_cache.clear();
            state.heads_key.set(h_key);
        }
        let heads_geom = state.heads_cache.draw(renderer, bounds.size(), |frame| {
            if let Some((buf, cnt, head)) = gpu_fast_tail {
                draw_plain_series_head(
                    frame,
                    &buf[..cnt],
                    head,
                    plot_top,
                    plot_bottom,
                    span_w,
                    gpu_col,
                    0.15 * reveal_gpu * reveal_gpu,
                    gpu_stroke_w,
                    true,
                    motion,
                );
            } else if gpu_n >= 2 && reveal_gpu > 0.001 {
                let gpu_l = gpu_layout_cache.get_or_insert_with(|| {
                    build_series_layout(self.gpu_w, gpu_bph, gpu_growing, reveal_gpu)
                });
                if let Some((body, head)) = gpu_l {
                    draw_plain_series_head(
                        frame,
                        body,
                        *head,
                        plot_top,
                        plot_bottom,
                        span_w,
                        gpu_col,
                        0.15 * reveal_gpu * reveal_gpu,
                        gpu_stroke_w,
                        true,
                        motion,
                    );
                }
            }
            if let Some((buf, cnt, head)) = cpu_fast_tail {
                draw_plain_series_head(
                    frame,
                    &buf[..cnt],
                    head,
                    plot_top,
                    plot_bottom,
                    span_w,
                    cpu_col,
                    0.28 * reveal_cpu * reveal_cpu,
                    cpu_stroke_w,
                    false,
                    motion,
                );
            } else if cpu_n >= 2 && reveal_cpu > 0.001 {
                let cpu_l = cpu_layout_cache.get_or_insert_with(|| {
                    build_series_layout(self.cpu_w, cpu_bph, cpu_growing, reveal_cpu)
                });
                if let Some((body, head)) = cpu_l {
                    draw_plain_series_head(
                        frame,
                        body,
                        *head,
                        plot_top,
                        plot_bottom,
                        span_w,
                        cpu_col,
                        0.28 * reveal_cpu * reveal_cpu,
                        cpu_stroke_w,
                        false,
                        motion,
                    );
                }
            }
        });

        // Layer 4: hover probe, so pointing at the graph never re-tessellates the curves.
        let mut probe_hasher = DefaultHasher::new();
        c_key.hash(&mut probe_hasher);
        hover_pos
            .map(|hp| ((hp.x * 2.0).round() as i32, (hp.y * 2.0).round() as i32))
            .hash(&mut probe_hasher);
        let probe_key = probe_hasher.finish();
        if state.probe_key.get() != probe_key {
            state.probe_cache.clear();
            state.probe_key.set(probe_key);
        }
        let probe_geom = state.probe_cache.draw(renderer, bounds.size(), draw_probe);

        vec![static_geom, curves_geom, heads_geom, probe_geom]
    }

    fn update_hover<Message>(
        &self,
        state: &mut PowerGraphState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        match event {
            Event::Mouse(mouse::Event::CursorLeft) => {
                if state.hover_pos.take().is_some() {
                    return Some(Action::request_redraw());
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let next = cursor.position_in(bounds);
                if next != state.hover_pos
                    && (self.cpu_w.len() >= 2
                        || self.gpu_w.len() >= 2
                        || state.hover_pos.is_some())
                {
                    state.hover_pos = next;
                    return Some(Action::request_redraw());
                }
            }
            _ => {}
        }
        None
    }
}

impl<'a, Message> canvas::Program<Message> for PowerGraphCanvas<'a> {
    type State = PowerGraphState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        self.update_hover(state, event, bounds, cursor)
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.draw_with(state, renderer, bounds, cursor, ChartMotion::SETTLED)
    }

    fn mouse_interaction(
        &self,
        _state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if cursor.position_in(bounds).is_some()
            && (self.cpu_w.len() >= 2 || self.gpu_w.len() >= 2)
        {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}

impl<'a, Message> canvas::Program<Message> for Moving<PowerGraphCanvas<'a>> {
    type State = PowerGraphState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        self.inner.update_hover(state, event, bounds, cursor)
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.inner
            .draw_with(state, renderer, bounds, cursor, self.motion)
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        <PowerGraphCanvas<'a> as canvas::Program<Message>>::mouse_interaction(
            &self.inner,
            state,
            bounds,
            cursor,
        )
    }
}

/// Luminous light-tube meter bar (Firefly / rounded) or crisp discrete tick bar (console themes).
pub struct SegmentedBarCanvas {
    pub fraction: f32,
    pub accent: u32,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub segments: usize,
}

impl<Message> canvas::Program<Message> for SegmentedBarCanvas {
    type State = SegmentedBarState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let p = self.palette;
        let frac = self.fraction.clamp(0.0, 1.0);
        let h = bounds.height.max(6.0);
        let w = bounds.width.max(12.0);
        let count = if !p.square_corners {
            self.segments.max(12)
        } else {
            self.segments.max(8)
        };
        let lit = (frac * count as f32).round() as usize;

        let key = SegmentedBarKey {
            w_half: (w * 2.0).round() as i32,
            h_half: (h * 2.0).round() as i32,
            lit,
            segments: count,
            accent: self.accent,
            accent_override: self.accent_override,
            palette: PaletteVisualsKey::from_palette(p),
        };
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }

        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let col = resolve_semantic_or_accent(self.accent, p, self.accent_override);
            let glass = is_aurora_palette(p);
            if !p.square_corners {
                let rad = iced::border::Radius::from(h * 0.5);
                let trough = Path::rounded_rectangle(Point::ORIGIN, Size::new(w, h), rad);
                if glass {
                    frame.fill(&trough, glass_shade(0.22));
                    frame.stroke(
                        &trough,
                        Stroke::default().with_color(glass_fill(0.08)).with_width(1.0),
                    );
                } else {
                    frame.fill(&trough, rgb(p.well));
                    frame.stroke(
                        &trough,
                        Stroke::default()
                            .with_color(rgba(p.line, 0.45))
                            .with_width(0.8),
                    );
                }

                let inner_pad = 2.0;
                let inner_w = (w - inner_pad * 2.0).max(4.0);
                let inner_h = (h - inner_pad * 2.0).max(3.0);
                let step = inner_w / count as f32;
                let bar_w = (step * 0.68).max(2.0);
                let seg_rad = iced::border::Radius::from((bar_w * 0.42).min(inner_h * 0.5));

                let lit_clamped = lit.min(count);
                for i in 0..lit_clamped {
                    let x = inner_pad + i as f32 * step;
                    let seg_rect = Path::rounded_rectangle(
                        Point::new(x, inner_pad),
                        Size::new(bar_w, inner_h),
                        seg_rad,
                    );
                    let progress = if lit_clamped > 1 {
                        i as f32 / (lit_clamped - 1) as f32
                    } else {
                        1.0
                    };
                    let seg_top = mix_color(col, Color::WHITE, 0.24 + 0.16 * progress);
                    let seg_bot = mix_color(
                        Color { a: 0.72, ..col },
                        col,
                        0.45 + 0.55 * progress,
                    );
                    let seg_g = gradient::Linear::new(
                        Point::new(x, inner_pad),
                        Point::new(x, inner_pad + inner_h),
                    )
                    .add_stop(0.0, seg_top)
                    .add_stop(1.0, seg_bot);
                    frame.fill(&seg_rect, Fill::from(Gradient::Linear(seg_g)));
                }

                // Batch all unlit segments into a single Path fill.
                if lit_clamped < count {
                    let unlit_path = Path::new(|b| {
                        for i in lit_clamped..count {
                            let x = inner_pad + i as f32 * step;
                            b.rounded_rectangle(
                                Point::new(x, inner_pad),
                                Size::new(bar_w, inner_h),
                                seg_rad,
                            );
                        }
                    });
                    frame.fill(
                        &unlit_path,
                        if glass {
                            glass_fill(0.07)
                        } else {
                            rgba(p.line, 0.24)
                        },
                    );
                }

                if lit_clamped > 0 {
                    let lead_x = (inner_pad + (lit_clamped as f32 - 0.5) * step)
                        .clamp(inner_pad, w - inner_pad);
                    fill_radial_glow(
                        frame,
                        Point::new(lead_x, h * 0.5),
                        h * 1.1,
                        mix_color(col, Color::WHITE, 0.4),
                        0.42,
                        4,
                    );
                }
            } else {
                let step = w / count as f32;
                let bar_w = (step * 0.58).max(1.5);
                let bar_h = (h - 2.0).max(4.0);
                let lit_clamped = lit.min(count);
                if lit_clamped > 0 {
                    let lit_path = Path::new(|b| {
                        for i in 0..lit_clamped {
                            b.rectangle(Point::new(i as f32 * step, 1.0), Size::new(bar_w, bar_h));
                        }
                    });
                    frame.fill(&lit_path, col);
                }
                if lit_clamped < count {
                    let unlit_path = Path::new(|b| {
                        for i in lit_clamped..count {
                            b.rectangle(Point::new(i as f32 * step, 1.0), Size::new(bar_w, bar_h));
                        }
                    });
                    frame.fill(&unlit_path, rgba(p.line, 0.52));
                }
            }
        });

        vec![geom]
    }
}

/// Illuminated 24-segment vertical hardware capacity matrix (DIMM / telemetry capacity bank)
/// spanning full width & 65% of bounds height with recessed dark unlit slots and smooth baseline glow.
#[allow(dead_code)]
pub struct BarMeterCanvas {
    pub fraction: f32,
    pub accent: u32,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub anim_t: f32,
    pub show_halo: bool,
}

impl<Message> canvas::Program<Message> for BarMeterCanvas {
    type State = BarMeterState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let p = self.palette;
        let frac = self.fraction.clamp(0.0, 1.0);
        let w = bounds.width.max(24.0);
        let full_h = bounds.height.max(10.0);
        let glass = is_aurora_palette(p);
        let compact = w < 140.0 || full_h < 18.0;
        let has_shimmer = self.show_halo && !compact && (glass || !p.square_corners);
        // Quantize subtle halo shimmer to ~20 Hz so hover/60Hz redraws hit cache cleanly.
        let shimmer_q = if has_shimmer {
            (self.anim_t * 20.0).round() as i32
        } else {
            0
        };
        let anim_t = shimmer_q as f32 * 0.05;

        let key = BarMeterKey {
            w_half: (w * 2.0).round() as i32,
            h_half: (full_h * 2.0).round() as i32,
            frac_q: (frac * 200.0).round() as i32,
            accent: self.accent,
            accent_override: self.accent_override,
            show_halo: self.show_halo,
            shimmer_q,
            palette: PaletteVisualsKey::from_palette(p),
        };
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }

        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
        let col = resolve_semantic_or_accent(self.accent, p, self.accent_override);
        let col_hi = mix_color(col, Color::WHITE, if p.is_light { 0.08 } else { 0.34 });

        // Compact narrow telemetry bars (e.g. Live Sensor Explorer 86×16px) render as a crisp,
        // silky continuous illuminated pill bar instead of 24 sub-2px vertical slits that alias.
        if compact {
            let bar_h = (full_h * 0.46).clamp(5.0, 8.0);
            let bar_y = (full_h - bar_h) * 0.5;
            let rad = iced::border::Radius::from(if p.square_corners { 0.0 } else { bar_h * 0.5 });
            let trough = Path::rounded_rectangle(
                Point::new(1.0, bar_y),
                Size::new((w - 2.0).max(8.0), bar_h),
                rad,
            );
            let trough_col = if p.is_light {
                rgba(p.line, 0.38)
            } else if glass {
                glass_fill(0.08)
            } else {
                mix_color(rgb(p.well), Color::BLACK, 0.25)
            };
            frame.fill(&trough, trough_col);
            frame.stroke(
                &trough,
                Stroke::default()
                    .with_color(if p.is_light {
                        rgba(p.line, 0.55)
                    } else if glass {
                        glass_fill(0.05)
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.10)
                    })
                    .with_width(0.8),
            );
            let fill_w = ((w - 2.0) * frac).max(if frac > 0.005 { bar_h } else { 0.0 });
            if fill_w > 0.5 {
                let fill_rect = Path::rounded_rectangle(
                    Point::new(1.0, bar_y),
                    Size::new(fill_w.min((w - 2.0).max(1.0)), bar_h),
                    rad,
                );
                let fill_g = gradient::Linear::new(
                    Point::new(1.0, bar_y),
                    Point::new(1.0 + fill_w, bar_y),
                )
                .add_stop(0.0, Color { a: 0.72, ..col })
                .add_stop(0.75, col)
                .add_stop(1.0, col_hi);
                frame.fill(&fill_rect, Fill::from(Gradient::Linear(fill_g)));
            }
            return;
        }

        const SEGMENTS: usize = 24;
        let (block_h, block_y, base_y) = if full_h >= 22.0 {
            let bh = (full_h * 0.65).max(12.0);
            let gap_b = (full_h * 0.10).clamp(3.0, 6.5);
            let stack_h = bh + gap_b + 2.0;
            let by = ((full_h - stack_h) * 0.5).max(1.5);
            (bh, by, (by + bh + gap_b).min(full_h - 1.5))
        } else {
            let bh = (full_h * 0.72).max(5.5);
            let by = ((full_h - bh - 2.0) * 0.5).max(0.5);
            (bh, by, (full_h - 1.0).max(by + bh + 0.5))
        };

        let pad_x = 1.5_f32;
        let avail_w = (w - pad_x * 2.0).max(24.0);
        // Glass: slimmer slats with more air between them.
        let gap = if glass {
            (avail_w * 0.019).clamp(2.6, 6.0)
        } else {
            (avail_w * 0.0135).clamp(1.8, 4.8)
        };
        let bar_w = ((avail_w - gap * (SEGMENTS as f32 - 1.0)) / SEGMENTS as f32).max(1.4);
        let used_w = bar_w * SEGMENTS as f32 + gap * (SEGMENTS as f32 - 1.0);
        let x0 = (w - used_w) * 0.5;
        let corner_r = if p.square_corners {
            0.0
        } else if glass {
            // Glass: softly rounded slats.
            (bar_w * 0.40).clamp(1.5, 3.5)
        } else {
            (bar_w * 0.36).clamp(1.4, 4.4)
        };
        let seg_rad = iced::border::Radius::from(corner_r);

        // Soft ambient glow behind the lit bank & active frontier
        if self.show_halo && !p.square_corners && frac > 0.015 {
            let lit_w = (used_w * frac).clamp(bar_w, used_w);
            fill_radial_glow(
                frame,
                Point::new(x0 + lit_w * 0.62, block_y + block_h * 0.55),
                lit_w.min(block_h * 2.6) * 0.65,
                col,
                if p.is_light { 0.08 } else { 0.16 },
                4,
            );
            fill_radial_glow(
                frame,
                Point::new((x0 + lit_w).min(x0 + used_w), block_y + block_h * 0.5),
                (block_h * 0.85).max(10.0),
                col_hi,
                if p.is_light { 0.14 } else { 0.28 },
                4,
            );
        }

        // 24 vertical capacity blocks: lit luminous modules per-slot + batched unlit hardware slots
        let exact_lit = frac * SEGMENTS as f32;
        let mut first_unlit = SEGMENTS;
        for i in 0..SEGMENTS {
            let seg_fill = (exact_lit - i as f32).clamp(0.0, 1.0);
            if seg_fill <= 0.12 {
                first_unlit = i;
                break;
            }
            let bx = x0 + i as f32 * (bar_w + gap);
            let seg_rect = Path::rounded_rectangle(
                Point::new(bx, block_y),
                Size::new(bar_w, block_h),
                seg_rad,
            );

            if glass {
                let prog = i as f32 / (SEGMENTS - 1) as f32;
                let shimmer = if self.show_halo {
                    0.08 * (0.5 + 0.5 * (anim_t * 2.2 - i as f32 * 0.26).sin())
                } else {
                    0.0
                };
                let body = mix_color(col, col_hi, 0.30 * prog);
                let grad = gradient::Linear::new(
                    Point::new(bx, block_y),
                    Point::new(bx, block_y + block_h),
                )
                .add_stop(
                    0.0,
                    mix_color(body, Color::WHITE, (0.30 + shimmer).clamp(0.0, 0.5)),
                )
                .add_stop(0.45, Color { a: 0.96 * seg_fill.max(0.7), ..body })
                .add_stop(1.0, Color { a: 0.72 * seg_fill.max(0.7), ..col });
                frame.fill(&seg_rect, Fill::from(Gradient::Linear(grad)));
                continue;
            }

            let prog = i as f32 / (SEGMENTS - 1) as f32;
            let shimmer = if p.square_corners || !self.show_halo {
                0.0
            } else {
                0.09 * (0.5 + 0.5 * (anim_t * 2.2 - i as f32 * 0.26).sin())
            };
            let top_c = mix_color(
                col,
                Color::WHITE,
                (0.28 + 0.14 * prog + shimmer).clamp(0.0, 0.52),
            );
            let mid_c = mix_color(col, col_hi, 0.25 * prog);
            let bot_c = mix_color(col, rgb(p.ground), if p.is_light { 0.10 } else { 0.28 });

            let grad = gradient::Linear::new(
                Point::new(bx, block_y),
                Point::new(bx, block_y + block_h),
            )
            .add_stop(
                0.0,
                Color {
                    a: (0.80 + 0.20 * seg_fill).clamp(0.0, 1.0),
                    ..top_c
                },
            )
            .add_stop(
                0.55,
                Color {
                    a: (0.76 + 0.24 * seg_fill).clamp(0.0, 1.0),
                    ..mid_c
                },
            )
            .add_stop(
                1.0,
                Color {
                    a: (0.58 + 0.28 * seg_fill).clamp(0.0, 0.92),
                    ..bot_c
                },
            );
            frame.fill(&seg_rect, Fill::from(Gradient::Linear(grad)));

            // Soft top specular highlight cap
            if !p.square_corners && bar_w >= 3.0 && block_h >= 9.0 {
                let cap_h = (block_h * 0.18).clamp(1.5, 4.0);
                let cap_rect = Path::rounded_rectangle(
                    Point::new(bx + 0.8, block_y + 0.8),
                    Size::new((bar_w - 1.6).max(1.0), cap_h),
                    iced::border::Radius::from((corner_r * 0.75).max(1.0)),
                );
                frame.fill(
                    &cap_rect,
                    Color::from_rgba(1.0, 1.0, 1.0, (0.18 + shimmer * 0.6) * seg_fill),
                );
            }

            frame.stroke(
                &seg_rect,
                Stroke::default()
                    .with_color(Color {
                        a: 0.52 * seg_fill,
                        ..col_hi
                    })
                    .with_width(0.85),
            );
        }

        // Batch ALL unlit slots (identical vertical gradient + rim + center groove) into 1-3 calls.
        if first_unlit < SEGMENTS {
            let unlit_slots = Path::new(|b| {
                for i in first_unlit..SEGMENTS {
                    let bx = x0 + i as f32 * (bar_w + gap);
                    b.rounded_rectangle(Point::new(bx, block_y), Size::new(bar_w, block_h), seg_rad);
                }
            });
            if glass {
                let haze = gradient::Linear::new(
                    Point::new(x0, block_y),
                    Point::new(x0, block_y + block_h),
                )
                .add_stop(0.0, glass_fill(0.11))
                .add_stop(1.0, glass_fill(0.05));
                frame.fill(&unlit_slots, Fill::from(Gradient::Linear(haze)));
            } else {
                let slot_top = mix_color(
                    rgb(p.well),
                    Color::BLACK,
                    if p.is_light { 0.05 } else { 0.30 },
                );
                let slot_bot = rgba(p.well, 0.86);
                let slot_g = gradient::Linear::new(
                    Point::new(x0, block_y),
                    Point::new(x0, block_y + block_h),
                )
                .add_stop(0.0, slot_top)
                .add_stop(1.0, slot_bot);
                frame.fill(&unlit_slots, Fill::from(Gradient::Linear(slot_g)));

                let slot_rim = if p.is_light {
                    rgba(p.line, 0.48)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.068)
                };
                frame.stroke(
                    &unlit_slots,
                    Stroke::default().with_color(slot_rim).with_width(0.85),
                );

                if bar_w >= 5.5 && block_h >= 16.0 {
                    let grooves = Path::new(|b| {
                        for i in first_unlit..SEGMENTS {
                            let gx = x0 + i as f32 * (bar_w + gap) + bar_w * 0.5;
                            b.move_to(Point::new(gx, block_y + 3.0));
                            b.line_to(Point::new(gx, block_y + block_h - 3.0));
                        }
                    });
                    frame.stroke(
                        &grooves,
                        Stroke::default()
                            .with_color(if p.is_light {
                                Color::from_rgba(0.0, 0.0, 0.0, 0.05)
                            } else {
                                Color::from_rgba(0.0, 0.0, 0.0, 0.24)
                            })
                            .with_width(0.9),
                    );
                }
            }
        }

        // Subtle smooth baseline rail + glowing active baseline underneath
        let track_base_col = if p.is_light {
            rgba(p.line, 0.38)
        } else if glass {
            glass_fill(0.10)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.08)
        };
        frame.stroke(
            &Path::line(Point::new(x0, base_y), Point::new(x0 + used_w, base_y)),
            Stroke::default()
                .with_color(track_base_col)
                .with_width(1.1)
                .with_line_cap(LineCap::Round),
        );

        if frac > 0.008 {
            let active_end_x = (x0 + used_w * frac).clamp(x0 + 2.0, x0 + used_w);
            let base_line = Path::line(Point::new(x0, base_y), Point::new(active_end_x, base_y));
            if self.show_halo && !p.square_corners {
                frame.stroke(
                    &base_line,
                    Stroke::default()
                        .with_color(Color { a: 0.24, ..col })
                        .with_width(4.8)
                        .with_line_cap(LineCap::Round),
                );
            }
            let base_grad = gradient::Linear::new(
                Point::new(x0, base_y),
                Point::new(active_end_x, base_y),
            )
            .add_stop(0.0, Color { a: 0.55, ..col })
            .add_stop(0.75, col)
            .add_stop(1.0, col_hi);
            frame.stroke(
                &base_line,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(base_grad)),
                    width: 1.6,
                    line_cap: LineCap::Round,
                    ..Stroke::default()
                },
            );
            if self.show_halo && !p.square_corners {
                fill_radial_glow(
                    frame,
                    Point::new(active_end_x, base_y),
                    7.5,
                    col_hi,
                    0.42,
                    3,
                );
            }
        }
        });

        vec![geom]
    }
}

/// Sleek mini fan curve instrument (`25..95°C` × `0..100%`) for Overview's `Case fans` tile:
/// subtle grid, shaded curve fill, glowing curve stroke, dotted live `(temp, duty)` crosshair
/// with pulsing operating-point orb, and crisp animated 7-blade mini-fan emblem in top-left.
#[allow(dead_code)]
pub struct MiniFanCurveCanvas {
    pub points: Vec<(f32, f32)>, // (temp_c, duty_pct)
    pub current_temp: Option<f32>,
    pub current_duty: f32,
    pub temp_unit: TempUnit,
    pub phase: f32,
    pub spinning: bool,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub show_halo: bool,
}

impl<Message> canvas::Program<Message> for MiniFanCurveCanvas {
    type State = MiniFanCurveState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.draw_with(state, renderer, bounds, ChartMotion::SETTLED)
    }
}

impl<Message> canvas::Program<Message> for Moving<MiniFanCurveCanvas> {
    type State = MiniFanCurveState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        self.inner.draw_with(state, renderer, bounds, self.motion)
    }
}

/// Zero-allocation inline mini fan curve canvas storing up to 16 `(temp_c, duty_pct)` points
/// directly on the stack (no `Vec` allocation during `view()`).
pub struct InlineMiniFanCurveCanvas {
    points: [(f32, f32); 16],
    points_len: u8,
    pub current_temp: Option<f32>,
    pub current_duty: f32,
    pub temp_unit: TempUnit,
    pub phase: f32,
    pub spinning: bool,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub show_halo: bool,
}

impl InlineMiniFanCurveCanvas {
    #[allow(clippy::too_many_arguments)]
    pub fn from_curve_points(
        pts: &[CurvePoint],
        current_temp: Option<f32>,
        current_duty: f32,
        phase: f32,
        spinning: bool,
        palette: DesignPalette,
        accent_override: Option<[u8; 3]>,
        show_halo: bool,
    ) -> Self {
        let mut buf = [(0.0f32, 0.0f32); 16];
        let len = pts.len().min(16);
        for (dst, src) in buf[..len].iter_mut().zip(&pts[..len]) {
            *dst = (src.temp as f32, src.duty as f32);
        }
        Self {
            points: buf,
            points_len: len as u8,
            current_temp,
            current_duty,
            temp_unit: TempUnit::C,
            phase,
            spinning,
            palette,
            accent_override,
            show_halo,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_slice(
        pts: &[(f32, f32)],
        current_temp: Option<f32>,
        current_duty: f32,
        phase: f32,
        spinning: bool,
        palette: DesignPalette,
        accent_override: Option<[u8; 3]>,
        show_halo: bool,
    ) -> Self {
        let mut buf = [(0.0f32, 0.0f32); 16];
        let len = pts.len().min(16);
        buf[..len].copy_from_slice(&pts[..len]);
        Self {
            points: buf,
            points_len: len as u8,
            current_temp,
            current_duty,
            temp_unit: TempUnit::C,
            phase,
            spinning,
            palette,
            accent_override,
            show_halo,
        }
    }

    pub fn with_temp_unit(mut self, temp_unit: TempUnit) -> Self {
        self.temp_unit = temp_unit;
        self
    }

    pub fn moving(self, motion: ChartMotion) -> Moving<Self> {
        Moving {
            inner: self,
            motion,
        }
    }
}

impl<Message> canvas::Program<Message> for InlineMiniFanCurveCanvas {
    type State = MiniFanCurveState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        draw_mini_fan_curve(
            &self.points[..self.points_len as usize],
            self.current_temp,
            self.current_duty,
            self.temp_unit,
            self.phase,
            self.spinning,
            self.palette,
            self.accent_override,
            self.show_halo,
            state,
            renderer,
            bounds,
            ChartMotion::SETTLED,
        )
    }
}

impl<Message> canvas::Program<Message> for Moving<InlineMiniFanCurveCanvas> {
    type State = MiniFanCurveState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        draw_mini_fan_curve(
            &self.inner.points[..self.inner.points_len as usize],
            self.inner.current_temp,
            self.inner.current_duty,
            self.inner.temp_unit,
            self.inner.phase,
            self.inner.spinning,
            self.inner.palette,
            self.inner.accent_override,
            self.inner.show_halo,
            state,
            renderer,
            bounds,
            self.motion,
        )
    }
}

impl MiniFanCurveCanvas {
    /// Zero-allocation constructor copying up to 16 `CurvePoint`s inline without heap `Vec`.
    #[allow(clippy::too_many_arguments)]
    pub fn from_curve_points(
        pts: &[CurvePoint],
        current_temp: Option<f32>,
        current_duty: f32,
        phase: f32,
        spinning: bool,
        palette: DesignPalette,
        accent_override: Option<[u8; 3]>,
        show_halo: bool,
    ) -> InlineMiniFanCurveCanvas {
        InlineMiniFanCurveCanvas::from_curve_points(
            pts,
            current_temp,
            current_duty,
            phase,
            spinning,
            palette,
            accent_override,
            show_halo,
        )
    }

    /// Zero-allocation constructor copying up to 16 `(temp_c, duty_pct)` points inline.
    #[allow(clippy::too_many_arguments)]
    pub fn from_slice(
        pts: &[(f32, f32)],
        current_temp: Option<f32>,
        current_duty: f32,
        phase: f32,
        spinning: bool,
        palette: DesignPalette,
        accent_override: Option<[u8; 3]>,
        show_halo: bool,
    ) -> InlineMiniFanCurveCanvas {
        InlineMiniFanCurveCanvas::from_slice(
            pts,
            current_temp,
            current_duty,
            phase,
            spinning,
            palette,
            accent_override,
            show_halo,
        )
    }

    /// Draws with motion: the curve draws in left to right, its nodes pop in as the line
    /// passes them, and the live operating point lands last.
    pub fn moving(self, motion: ChartMotion) -> Moving<Self> {
        Moving {
            inner: self,
            motion,
        }
    }

    fn draw_with(
        &self,
        state: &MiniFanCurveState,
        renderer: &Renderer,
        bounds: Rectangle,
        motion: ChartMotion,
    ) -> Vec<Geometry> {
        draw_mini_fan_curve(
            &self.points,
            self.current_temp,
            self.current_duty,
            self.temp_unit,
            self.phase,
            self.spinning,
            self.palette,
            self.accent_override,
            self.show_halo,
            state,
            renderer,
            bounds,
            motion,
        )
    }
}

fn clip_mini_curve_pts(
    sorted: &[(f32, f32)],
    t_min: f32,
    t_max: f32,
    safety_t: f32,
    out: &mut [(f32, f32); 20],
) -> usize {
    if sorted.is_empty() {
        return 0;
    }
    let cap = out.len();
    let limit = cap.saturating_sub(3);
    let mut len = 0usize;
    let (first_t, first_d) = sorted[0];
    if first_t > t_min + 0.8 && len < cap {
        out[len] = (t_min, first_d);
        len += 1;
    }
    let mut prev: Option<(f32, f32)> = None;
    let mut last_clipped_d = first_d;
    let mut hit_safety = false;
    for &(t, d) in sorted {
        if len >= limit {
            break;
        }
        if t < safety_t {
            out[len] = (t, d);
            len += 1;
            prev = Some((t, d));
            last_clipped_d = d;
        } else if (t - safety_t).abs() < f32::EPSILON {
            out[len] = (safety_t, d);
            len += 1;
            last_clipped_d = d;
            hit_safety = true;
            break;
        } else {
            let safety_d = match prev {
                Some((t0, d0)) if t > t0 => {
                    let f = ((safety_t - t0) / (t - t0)).clamp(0.0, 1.0);
                    d0 + (d - d0) * f
                }
                _ => d,
            };
            out[len] = (safety_t, safety_d);
            len += 1;
            last_clipped_d = safety_d;
            hit_safety = true;
            break;
        }
    }
    if !hit_safety && len < cap {
        out[len] = (safety_t, last_clipped_d);
        len += 1;
    }
    if last_clipped_d < 100.0 && len < cap {
        out[len] = (safety_t, 100.0);
        len += 1;
    }
    if safety_t < t_max && len < cap {
        out[len] = (t_max, 100.0);
        len += 1;
    }
    len
}

#[allow(clippy::too_many_arguments)]
fn draw_mini_fan_curve(
    points: &[(f32, f32)],
    current_temp: Option<f32>,
    current_duty: f32,
    temp_unit: TempUnit,
    phase: f32,
    spinning: bool,
    palette: DesignPalette,
    accent_override: Option<[u8; 3]>,
    show_halo: bool,
    state: &MiniFanCurveState,
    renderer: &Renderer,
    bounds: Rectangle,
    motion: ChartMotion,
) -> Vec<Geometry> {
        let p = palette;
        let reveal = motion.reveal.clamp(0.0, 1.0);
        // The operating point lands once the curve is nearly drawn.
        let probe_k = ((reveal - 0.62) / 0.38).clamp(0.0, 1.0);
        let firefly = is_firefly_palette(p);
        let glass = is_aurora_palette(p);
        let (accent, accent_hi) = resolve_accent(p, accent_override);
        let curve_col = if firefly && accent_override.is_none() {
            rgb(p.ok)
        } else {
            accent
        };
        let curve_hi = mix_color(curve_col, Color::WHITE, if p.is_light { 0.08 } else { 0.34 });
        let glow = if !show_halo {
            0.0
        } else if p.square_corners {
            0.25
        } else {
            0.90
        };

        const T_MIN: f32 = 25.0;
        const T_MAX: f32 = 95.0;
        let w = bounds.width.max(32.0);
        let h = bounds.height.max(24.0);
        let show_axis_labels = h >= 54.0 && w >= 120.0;
        let pad_l = 4.0_f32;
        let pad_r = 6.0_f32;
        let pad_t = 5.0_f32;
        let pad_b = if show_axis_labels { 13.0 } else { 4.0 };
        let plot_w = (w - pad_l - pad_r).max(16.0);
        let plot_h = (h - pad_t - pad_b).max(12.0);
        let plot_bottom = pad_t + plot_h;

        let to_pt = |temp_c: f32, duty_pct: f32| -> Point {
            let nx = ((temp_c - T_MIN) / (T_MAX - T_MIN)).clamp(0.0, 1.0);
            let ny = (duty_pct / 100.0).clamp(0.0, 1.0);
            Point::new(pad_l + nx * plot_w, pad_t + (1.0 - ny) * plot_h)
        };

        // Layer 1 (CACHED): static backdrop wash, gridlines and axis labels
        // Note: independent of `points`, so curve edits never re-shape axis text!
        let mut hasher = DefaultHasher::default();
        ((w * 2.0).round() as i32).hash(&mut hasher);
        ((h * 2.0).round() as i32).hash(&mut hasher);
        show_halo.hash(&mut hasher);
        accent_override.hash(&mut hasher);
        matches!(temp_unit, TempUnit::F).hash(&mut hasher);
        hash_palette_visuals(p, &mut hasher);
        let static_key = hasher.finish();
        if state.static_key.get() != static_key {
            state.static_cache.clear();
            state.static_key.set(static_key);
        }

        let static_geom = state.static_cache.draw(renderer, bounds.size(), |frame| {
        // 1. Soft bottom-right ambient wash + subtle gridlines
        if show_halo && !p.square_corners {
            fill_radial_glow(
                frame,
                Point::new(pad_l + plot_w * 0.82, pad_t + plot_h * 0.82),
                plot_w.min(plot_h * 2.2) * 0.62,
                curve_col,
                if p.is_light { 0.06 } else { 0.13 },
                4,
            );
        }

        let grid_col = if p.is_light {
            Color::from_rgba(0.12, 0.12, 0.10, 0.10)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.068)
        };
        for &duty_ref in &[35.0_f32, 70.0] {
            let gy = to_pt(T_MIN, duty_ref).y;
            if glass {
                frame.stroke(
                    &Path::line(Point::new(pad_l, gy), Point::new(pad_l + plot_w, gy)),
                    Stroke::default().with_color(glass_fill(0.05)).with_width(1.0),
                );
            } else {
                draw_dotted_guide(frame, pad_l, pad_l + plot_w, gy, grid_col);
            }
        }
        for &temp_ref in &[45.0_f32, 65.0, 85.0] {
            let gx = to_pt(temp_ref, 0.0).x;
            frame.stroke(
                &Path::line(Point::new(gx, pad_t), Point::new(gx, plot_bottom)),
                Stroke {
                    style: canvas::Style::Solid(grid_col),
                    width: 0.9,
                    line_dash: LineDash {
                        segments: &[2.0, 4.5],
                        offset: 0,
                    },
                    ..Stroke::default()
                },
            );
        }
        frame.stroke(
            &Path::line(
                Point::new(pad_l, plot_bottom),
                Point::new(pad_l + plot_w, plot_bottom),
            ),
            Stroke::default().with_color(grid_col).with_width(1.0),
        );

        if show_axis_labels {
            for &(tc, ax) in &[
                (25.0_f32, iced::alignment::Horizontal::Left),
                (60.0, iced::alignment::Horizontal::Center),
                (95.0, iced::alignment::Horizontal::Right),
            ] {
                frame.fill_text(canvas::Text {
                    content: temp_unit.format_temp(tc),
                    position: Point::new(to_pt(tc, 0.0).x, plot_bottom + 2.0),
                    color: rgba(p.ink_3, 0.68),
                    size: iced::Pixels(9.2),
                    font: crate::theme::mono_font(),
                    align_x: ax.into(),
                    ..canvas::Text::default()
                });
            }
        }
        });

        // Layer 1b (CACHED): the fan curve itself (zero heap Vecs using stack buffers!)
        let mut curve_hasher = DefaultHasher::default();
        static_key.hash(&mut curve_hasher);
        points.len().hash(&mut curve_hasher);
        for &(tc, dp) in points {
            ((tc * 10.0).round() as i32).hash(&mut curve_hasher);
            ((dp * 10.0).round() as i32).hash(&mut curve_hasher);
        }
        reveal.to_bits().hash(&mut curve_hasher);
        let curve_key = curve_hasher.finish();
        if state.curve_key.get() != curve_key {
            state.curve_cache.clear();
            state.curve_key.set(curve_key);
        }
        let curve_geom = state.curve_cache.draw(renderer, bounds.size(), |frame| {
        if reveal <= 0.001 {
            return;
        }
        let cut = pad_l + plot_w * reveal;
        // 2. Sanitize / sort control points on stack (max 16 curve points -> zero Vec allocs)
        let mut sorted_buf = [(0.0_f32, 0.0_f32); 16];
        let mut sorted_len = if points.is_empty() {
            sorted_buf[..4].copy_from_slice(&[
                (38.0, 30.0),
                (55.0, 42.0),
                (70.0, 64.0),
                (85.0, 96.0),
            ]);
            4
        } else {
            let n = points.len().min(16);
            for (dst, &(t, d)) in sorted_buf[..n].iter_mut().zip(&points[..n]) {
                *dst = (t.clamp(T_MIN, 100.0), d.clamp(0.0, 100.0));
            }
            n
        };
        sorted_buf[..sorted_len]
            .sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        // In-place dedup keeping points >= 0.8°C apart
        if sorted_len > 1 {
            let mut w_idx = 1usize;
            for r_idx in 1..sorted_len {
                if (sorted_buf[r_idx].0 - sorted_buf[w_idx - 1].0).abs() >= 0.8 {
                    sorted_buf[w_idx] = sorted_buf[r_idx];
                    w_idx += 1;
                }
            }
            sorted_len = w_idx;
        }
        let sorted = &sorted_buf[..sorted_len];

        let safety_t = SAFETY_TEMP.min(T_MAX);
        let mut clipped_buf = [(0.0_f32, 0.0_f32); 20];
        let mut screen_len =
            clip_mini_curve_pts(sorted, T_MIN, T_MAX, safety_t, &mut clipped_buf);
        let mut screen_buf = [Point::ORIGIN; 20];
        for (dst, &(t_c, d_p)) in screen_buf[..screen_len]
            .iter_mut()
            .zip(&clipped_buf[..screen_len])
        {
            *dst = to_pt(t_c, d_p);
        }
        if reveal < 0.999 {
            // Draw-in: clip in-place to points left of `cut` plus the exact pen point.
            let mut kept_len = 0usize;
            for i in 0..screen_len {
                let pt = screen_buf[i];
                if pt.x <= cut {
                    screen_buf[kept_len] = pt;
                    kept_len += 1;
                    continue;
                }
                if i > 0 {
                    let a = screen_buf[i - 1];
                    let f = ((cut - a.x) / (pt.x - a.x).max(1e-3)).clamp(0.0, 1.0);
                    screen_buf[kept_len] = Point::new(cut, a.y + (pt.y - a.y) * f);
                    kept_len += 1;
                }
                break;
            }
            screen_len = kept_len;
        }
        let screen_pts = &screen_buf[..screen_len];
        let fill_k = reveal * reveal;

        if screen_pts.len() >= 2 {
            let mut min_y = plot_bottom;
            for pt in screen_pts {
                min_y = min_y.min(pt.y);
            }

            // Shaded curve fill + glowing curve stroke in one monotonic-tangent pass
            let (area, curve) = build_smooth_area_and_stroke(screen_pts, plot_bottom);
            let area_grad = gradient::Linear::new(
                Point::new(0.0, min_y.min(plot_bottom - 4.0)),
                Point::new(0.0, plot_bottom),
            )
            .add_stop(0.0, Color { a: 0.28 * fill_k, ..curve_col })
            .add_stop(0.45, Color { a: 0.13 * fill_k, ..curve_col })
            .add_stop(1.0, Color { a: 0.0, ..curve_col });
            frame.fill(&area, Fill::from(Gradient::Linear(area_grad)));
            if glass && glow <= 0.05 {
                frame.stroke(
                    &curve,
                    Stroke {
                        style: canvas::Style::Solid(Color { a: 0.15, ..curve_col }),
                        width: 6.0,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }
            if glow > 0.05 {
                frame.stroke(
                    &curve,
                    Stroke {
                        style: canvas::Style::Solid(Color {
                            a: 0.11 * glow,
                            ..curve_col
                        }),
                        width: 7.5,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
                frame.stroke(
                    &curve,
                    Stroke {
                        style: canvas::Style::Solid(Color {
                            a: 0.24 * glow,
                            ..curve_col
                        }),
                        width: 3.8,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }

            let stroke_g = gradient::Linear::new(
                Point::new(pad_l, 0.0),
                Point::new(pad_l + plot_w, 0.0),
            )
            .add_stop(0.0, curve_col)
            .add_stop(0.68, curve_hi)
            .add_stop(1.0, mix_color(accent_hi, rgb(p.warm), 0.55));
            frame.stroke(
                &curve,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(stroke_g)),
                    width: 2.1,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
            );

            // Crisp micro-nodes at user curve points (each pops in as the pen passes it)
            if plot_w >= 110.0 {
                for &(t_c, d_p) in sorted {
                    if t_c > safety_t {
                        break;
                    }
                    let cp = to_pt(t_c, d_p);
                    let k = if reveal >= 0.999 {
                        1.0
                    } else {
                        crate::motion::ease_out_back(((cut - cp.x) / 22.0).clamp(0.0, 1.0))
                    };
                    if k <= 0.01 {
                        continue;
                    }
                    if glass {
                        frame.fill(&Path::circle(cp, 2.6 * k), curve_hi);
                        frame.stroke(
                            &Path::circle(cp, 2.6 * k),
                            Stroke::default().with_color(glass_fill(0.85)).with_width(1.0),
                        );
                    } else {
                        frame.fill(&Path::circle(cp, 2.5 * k), rgb(p.well));
                        frame.stroke(
                            &Path::circle(cp, 2.3 * k),
                            Stroke::default()
                                .with_color(Color { a: 0.72, ..curve_hi })
                                .with_width(1.1),
                        );
                    }
                }
            }
        }
        });

        // Layer 2a (CACHED): Static dotted live (temp, duty) crosshair + operating orb + pill badge
        let current_temp = current_temp.filter(|temp| temp.is_finite());
        let raw_temp = current_temp.unwrap_or_default();
        let live_temp = raw_temp.clamp(T_MIN, T_MAX);
        let live_duty = current_duty.clamp(0.0, 100.0);
        let rounded_temp = live_temp.round() as i32;
        let disp_temp_rounded = temp_unit.convert(raw_temp).round() as i32;
        let rounded_duty = live_duty.round() as i32;
        let op_pt = to_pt(rounded_temp as f32, rounded_duty as f32);
        let op_col = if firefly && accent_override.is_none() {
            accent_hi
        } else {
            curve_hi
        };
        let fan_r = (h * 0.175).clamp(7.5, 12.5);
        let fan_c = Point::new(pad_l + fan_r + 3.5, pad_t + fan_r + 2.5);

        let mut probe_hasher = DefaultHasher::default();
        ((w * 2.0).round() as i32).hash(&mut probe_hasher);
        ((h * 2.0).round() as i32).hash(&mut probe_hasher);
        current_temp.is_some().hash(&mut probe_hasher);
        rounded_temp.hash(&mut probe_hasher);
        disp_temp_rounded.hash(&mut probe_hasher);
        matches!(temp_unit, TempUnit::F).hash(&mut probe_hasher);
        rounded_duty.hash(&mut probe_hasher);
        ((probe_k * 120.0).round() as i32).hash(&mut probe_hasher);
        show_halo.hash(&mut probe_hasher);
        accent_override.hash(&mut probe_hasher);
        hash_palette_visuals(p, &mut probe_hasher);
        let probe_key = probe_hasher.finish();
        if state.probe_key.get() != probe_key {
            state.probe_cache.clear();
            state.probe_key.set(probe_key);
        }

        let probe_geom = state.probe_cache.draw(renderer, bounds.size(), |frame| {
            // Without a temperature there is no position on the fan curve.
            let Some(temp_c) = current_temp else {
                return;
            };
            if probe_k <= 0.001 {
                return;
            }
            let fade = crate::motion::ease_out(probe_k);
            let pop = crate::motion::ease_out_back(probe_k);
            let cross_dash = LineDash {
                segments: &[2.5, 3.5],
                offset: 0,
            };
            frame.stroke(
                &Path::line(Point::new(op_pt.x, pad_t), Point::new(op_pt.x, plot_bottom)),
                Stroke {
                    style: canvas::Style::Solid(Color { a: 0.48 * fade, ..op_col }),
                    width: 1.0,
                    line_dash: cross_dash,
                    ..Stroke::default()
                },
            );
            frame.stroke(
                &Path::line(
                    Point::new(pad_l, op_pt.y),
                    Point::new(pad_l + plot_w, op_pt.y),
                ),
                Stroke {
                    style: canvas::Style::Solid(Color { a: 0.36 * fade, ..op_col }),
                    width: 1.0,
                    line_dash: cross_dash,
                    ..Stroke::default()
                },
            );

            if glow > 0.05 {
                fill_radial_glow(frame, op_pt, 11.0 * pop, op_col, 0.50 * glow * fade, 4);
            }
            frame.fill(&Path::circle(op_pt, 3.6 * pop), Color { a: fade, ..op_col });
            frame.fill(
                &Path::circle(op_pt, 1.7 * pop),
                Color::from_rgba(1.0, 1.0, 1.0, fade),
            );

            // Compact live operating pill badge when room permits (avoids top-left fan emblem)
            if w >= 148.0 && h >= 48.0 {
                let lbl = format!("{} → {rounded_duty}%", temp_unit.format_temp(temp_c));
                let pw = (lbl.chars().count() as f32 * 5.4 + 12.0).min(w * 0.56);
                let ph = 16.5_f32;
                let min_safe_x = fan_c.x + fan_r + 6.0;
                let px = if op_pt.x + 8.0 + pw <= pad_l + plot_w {
                    (op_pt.x + 8.0).max(min_safe_x)
                } else {
                    (op_pt.x - pw - 8.0).max(min_safe_x)
                }
                .min((w - pw - 4.0).max(min_safe_x));
                let py = if op_pt.y > pad_t + plot_h * 0.52 {
                    (op_pt.y - ph - 6.0).max(pad_t + 2.0)
                } else {
                    (op_pt.y + 7.0).min(plot_bottom - ph - 2.0)
                };
                if glass {
                    glass_pill_faded(
                        frame,
                        Point::new(px, py),
                        Size::new(pw, ph),
                        ph * 0.5,
                        glass_fill(0.16),
                        fade,
                    );
                } else {
                    let pill = Path::rounded_rectangle(
                        Point::new(px, py),
                        Size::new(pw, ph),
                        iced::border::Radius::from(if p.square_corners { 0.0 } else { 4.5 }),
                    );
                    frame.fill(&pill, rgba(p.ground, 0.90 * fade));
                    frame.stroke(
                        &pill,
                        Stroke::default()
                            .with_color(Color { a: 0.55 * fade, ..op_col })
                            .with_width(0.9),
                    );
                }
                frame.fill_text(canvas::Text {
                    content: lbl,
                    position: Point::new(px + pw * 0.5, py + ph * 0.5),
                    color: rgba(p.ink, fade),
                    size: iced::Pixels(9.5),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
        });

        // Layer 2b: Crisp 7-blade mini-fan emblem (cached when !spinning and quantized when spinning)
        let draw_fan_emblem = |frame: &mut Frame, theta: f32| {
            if glow > 0.05 && spinning {
                fill_radial_glow(frame, fan_c, fan_r * 1.45, curve_col, 0.24 * glow, 3);
            }
            if glass {
                frame.fill(&Path::circle(fan_c, fan_r), glass_shade(0.35));
                frame.fill(&Path::circle(fan_c, fan_r), glass_fill(0.05));
                frame.stroke(
                    &Path::circle(fan_c, fan_r),
                    Stroke::default().with_color(glass_fill(0.18)).with_width(1.0),
                );
            } else {
                frame.fill(&Path::circle(fan_c, fan_r), rgba(p.ground, 0.90));
                frame.stroke(
                    &Path::circle(fan_c, fan_r),
                    Stroke::default()
                        .with_color(Color {
                            a: 0.55,
                            ..curve_col
                        })
                        .with_width(1.05),
                );
            }

            let hub_r = fan_r * 0.28;
            let blade_fill = Color {
                a: if p.is_light { 0.32 } else { 0.36 },
                ..curve_col
            };
            let blade_edge = Color {
                a: 0.72,
                ..curve_hi
            };
            // Precomputed unit 7-blade vertices rotated by a single sin_cos() and batched into
            // 2 Paths (fill + leading edge) instead of 14 Paths & 70 trig calls.
            static UNIT_BLADES: std::sync::OnceLock<[[(f32, f32); 5]; 7]> =
                std::sync::OnceLock::new();
            let unit_blades = UNIT_BLADES.get_or_init(|| {
                let mut out = [[(0.0_f32, 0.0_f32); 5]; 7];
                for (b_idx, blade) in out.iter_mut().enumerate() {
                    let a0 = (b_idx as f32) * (2.0 * PI / 7.0);
                    let a_tip = a0 + 0.44;
                    let a_back = a0 + 0.14;
                    let (s0, c0) = a0.sin_cos();
                    let (st, ct) = a_tip.sin_cos();
                    let (sl, cl) = (a0 + 0.12).sin_cos();
                    let (sr, cr) = (a_tip + 0.16).sin_cos();
                    let (sb, cb) = a_back.sin_cos();
                    *blade = [
                        (c0 * 0.28, s0 * 0.28),
                        (cl * 0.62, sl * 0.62),
                        (ct * 0.84, st * 0.84),
                        (cr * 0.54, sr * 0.54),
                        (cb * 0.28, sb * 0.28),
                    ];
                }
                out
            });
            let (st, ct) = theta.sin_cos();
            let rot = |(ux, uy): (f32, f32)| {
                Point::new(
                    fan_c.x + (ux * ct - uy * st) * fan_r,
                    fan_c.y + (ux * st + uy * ct) * fan_r,
                )
            };
            let blades_fill = Path::new(|pb| {
                for blade in unit_blades {
                    pb.move_to(rot(blade[0]));
                    pb.quadratic_curve_to(rot(blade[1]), rot(blade[2]));
                    pb.quadratic_curve_to(rot(blade[3]), rot(blade[4]));
                    pb.close();
                }
            });
            frame.fill(&blades_fill, blade_fill);
            let blades_lead = Path::new(|pb| {
                for blade in unit_blades {
                    pb.move_to(rot(blade[0]));
                    pb.quadratic_curve_to(rot(blade[1]), rot(blade[2]));
                }
            });
            frame.stroke(
                &blades_lead,
                Stroke::default().with_color(blade_edge).with_width(0.8),
            );
            frame.fill(
                &Path::circle(fan_c, hub_r),
                if glass { curve_hi } else { rgb(p.well) },
            );
            frame.stroke(
                &Path::circle(fan_c, hub_r),
                Stroke::default()
                    .with_color(if glass { glass_fill(0.8) } else { curve_hi })
                    .with_width(0.9),
            );
        };

        // Quantize spinning fan rotation modulo 7-fold symmetry so hover & >24fps redraws hit cache.
        const BLADE_PITCH: f32 = 2.0 * PI / 7.0;
        let (theta_q, draw_theta) = if !spinning {
            (-1_i32, 0.35_f32)
        } else {
            let theta = phase * (1.8 + (live_duty / 100.0) * 6.4);
            let q = ((theta.rem_euclid(BLADE_PITCH) / BLADE_PITCH) * 24.0).round() as i32 % 24;
            (q, (q as f32) * (BLADE_PITCH / 24.0))
        };
        let mut fan_hasher = DefaultHasher::default();
        static_key.hash(&mut fan_hasher);
        spinning.hash(&mut fan_hasher);
        theta_q.hash(&mut fan_hasher);
        let fan_key = fan_hasher.finish();
        if state.fan_key.get() != fan_key {
            state.fan_cache.clear();
            state.fan_key.set(fan_key);
        }
        let fan_geom = state
            .fan_cache
            .draw(renderer, bounds.size(), |frame| draw_fan_emblem(frame, draw_theta));

        if glow > 0.05 {
            let mut pulse_frame = Frame::new(renderer, bounds.size());
            let pulse = 0.5 + 0.5 * (phase * 2.8).sin();
            pulse_frame.stroke(
                &Path::circle(op_pt, 5.2 + 3.2 * pulse),
                Stroke::default()
                    .with_color(Color {
                        a: (0.52 - 0.28 * pulse) * glow,
                        ..op_col
                    })
                    .with_width(1.1),
            );
            return vec![
                static_geom,
                curve_geom,
                probe_geom,
                fan_geom,
                pulse_frame.into_geometry(),
            ];
        }

        vec![static_geom, curve_geom, probe_geom, fan_geom]
}

/// Live-animated miniature gallery artwork swatch for all 20 built-in effects + Studio effects.
pub struct EffectThumbCanvas {
    pub effect: EffectId,
    pub color: [u8; 3],
    pub secondary: [u8; 3],
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub anim_t: f32,
    pub selected: bool,
    pub animated: bool,
}

/// A bundle of fine light trails in the colours of the current scene. Cache
/// the whole drawing between colour changes, including while telemetry updates.
pub struct SceneRibbon {
    pub accent: u32,
    pub ambient: [u8; 3],
}

impl<Message> canvas::Program<Message> for SceneRibbon {
    type State = CachedLayerState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        if bounds.width < 190.0 {
            return Vec::new();
        }
        let ambient = self.ambient.map(|c| c & 0xf0);
        let accent = self.accent & 0xf0f0f0;
        let key = (u64::from(accent) << 24) | u64::from(crate::theme::rgb_arr_to_hex(ambient));
        if state.key.replace(key) != key {
            state.cache.clear();
        }
        let ink = rgb(accent);
        let light = Color::from_rgb8(ambient[0], ambient[1], ambient[2]);
        vec![state.cache.draw(renderer, bounds.size(), |frame| {
            let w = bounds.width;
            let h = bounds.height;
            for i in 0..28 {
                let t = i as f32 / 27.0;
                let path = Path::new(|b| {
                    b.move_to(Point::new(0.0, h * 0.63));
                    b.bezier_curve_to(
                        Point::new(w * 0.26, h * (0.36 - t * 0.60)),
                        Point::new(w * 0.30, h * (1.45 - t * 0.73)),
                        Point::new(w * 0.53, h * (0.42 + t * 0.10)),
                    );
                    b.bezier_curve_to(
                        Point::new(w * 0.76, h * (t * 0.8 - 0.55)),
                        Point::new(w * 0.80, h * (1.1 - t * 0.33)),
                        Point::new(w, h * 0.45),
                    );
                });
                let a = 0.09 + 0.53 * (1.0 - t).powi(5);
                let shade = |c: Color, strength: f32| Color {
                    a: strength * a,
                    ..c
                };
                let spectrum = gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0))
                    .add_stop(0.0, shade(ink, 0.0))
                    .add_stop(0.24, shade(ink, 0.88))
                    .add_stop(0.47, shade(mix_color(ink, Color::WHITE, 0.32), 1.0))
                    .add_stop(0.70, shade(light, 1.0))
                    .add_stop(1.0, shade(light, 0.0));
                frame.stroke(
                    &path,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(spectrum)),
                        width: 1.2,
                        ..Stroke::default()
                    },
                );
            }
        })]
    }
}

impl EffectThumbCanvas {
    /// Sets bespoke primary & secondary colours for a Studio preset thumbnail so each
    /// Saved Studio Look displays its own unique glowing colour signature.
    pub fn with_custom_colors(mut self, primary: [u8; 3], secondary: [u8; 3]) -> Self {
        self.color = primary;
        self.secondary = secondary;
        self
    }

    /// Keep presets identifiable at small sizes, even when they share colours.
    fn draw_light_trails(
        &self,
        frame: &mut Frame,
        bg: &Path,
        bounds: Rectangle,
        [start, secondary]: [Color; 2],
        t: f32,
    ) {
        let w = bounds.width;
        let h = bounds.height;
        let end = if self.effect == EffectId::Solid {
            start
        } else {
            secondary
        };
        let base = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
            .add_stop(0.0, mix_color(start, Color::BLACK, 0.54))
            .add_stop(0.55, Color::from_rgb8(9, 10, 20))
            .add_stop(1.0, mix_color(end, Color::BLACK, 0.60));
        frame.fill(bg, Fill::from(Gradient::Linear(base)));

        // The entire bundle shares one set of colour stops.
        let stops: [Color; 7] = std::array::from_fn(|j| {
            let f = j as f32 / 6.0;
            if self.effect == EffectId::Rainbow {
                let [r, g, b] = airglow_core::effects::hsv_to_rgb(
                    (0.66 + f * 0.82 + t * 0.24).fract(),
                    0.95,
                    1.0,
                );
                Color::from_rgb(r, g, b)
            } else {
                mix_color(start, end, f)
            }
        });
        let drift = (t * 1.6).sin() * 0.12;
        for i in 0..16 {
            let k = i as f32 / 15.0;
            let path = Path::new(|b| {
                let pt = |x: f32, y: f32| Point::new(1.0 + (w - 2.0) * x, h * y);
                match self.effect {
                    EffectId::Solid => {
                        b.move_to(pt(0.0, 0.69 + k * 0.12));
                        b.bezier_curve_to(
                            pt(0.30, 0.24 + k * 0.72),
                            pt(0.70, 0.24 + k * 0.72),
                            pt(1.0, 0.69 + k * 0.12),
                        );
                    }
                    EffectId::Temperature => {
                        b.move_to(pt(0.0, 0.76 - k * 0.28));
                        b.bezier_curve_to(
                            pt(0.72, 0.88 - k * 0.25),
                            pt(0.45, 0.24 + drift + k * 0.68),
                            pt(1.0, 0.18 + k * 0.30),
                        );
                    }
                    EffectId::Rainbow => {
                        b.move_to(pt(0.0, 0.75 - k * 0.36));
                        b.bezier_curve_to(
                            pt(0.36, -0.46 + k * 1.12 + drift),
                            pt(0.62, 1.44 - k * 0.82),
                            pt(1.0, 0.24 + k * 0.35),
                        );
                    }
                    _ => {
                        b.move_to(pt(0.0, 0.68 - k * 0.25));
                        b.bezier_curve_to(
                            pt(0.45, 0.52 + drift - k * 0.92),
                            pt(0.52, 1.10 - k * 0.20),
                            pt(1.0, 0.24 + 0.28 * k),
                        );
                    }
                }
            });
            let mut g = gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0));
            let brightness = if i == 0 { 0.78 } else { 0.04 };
            for (j, hue) in stops.into_iter().enumerate() {
                let a = (1.0 - 0.88 * k) * if j == 0 || j == 6 { 0.12 } else { 1.0 };
                g = g.add_stop(
                    j as f32 / 6.0,
                    Color {
                        a,
                        ..mix_color(hue, Color::WHITE, brightness)
                    },
                );
            }
            frame.stroke(
                &path,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(g)),
                    width: (h * 0.04).clamp(1.0, 3.5),
                    ..Stroke::default()
                },
            );
        }
    }

    fn render_artwork(&self, frame: &mut Frame, bounds: Rectangle, t: f32, static_glass_rim: bool) {
        let w = bounds.width.max(10.0);
        let h = bounds.height.max(10.0);
        let (_, accent_hi) = resolve_accent(self.palette, self.accent_override);
        let corner_r = if self.palette.square_corners { 0.0 } else { 7.0 };
        let rad = iced::border::Radius::from(corner_r);

        // Inset by 0.5px so the rounded outer silhouette and specular rim never clip at canvas edges
        let bg = Path::rounded_rectangle(
            Point::new(0.5, 0.5),
            Size::new((w - 1.0).max(4.0), (h - 1.0).max(4.0)),
            rad,
        );
        frame.fill(&bg, Color::from_rgb8(10, 9, 18));

        let c1 = Color::from_rgb8(self.color[0], self.color[1], self.color[2]);
        let c2 = Color::from_rgb8(self.secondary[0], self.secondary[1], self.secondary[2]);

        match self.effect {
            EffectId::Solid | EffectId::Gradient | EffectId::Rainbow | EffectId::Temperature
                if is_aurora_palette(self.palette) && w >= 28.0 && h >= 16.0 =>
            {
                self.draw_light_trails(frame, &bg, bounds, [c1, c2], t);
            }
            EffectId::Solid => {
                let g = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                    .add_stop(0.0, mix_color(c1, Color::WHITE, 0.16))
                    .add_stop(0.55, c1)
                    .add_stop(1.0, mix_color(c1, Color::BLACK, 0.22));
                frame.fill(&bg, Fill::from(Gradient::Linear(g)));
            }
            EffectId::Breathing => {
                // Full-frame lush ambient breathing wash + expanding luminous halo rings
                let breath = 0.5 + 0.5 * (t * 1.9).sin();
                let c_deep = mix_color(c1, Color::from_rgb8(14, 10, 26), 0.72);
                let bg_g = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, c_deep)
                    .add_stop(0.5, mix_color(c1, c_deep, 0.45 - 0.25 * breath))
                    .add_stop(1.0, c_deep);
                frame.fill(&bg, Fill::from(Gradient::Linear(bg_g)));

                let center = Point::new(w * 0.5, h * 0.5);
                let safe_r = (h * 0.44).min(w * 0.36);
                // Contained breathing glows that stay cleanly inside the rounded thumbnail corners
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.32, h * 0.5),
                    safe_r * (0.95 + 0.20 * breath),
                    c1,
                    0.26 + 0.24 * breath,
                    4,
                );
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.68, h * 0.5),
                    safe_r * (0.95 + 0.20 * breath),
                    mix_color(c1, Color::from_rgb8(244, 166, 206), 0.25),
                    0.24 + 0.22 * breath,
                    4,
                );
                fill_radial_glow(
                    frame,
                    center,
                    safe_r * (0.85 + 0.25 * breath),
                    mix_color(c1, Color::WHITE, 0.22),
                    0.48 + 0.38 * breath,
                    5,
                );
                // Soft concentric breathing aura rings
                for &(mult, alpha) in &[(0.32_f32, 0.34_f32), (0.46, 0.18)] {
                    frame.stroke(
                        &Path::circle(center, h * (mult + 0.08 * breath)),
                        Stroke::default()
                            .with_color(Color {
                                a: alpha * (0.45 + 0.55 * breath),
                                ..mix_color(c1, Color::WHITE, 0.45)
                            })
                            .with_width(1.1),
                    );
                }
                frame.fill(
                    &Path::circle(center, h * (0.14 + 0.08 * breath)),
                    mix_color(c1, Color::WHITE, 0.48 + 0.25 * breath),
                );
            }
            EffectId::Cycle => {
                let h0 = (t * 0.14).fract();
                let h1 = (h0 + 0.18).fract();
                let [r0, g0, b0] = airglow_core::effects::hsv_to_rgb(h0, 0.92, 0.95);
                let [r1, g1, b1] = airglow_core::effects::hsv_to_rgb(h1, 0.92, 0.85);
                let g = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, Color::from_rgb(r0, g0, b0))
                    .add_stop(1.0, Color::from_rgb(r1, g1, b1));
                frame.fill(&bg, Fill::from(Gradient::Linear(g)));
            }
            EffectId::Rainbow => {
                let mut g = gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0));
                let stops = 7;
                for i in 0..stops {
                    let frac = i as f32 / (stops - 1) as f32;
                    let hue = (frac + t * 0.32).fract();
                    let [r, gr, b] = airglow_core::effects::hsv_to_rgb(hue, 0.95, 0.96);
                    g = g.add_stop(frac, Color::from_rgb(r, gr, b));
                }
                frame.fill(&bg, Fill::from(Gradient::Linear(g)));
            }
            EffectId::Gradient => {
                let shift = 0.5 + 0.35 * (t * 1.1).sin();
                let g = gradient::Linear::new(Point::new(0.0, 0.0), Point::new(w, h * 0.85))
                    .add_stop(0.0, c1)
                    .add_stop(shift.clamp(0.15, 0.85), mix_color(c1, c2, 0.5))
                    .add_stop(1.0, c2);
                frame.fill(&bg, Fill::from(Gradient::Linear(g)));
            }
            EffectId::Comet => {
                // Full-width sweeping orbital comet with lush glowing crescent tail + ember sparks
                let sky = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, Color::from_rgb8(10, 12, 24))
                    .add_stop(0.5, mix_color(Color::from_rgb8(14, 16, 30), c1, 0.12))
                    .add_stop(1.0, Color::from_rgb8(12, 10, 22));
                frame.fill(&bg, Fill::from(Gradient::Linear(sky)));

                let cx = w * 0.5;
                let cy = h * 0.52;
                let rx = w * 0.37;
                let ry = h * 0.33;
                let orbit_pt = |a: f32| {
                    let (sa, ca) = a.sin_cos();
                    Point::new(cx + ca * rx, cy + sa * ry)
                };

                // Subtle illuminated orbital ring
                let track = Path::new(|b| {
                    let steps = 24;
                    for i in 0..=steps {
                        let a = (i as f32 / steps as f32) * 2.0 * PI;
                        let pt = orbit_pt(a);
                        if i == 0 {
                            b.move_to(pt);
                        } else {
                            b.line_to(pt);
                        }
                    }
                    b.close();
                });
                frame.stroke(
                    &track,
                    Stroke::default()
                        .with_color(Color { a: 0.16, ..c1 })
                        .with_width(1.6),
                );

                let head_a = t * 2.6;
                const SEGS: usize = 14;
                const HALF: usize = SEGS / 2;
                let tail_arc = 3.6_f32;
                let accent_tail = mix_color(c1, Color::from_rgb8(255, 196, 132), 0.32);

                // Evaluate comet orbit points once on the stack and render as two gradient
                // polylines per layer (tail half + bright front half) instead of 28 Path::lines.
                let mut pts = [Point::ORIGIN; SEGS + 1];
                for (i, slot) in pts.iter_mut().enumerate() {
                    let f = i as f32 / SEGS as f32;
                    *slot = orbit_pt(head_a - tail_arc * (1.0 - f));
                }
                let tail_half = Path::new(|b| {
                    b.move_to(pts[0]);
                    for &pt in &pts[1..=HALF] {
                        b.line_to(pt);
                    }
                });
                let front_half = Path::new(|b| {
                    b.move_to(pts[HALF]);
                    for &pt in &pts[HALF + 1..] {
                        b.line_to(pt);
                    }
                });
                let mid_core = mix_color(c1, Color::WHITE, 0.16);
                let head_core = mix_color(c1, Color::WHITE, 0.65);

                // Outer glow (tail -> mid -> head)
                let glow_tail_g = gradient::Linear::new(pts[0], pts[HALF])
                    .add_stop(0.0, Color { a: 0.0, ..c1 })
                    .add_stop(1.0, Color { a: 0.10, ..c1 });
                frame.stroke(
                    &tail_half,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(glow_tail_g)),
                        width: 4.5,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
                let glow_front_g = gradient::Linear::new(pts[HALF], pts[SEGS])
                    .add_stop(0.0, Color { a: 0.10, ..c1 })
                    .add_stop(1.0, Color { a: 0.28, ..c1 });
                frame.stroke(
                    &front_half,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(glow_front_g)),
                        width: 6.8,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
                // Bright inner streak
                let core_tail_g = gradient::Linear::new(pts[0], pts[HALF])
                    .add_stop(0.0, Color { a: 0.0, ..c1 })
                    .add_stop(1.0, Color { a: 0.34, ..mid_core });
                frame.stroke(
                    &tail_half,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(core_tail_g)),
                        width: 2.0,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
                let core_front_g = gradient::Linear::new(pts[HALF], pts[SEGS])
                    .add_stop(0.0, Color { a: 0.34, ..mid_core })
                    .add_stop(1.0, Color { a: 0.96, ..head_core });
                frame.stroke(
                    &front_half,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(core_front_g)),
                        width: 3.2,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );

                // Subtle counter-orbiting warm echo comet as one gradient polyline
                let echo_a = head_a + PI;
                let mut echo_pts = [Point::ORIGIN; 8];
                for (i, slot) in echo_pts.iter_mut().enumerate() {
                    let f = i as f32 / 7.0;
                    *slot = orbit_pt(echo_a - 1.6 * (1.0 - f));
                }
                let echo_path = Path::new(|b| {
                    b.move_to(echo_pts[0]);
                    for &pt in &echo_pts[1..] {
                        b.line_to(pt);
                    }
                });
                let echo_g = gradient::Linear::new(echo_pts[0], echo_pts[7])
                    .add_stop(0.0, Color { a: 0.0, ..accent_tail })
                    .add_stop(1.0, Color { a: 0.52, ..accent_tail });
                frame.stroke(
                    &echo_path,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(echo_g)),
                        width: 1.9,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );

                // Bright flaring head + trailing ember sparks
                let head_pt = pts[SEGS];
                fill_radial_glow(frame, head_pt, 10.5, c1, 0.80, 4);
                frame.fill(&Path::circle(head_pt, 2.7), Color::WHITE);
                for k in 1..=3 {
                    let sa = head_a - 0.28 * k as f32;
                    let sp = orbit_pt(sa);
                    let jitter_y = if k % 2 == 0 { -2.2 } else { 2.0 };
                    frame.fill(
                        &Path::circle(Point::new(sp.x, sp.y + jitter_y), 1.15),
                        Color {
                            a: 0.72 - k as f32 * 0.16,
                            ..mix_color(accent_tail, Color::WHITE, 0.5)
                        },
                    );
                }
            }
            EffectId::Aurora => {
                // Polar twilight indigo-violet sky + 3 undulating emerald/rose/violet curtains + twinkling stars
                let sky = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                    .add_stop(0.0, Color::from_rgb8(9, 12, 28))
                    .add_stop(1.0, Color::from_rgb8(14, 24, 38));
                frame.fill(&bg, Fill::from(Gradient::Linear(sky)));

                let ribbons = [
                    (0.46_f32, 0.16_f32, 1.15_f32, 0.0_f32, Color::from_rgb8(144, 92, 255), 0.42_f32),
                    (0.56_f32, 0.18_f32, 0.95_f32, 1.7_f32, Color::from_rgb8(244, 124, 194), 0.44_f32),
                    (0.64_f32, 0.15_f32, 1.30_f32, 3.1_f32, Color::from_rgb8(76, 242, 192), 0.58_f32),
                ];
                const SAMPLES: usize = 14;
                for (y_base, amp, spd, phase, col, alpha) in ribbons {
                    let pad_x = if self.palette.square_corners { 1.0 } else { 5.0 };
                    let pad_y = if self.palette.square_corners { 1.0 } else { 4.0 };
                    let mut crest = [Point::ORIGIN; SAMPLES + 1];
                    let span_x = (w - pad_x * 2.0).max(4.0);
                    for (i, slot) in crest.iter_mut().enumerate() {
                        let fx = i as f32 / SAMPLES as f32;
                        let wave = (fx * 4.8 + t * spd + phase).sin() * amp
                            + (fx * 9.2 - t * spd * 0.7 + phase).cos() * (amp * 0.35);
                        let py = ((y_base + wave) * h).clamp(pad_y + 2.0, h - pad_y);
                        *slot = Point::new(pad_x + fx * span_x, py);
                    }
                    let curtain = Path::new(|b| {
                        b.move_to(Point::new(pad_x, pad_y));
                        for &pt in &crest {
                            b.line_to(pt);
                        }
                        b.line_to(Point::new(w - pad_x, pad_y));
                        b.close();
                    });
                    let cg = gradient::Linear::new(Point::new(0.0, 2.0), Point::new(0.0, h * 0.92))
                        .add_stop(0.0, Color { a: 0.02, ..col })
                        .add_stop(0.55, Color { a: alpha * 0.55, ..col })
                        .add_stop(1.0, Color { a: alpha, ..col });
                    frame.fill(&curtain, Fill::from(Gradient::Linear(cg)));

                    let ridge = Path::new(|b| {
                        b.move_to(crest[0]);
                        for &pt in &crest[1..] {
                            b.line_to(pt);
                        }
                    });
                    frame.stroke(
                        &ridge,
                        Stroke::default()
                            .with_color(Color {
                                a: (alpha * 1.2).clamp(0.0, 0.9),
                                ..mix_color(col, Color::WHITE, 0.35)
                            })
                            .with_width(1.6)
                            .with_line_cap(LineCap::Round),
                    );
                }

                // Twinkling polar micro-stars
                for i in 0..8 {
                    let sx = ((i * 29 + 11) % 88 + 6) as f32 / 100.0 * w;
                    let sy = ((i * 19 + 7) % 44 + 8) as f32 / 100.0 * h;
                    let tw = 0.3 + 0.7 * (0.5 + 0.5 * (t * (1.8 + i as f32 * 0.3) + i as f32).sin());
                    frame.fill(
                        &Path::circle(Point::new(sx, sy), 0.95),
                        Color::from_rgba(1.0, 0.98, 1.0, 0.78 * tw),
                    );
                }
            }
            EffectId::FireflySwarm => {
                // Dusk plum meadow sky + drifting glowing golden/rose/mint fireflies
                let dusk = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                    .add_stop(0.0, Color::from_rgb8(24, 18, 38))
                    .add_stop(1.0, Color::from_rgb8(14, 12, 24));
                frame.fill(&bg, Fill::from(Gradient::Linear(dusk)));

                let bugs = [
                    (0.22_f32, 0.52_f32, 0.14_f32, 0.22_f32, 1.1_f32, 0.2_f32, Color::from_rgb8(255, 212, 124)),
                    (0.48_f32, 0.36_f32, 0.16_f32, 0.20_f32, 0.9_f32, 1.8_f32, Color::from_rgb8(248, 166, 200)),
                    (0.74_f32, 0.58_f32, 0.13_f32, 0.24_f32, 1.25_f32, 3.4_f32, Color::from_rgb8(255, 200, 118)),
                    (0.36_f32, 0.72_f32, 0.15_f32, 0.16_f32, 0.85_f32, 4.9_f32, Color::from_rgb8(165, 232, 210)),
                    (0.62_f32, 0.32_f32, 0.14_f32, 0.22_f32, 1.05_f32, 2.5_f32, Color::from_rgb8(255, 224, 152)),
                    (0.84_f32, 0.34_f32, 0.09_f32, 0.20_f32, 1.15_f32, 0.9_f32, Color::from_rgb8(244, 156, 194)),
                ];
                for (bx, by, ax, ay, spd, ph, col) in bugs {
                    let x = (bx + (t * spd + ph).sin() * ax) * w;
                    let y = (by + (t * spd * 1.25 + ph).cos() * ay) * h;
                    let tx = (bx + ((t - 0.18) * spd + ph).sin() * ax) * w;
                    let ty = (by + ((t - 0.18) * spd * 1.25 + ph).cos() * ay) * h;
                    let pulse = 0.35 + 0.65 * (0.5 + 0.5 * (t * spd * 2.1 + ph).sin()).powf(1.4);
                    // Faint glowing drift trail
                    frame.stroke(
                        &Path::line(Point::new(tx, ty), Point::new(x, y)),
                        Stroke::default()
                            .with_color(Color {
                                a: 0.24 * pulse,
                                ..col
                            })
                            .with_width(1.2)
                            .with_line_cap(LineCap::Round),
                    );
                    fill_radial_glow(frame, Point::new(x, y), h * 0.28, col, 0.55 * pulse, 3);
                    frame.fill(
                        &Path::circle(Point::new(x, y), 1.9),
                        Color {
                            a: 0.95 * pulse,
                            ..mix_color(col, Color::WHITE, 0.65)
                        },
                    );
                }
            }
            EffectId::CelestialOdyssey => {
                // Deep space indigo sky, violet/cyan nebula veils, radiant supernova core & concentric rings
                let sky = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, Color::from_rgb8(6, 7, 22))
                    .add_stop(0.55, Color::from_rgb8(20, 12, 46))
                    .add_stop(1.0, Color::from_rgb8(9, 18, 36));
                frame.fill(&bg, Fill::from(Gradient::Linear(sky)));

                let cx = w * (0.50 + 0.04 * (t * 0.6).sin());
                let cy = h * (0.50 + 0.04 * (t * 0.5).cos());
                let center = Point::new(cx, cy);

                // Soft diagonal violet & cyan nebula washes kept inside thumbnail bounds
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.28, h * 0.62),
                    h * 0.44,
                    Color::from_rgb8(168, 72, 232),
                    0.46,
                    3,
                );
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.74, h * 0.36),
                    h * 0.42,
                    Color::from_rgb8(54, 210, 255),
                    0.42,
                    3,
                );

                // Expanding supernova shockwave rings
                for (offset, col) in [
                    (0.0_f32, Color::from_rgb8(92, 236, 255)),
                    (0.5_f32, Color::from_rgb8(244, 126, 204)),
                ] {
                    let u = (t * 0.36 + offset).fract();
                    let rad = (h * 0.14 + u * h * 0.32).min(h * 0.44);
                    let alpha = (1.0 - u).powf(0.85) * 0.62;
                    frame.stroke(
                        &Path::circle(center, rad),
                        Stroke::default()
                            .with_color(Color { a: alpha, ..col })
                            .with_width(1.35),
                    );
                }

                // Luminous golden-white supernova starburst core
                fill_radial_glow(
                    frame,
                    center,
                    h * 0.32,
                    Color::from_rgb8(255, 208, 134),
                    0.68,
                    4,
                );
                frame.fill(
                    &Path::circle(center, 2.8),
                    Color::from_rgba(1.0, 0.98, 0.92, 0.96),
                );

                // Twinkling cosmic micro-stars
                for i in 0..10 {
                    let sx = ((i * 37 + 13) % 86 + 7) as f32 / 100.0 * w;
                    let sy = ((i * 23 + 9) % 78 + 11) as f32 / 100.0 * h;
                    let tw = 0.35 + 0.65 * (0.5 + 0.5 * (t * (1.7 + i as f32 * 0.25) + i as f32).sin());
                    frame.fill(
                        &Path::circle(Point::new(sx, sy), 0.95),
                        Color::from_rgba(0.96, 0.97, 1.0, 0.80 * tw),
                    );
                }
            }
            EffectId::AbyssalReef => {
                // Midnight-to-teal ocean depth gradient + aqua caustic ribbons + bioluminescent jellyfish
                let sea = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                    .add_stop(0.0, Color::from_rgb8(12, 74, 96))
                    .add_stop(0.45, Color::from_rgb8(8, 34, 68))
                    .add_stop(1.0, Color::from_rgb8(5, 11, 28));
                frame.fill(&bg, Fill::from(Gradient::Linear(sea)));

                // Sunlit aqua caustic crest along upper water
                let pad_x = if self.palette.square_corners { 1.0 } else { 5.0 };
                const SAMPLES: usize = 12;
                let mut caustic_pts = [Point::ORIGIN; SAMPLES + 1];
                let span_x = (w - pad_x * 2.0).max(4.0);
                for (i, slot) in caustic_pts.iter_mut().enumerate() {
                    let fx = i as f32 / SAMPLES as f32;
                    let py = (0.20 + 0.06 * (fx * 7.0 + t * 1.4).sin() + 0.04 * (fx * 11.0 - t * 1.1).cos()) * h;
                    *slot = Point::new(pad_x + fx * span_x, py.clamp(4.0, h * 0.42));
                }
                let crest = Path::new(|b| {
                    b.move_to(caustic_pts[0]);
                    for &pt in &caustic_pts[1..] {
                        b.line_to(pt);
                    }
                });
                frame.stroke(
                    &crest,
                    Stroke::default()
                        .with_color(Color::from_rgba(0.42, 0.98, 0.94, 0.52))
                        .with_width(1.6)
                        .with_line_cap(LineCap::Round),
                );

                // 3 drifting bioluminescent jellyfish domes with glowing tentacles
                let jellies = [
                    (0.26_f32, 0.52_f32, 0.0_f32, Color::from_rgb8(48, 240, 224)),
                    (0.56_f32, 0.44_f32, 2.1_f32, Color::from_rgb8(102, 206, 255)),
                    (0.80_f32, 0.56_f32, 4.0_f32, Color::from_rgb8(176, 118, 255)),
                ];
                for (jx, jy, ph, col) in jellies {
                    let pulse = 0.5 + 0.5 * (t * 1.5 + ph).sin();
                    let cx = (jx + 0.03 * (t * 0.8 + ph).sin()) * w;
                    let cy = (jy + 0.06 * (t * 1.1 + ph).cos()) * h;
                    let r = (h * (0.11 + 0.02 * pulse)).min(7.5);
                    fill_radial_glow(frame, Point::new(cx, cy), h * 0.28, col, 0.46 + 0.16 * pulse, 3);
                    let dome = Path::new(|b| {
                        b.arc(Arc {
                            center: Point::new(cx, cy),
                            radius: r,
                            start_angle: iced::Radians(std::f32::consts::PI),
                            end_angle: iced::Radians(std::f32::consts::TAU),
                        });
                        b.close();
                    });
                    frame.fill(
                        &dome,
                        Color {
                            a: 0.78,
                            ..mix_color(col, Color::WHITE, 0.35)
                        },
                    );
                    for k in -1..=1 {
                        let tx = cx + k as f32 * (r * 0.52);
                        let sway = (t * 2.2 + ph + k as f32).sin() * 2.0;
                        let bot_y = (cy + h * 0.24).min(h - 4.0);
                        frame.stroke(
                            &Path::line(Point::new(tx, cy + 1.0), Point::new(tx + sway, bot_y)),
                            Stroke::default()
                                .with_color(Color { a: 0.46, ..col })
                                .with_width(1.0)
                                .with_line_cap(LineCap::Round),
                        );
                    }
                }

                // Rising pearl micro-bubbles
                for i in 0..6 {
                    let bx = ((i * 23 + 12) % 84 + 8) as f32 / 100.0 * w;
                    let by = (1.0 - ((t * 0.22 + i as f32 * 0.19).fract())) * (h - 10.0) + 5.0;
                    frame.fill(
                        &Path::circle(Point::new(bx, by), 1.0),
                        Color::from_rgba(0.80, 0.99, 1.0, 0.60),
                    );
                }
            }
            EffectId::TempestNocturne => {
                // Stormy slate-indigo sky warming subtly to a dusky amber horizon + rain + forked lightning
                let storm = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                    .add_stop(0.0, Color::from_rgb8(10, 14, 34))
                    .add_stop(0.68, Color::from_rgb8(24, 30, 58))
                    .add_stop(1.0, Color::from_rgb8(96, 54, 48));
                frame.fill(&bg, Fill::from(Gradient::Linear(storm)));

                // Soft atmospheric storm glow behind bolt
                let bolt_x = w * 0.54;
                let flash = 0.58 + 0.42 * (0.5 + 0.5 * (t * 2.6).sin()).powi(2);
                fill_radial_glow(
                    frame,
                    Point::new(bolt_x, h * 0.44),
                    h * 0.46,
                    Color::from_rgb8(120, 170, 255),
                    0.48 * flash,
                    4,
                );

                // Slanted silver-cyan rain streaks
                for i in 0..7 {
                    let rx = ((i * 19 + 8) % 84 + 8) as f32 / 100.0 * w;
                    let ry0 = ((t * 0.9 + i as f32 * 0.23).fract() * (h - 14.0)) + 4.0;
                    let ry1 = (ry0 + h * 0.18).min(h - 4.0);
                    frame.stroke(
                        &Path::line(Point::new(rx, ry0), Point::new(rx - 2.6, ry1)),
                        Stroke::default()
                            .with_color(Color::from_rgba(0.68, 0.86, 1.0, 0.28))
                            .with_width(0.9)
                            .with_line_cap(LineCap::Round),
                    );
                }

                // Crisp forked lightning bolt kept cleanly inside thumbnail bounds
                let p0 = Point::new(bolt_x + 3.0, 4.0);
                let p1 = Point::new(bolt_x - 4.0, h * 0.34);
                let p2 = Point::new(bolt_x + 4.5, h * 0.54);
                let p3 = Point::new(bolt_x - 3.0, h - 5.0);
                let bolt = Path::new(|b| {
                    b.move_to(p0);
                    b.line_to(p1);
                    b.line_to(p2);
                    b.line_to(p3);
                });
                let fork = Path::new(|b| {
                    b.move_to(p2);
                    b.line_to(Point::new((bolt_x + 14.0).min(w - 6.0), h * 0.80));
                });
                frame.stroke(
                    &bolt,
                    Stroke::default()
                        .with_color(Color::from_rgba(0.58, 0.78, 1.0, 0.55 * flash))
                        .with_width(3.4)
                        .with_line_cap(LineCap::Round)
                        .with_line_join(LineJoin::Round),
                );
                frame.stroke(
                    &bolt,
                    Stroke::default()
                        .with_color(Color::from_rgba(0.98, 0.99, 1.0, 0.95 * flash))
                        .with_width(1.5)
                        .with_line_cap(LineCap::Round)
                        .with_line_join(LineJoin::Round),
                );
                frame.stroke(
                    &fork,
                    Stroke::default()
                        .with_color(Color::from_rgba(0.84, 0.92, 1.0, 0.78 * flash))
                        .with_width(1.1)
                        .with_line_cap(LineCap::Round),
                );
            }
            EffectId::SolarGenesis => {
                // Volcanic obsidian-crimson backdrop + coronal flare + dark eclipsing disc & diamond-ring corona
                let forge = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, Color::from_rgb8(26, 6, 8))
                    .add_stop(0.55, Color::from_rgb8(64, 16, 10))
                    .add_stop(1.0, Color::from_rgb8(18, 6, 8));
                frame.fill(&bg, Fill::from(Gradient::Linear(forge)));

                let center = Point::new(w * 0.50, h * 0.50);
                let disc_r = (h * 0.27).min(w * 0.22);

                // Warm coronal halo behind the eclipsed disc
                fill_radial_glow(
                    frame,
                    center,
                    h * 0.46,
                    Color::from_rgb8(255, 118, 36),
                    0.66,
                    4,
                );
                fill_radial_glow(
                    frame,
                    center,
                    h * 0.34,
                    Color::from_rgb8(255, 206, 106),
                    0.58,
                    3,
                );

                // Swirling coronal prominence arcs
                for (sign, rad_mul, col) in [
                    (1.0_f32, 1.28_f32, Color::from_rgb8(255, 146, 52)),
                    (-1.0_f32, 1.44_f32, Color::from_rgb8(244, 72, 62)),
                ] {
                    let start = t * 0.7 * sign;
                    let arc = Path::new(|b| {
                        b.arc(Arc {
                            center,
                            radius: (disc_r * rad_mul).min(h * 0.44),
                            start_angle: iced::Radians(start),
                            end_angle: iced::Radians(start + 2.2),
                        });
                    });
                    frame.stroke(
                        &arc,
                        Stroke::default()
                            .with_color(Color { a: 0.62, ..col })
                            .with_width(1.4)
                            .with_line_cap(LineCap::Round),
                    );
                }

                // Dark eclipsing lunar umbra + crisp golden coronal rim
                frame.fill(&Path::circle(center, disc_r), Color::from_rgb8(10, 6, 12));
                frame.stroke(
                    &Path::circle(center, disc_r),
                    Stroke::default()
                        .with_color(Color::from_rgba(1.0, 0.90, 0.64, 0.88))
                        .with_width(1.35),
                );

                // Blazing diamond-ring flare on eastern limb
                let dia = Point::new(center.x + disc_r * 0.92, center.y - disc_r * 0.36);
                let pulse = 0.78 + 0.22 * (t * 2.0).sin();
                fill_radial_glow(
                    frame,
                    dia,
                    h * 0.22,
                    Color::from_rgb8(255, 232, 168),
                    0.85 * pulse,
                    3,
                );
                frame.fill(
                    &Path::circle(dia, 2.3),
                    Color::from_rgba(1.0, 0.99, 0.94, 0.98),
                );
            }
            EffectId::MeteorShower => {
                // Deep starfield + 4 diagonally streaking comets with glowing ember trails
                let sky = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, Color::from_rgb8(8, 10, 22))
                    .add_stop(1.0, Color::from_rgb8(18, 12, 28));
                frame.fill(&bg, Fill::from(Gradient::Linear(sky)));

                for i in 0..9 {
                    let sx = ((i * 31 + 9) % 92 + 4) as f32 / 100.0 * w;
                    let sy = ((i * 43 + 17) % 86 + 7) as f32 / 100.0 * h;
                    frame.fill(
                        &Path::circle(Point::new(sx, sy), 0.75),
                        Color::from_rgba(0.95, 0.95, 1.0, 0.35),
                    );
                }

                let meteors = [
                    (0.18_f32, 0.0_f32, 0.65_f32, Color::from_rgb8(255, 198, 122)),
                    (0.55_f32, 0.32_f32, 0.78_f32, Color::from_rgb8(255, 126, 178)),
                    (0.84_f32, 0.61_f32, 0.58_f32, Color::from_rgb8(136, 226, 255)),
                    (0.38_f32, 0.80_f32, 0.72_f32, Color::from_rgb8(255, 168, 106)),
                ];
                for (start_x, offset, spd, col) in meteors {
                    let u = (t * spd + offset).fract();
                    let env = (u * PI).sin();
                    let head = Point::new(
                        (start_x - 0.10 + u * 0.48) * w,
                        (-0.10 + u * 1.18) * h,
                    );
                    let tail = Point::new(head.x - w * 0.22, head.y - h * 0.44);
                    let trail_g = gradient::Linear::new(tail, head)
                        .add_stop(0.0, Color { a: 0.0, ..col })
                        .add_stop(0.65, Color { a: 0.55 * env, ..col })
                        .add_stop(1.0, Color { a: 0.95 * env, ..mix_color(col, Color::WHITE, 0.7) });
                    frame.stroke(
                        &Path::line(tail, head),
                        Stroke {
                            style: canvas::Style::Gradient(Gradient::Linear(trail_g)),
                            width: 2.1,
                            line_cap: LineCap::Round,
                            ..Stroke::default()
                        },
                    );
                    fill_radial_glow(frame, head, 6.0, col, 0.65 * env, 3);
                    frame.fill(
                        &Path::circle(head, 1.9),
                        Color::from_rgba(1.0, 0.98, 0.94, 0.95 * env),
                    );
                }
            }
            EffectId::Heatmap => {
                // Smooth spatial thermal contour field shifting from cool mint/indigo to apricot/coral
                let base_g = gradient::Linear::new(Point::ORIGIN, Point::new(w, h * 0.4))
                    .add_stop(0.0, Color::from_rgb8(18, 42, 76))
                    .add_stop(0.45, Color::from_rgb8(42, 138, 146))
                    .add_stop(0.78, Color::from_rgb8(242, 152, 74))
                    .add_stop(1.0, Color::from_rgb8(236, 72, 78));
                frame.fill(&bg, Fill::from(Gradient::Linear(base_g)));

                let hx = w * (0.64 + 0.06 * (t * 0.9).sin());
                let hy = h * (0.48 + 0.06 * (t * 0.7).cos());
                let hot_pt = Point::new(hx, hy);
                fill_radial_glow(
                    frame,
                    hot_pt,
                    h * 0.44,
                    Color::from_rgb8(255, 86, 62),
                    0.68,
                    4,
                );
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.28, h * 0.52),
                    h * 0.42,
                    Color::from_rgb8(76, 224, 206),
                    0.46,
                    3,
                );
                // Crisp delicate thermal contour rings around hotspot (contained inside thumbnail)
                for ring in [0.18_f32, 0.31, 0.42] {
                    frame.stroke(
                        &Path::circle(hot_pt, h * ring),
                        Stroke::default()
                            .with_color(Color::from_rgba(1.0, 0.95, 0.88, 0.28 - ring * 0.32))
                            .with_width(0.9),
                    );
                }
            }
            EffectId::Temperature => {
                let grad = gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0))
                    .add_stop(0.0, Color::from_rgb8(0, 180, 255))
                    .add_stop(0.5, Color::from_rgb8(138, 92, 255))
                    .add_stop(1.0, Color::from_rgb8(255, 38, 12));
                frame.fill(&bg, Fill::from(Gradient::Linear(grad)));
                let sweep = 0.5 - 0.5 * (t * 1.4).cos();
                let nx = w * (0.14 + 0.72 * sweep);
                frame.stroke(
                    &Path::line(Point::new(nx, 5.0), Point::new(nx, h - 5.0)),
                    Stroke::default()
                        .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.30))
                        .with_width(5.0)
                        .with_line_cap(LineCap::Round),
                );
                frame.stroke(
                    &Path::line(Point::new(nx, 5.0), Point::new(nx, h - 5.0)),
                    Stroke::default()
                        .with_color(Color::WHITE)
                        .with_width(2.0)
                        .with_line_cap(LineCap::Round),
                );
            }
            EffectId::Screen => {
                let p0 = 0.72 + 0.28 * (t * 1.3).sin();
                let p1 = 0.72 + 0.28 * (t * 1.3 + 1.6).sin();
                let p2 = 0.72 + 0.28 * (t * 1.3 + 3.1).sin();
                let p3 = 0.72 + 0.28 * (t * 1.3 + 4.7).sin();
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.20, h * 0.50),
                    h * 0.52,
                    Color::from_rgb8(255, 95, 36),
                    0.55 * p0,
                    3,
                );
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.80, h * 0.50),
                    h * 0.52,
                    Color::from_rgb8(47, 130, 255),
                    0.55 * p1,
                    3,
                );
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.50, h * 0.16),
                    h * 0.42,
                    Color::from_rgb8(34, 224, 132),
                    0.45 * p2,
                    3,
                );
                fill_radial_glow(
                    frame,
                    Point::new(w * 0.50, h * 0.84),
                    h * 0.42,
                    Color::from_rgb8(168, 72, 255),
                    0.45 * p3,
                    3,
                );
                let mon = Path::rounded_rectangle(
                    Point::new(w * 0.23, h * 0.21),
                    Size::new(w * 0.54, h * 0.58),
                    iced::border::Radius::from(3.5),
                );
                frame.fill(&mon, Color::from_rgb8(24, 26, 34));
                frame.stroke(
                    &mon,
                    Stroke::default()
                        .with_color(Color::from_rgba8(230, 232, 240, 0.45))
                        .with_width(1.1),
                );
            }
            EffectId::Spectrum => {
                let bars = 8;
                let pad_x = 7.0;
                let gap = 2.5;
                let bw = ((w - pad_x * 2.0) - gap * (bars as f32 - 1.0)) / bars as f32;
                let max_h = (h - 10.0).max(6.0);
                for i in 0..bars {
                    let phase = t * 4.2 + i as f32 * 0.72;
                    let level = (0.24
                        + 0.44 * (0.5 + 0.5 * phase.sin())
                        + 0.26 * (0.5 + 0.5 * (phase * 1.7 + 0.9).cos()))
                    .clamp(0.16, 0.96);
                    let bh = max_h * level;
                    let x = pad_x + i as f32 * (bw + gap);
                    let y = h - 5.0 - bh;
                    let [r, g, b] = airglow_core::effects::hsv_to_rgb(
                        (0.62 - (i as f32 / bars as f32) * 0.56).clamp(0.0, 1.0),
                        0.95,
                        1.0,
                    );
                    let bar_col = Color::from_rgb(r, g, b);
                    frame.fill(
                        &Path::rounded_rectangle(
                            Point::new(x, y),
                            Size::new(bw.max(2.0), bh),
                            iced::border::Radius::from(1.2),
                        ),
                        bar_col,
                    );
                    frame.fill_rectangle(
                        Point::new(x, (y - 2.5).max(3.0)),
                        Size::new(bw.max(2.0), 1.5),
                        mix_color(bar_col, Color::WHITE, 0.65),
                    );
                }
            }
            EffectId::Pulse => {
                // Full-width beat soundwave rings + symmetrical acoustic wave + glowing beat core
                let beat_t = (t * 2.0).fract();
                let decay = (1.0 - beat_t).powf(2.0);
                let center = Point::new(w * 0.5, h * 0.5);
                let secondary_wave = mix_color(c1, Color::from_rgb8(244, 114, 182), 0.45);

                let bg_g = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, mix_color(Color::from_rgb8(12, 10, 24), c1, 0.14))
                    .add_stop(
                        0.5,
                        mix_color(
                            Color::from_rgb8(18, 12, 34),
                            secondary_wave,
                            0.22 + 0.18 * decay,
                        ),
                    )
                    .add_stop(1.0, mix_color(Color::from_rgb8(12, 10, 24), c1, 0.14));
                frame.fill(&bg, Fill::from(Gradient::Linear(bg_g)));

                // Symmetrical horizontal acoustic waveform across full tile width
                let wave_steps = 22;
                let wave_path = Path::new(|b| {
                    for i in 0..=wave_steps {
                        let fx = i as f32 / wave_steps as f32;
                        let env = (fx * PI).sin().max(0.0).powf(1.4);
                        let amp = h * (0.14 + 0.24 * decay) * env;
                        let y = h * 0.5 + (fx * 16.0 - t * 6.0).sin() * amp;
                        let pt = Point::new(fx * w, y);
                        if i == 0 {
                            b.move_to(pt);
                        } else {
                            b.line_to(pt);
                        }
                    }
                });
                frame.stroke(
                    &wave_path,
                    Stroke::default()
                        .with_color(Color {
                            a: 0.24 + 0.28 * decay,
                            ..c1
                        })
                        .with_width(3.2)
                        .with_line_cap(LineCap::Round),
                );
                frame.stroke(
                    &wave_path,
                    Stroke::default()
                        .with_color(Color {
                            a: 0.65 + 0.30 * decay,
                            ..mix_color(c1, Color::WHITE, 0.45)
                        })
                        .with_width(1.2)
                        .with_line_cap(LineCap::Round),
                );

                // 3 staggered expanding concentric soundwave ripples (contained inside rounded box)
                for k in 0..3 {
                    let phase = (beat_t + k as f32 / 3.0).fract();
                    let ring_r = h * (0.14 + 0.34 * phase);
                    let ring_col = if k % 2 == 0 { c1 } else { secondary_wave };
                    frame.stroke(
                        &Path::circle(center, ring_r),
                        Stroke::default()
                            .with_color(Color {
                                a: (1.0 - phase).powf(1.6) * 0.72,
                                ..mix_color(ring_col, Color::WHITE, 0.30)
                            })
                            .with_width(1.3),
                    );
                }

                let base_r = h * (0.16 + 0.10 * decay);
                fill_radial_glow(frame, center, h * 0.44, c1, 0.50 + 0.34 * decay, 4);
                frame.fill(
                    &Path::circle(center, base_r),
                    mix_color(c1, Color::WHITE, 0.46 + 0.28 * decay),
                );
            }
            EffectId::Studio => {
                // Full-width multi-layer composited artwork driven by bespoke primary/secondary colors
                let lum_of = |col: Color| 0.299 * col.r + 0.587 * col.g + 0.114 * col.b;
                let l1 = lum_of(c1);
                let l2 = lum_of(c2);

                // Ensure both ribbons stay luminous even if a preset has a very dark base or bg color
                let ribbon_a = if l1 < 0.14 && l2 >= 0.18 {
                    mix_color(c2, Color::from_rgb8(255, 110, 42), 0.45)
                } else if l1 < 0.14 {
                    Color::from_rgb8(0, 232, 206)
                } else {
                    c1
                };
                let ribbon_b = if l2 < 0.14 {
                    // Harmonic lively companion when secondary is near-black (e.g. default scene bg)
                    if ribbon_a.r > ribbon_a.b + 0.25 {
                        Color::from_rgb8(138, 86, 255)
                    } else {
                        Color::from_rgb8(255, 72, 186)
                    }
                } else {
                    c2
                };
                let ribbon_mid = mix_color(
                    mix_color(ribbon_a, ribbon_b, 0.5),
                    Color::WHITE,
                    0.22,
                );
                let deep_a = mix_color(Color::from_rgb8(12, 10, 24), ribbon_a, 0.34);
                let deep_b = mix_color(Color::from_rgb8(14, 10, 26), ribbon_b, 0.34);
                let deep_mid = mix_color(Color::from_rgb8(16, 12, 30), ribbon_mid, 0.28);

                let base_g = gradient::Linear::new(Point::ORIGIN, Point::new(w, h))
                    .add_stop(0.0, deep_a)
                    .add_stop(0.5, deep_mid)
                    .add_stop(1.0, deep_b);
                frame.fill(&bg, Fill::from(Gradient::Linear(base_g)));

                // Overlapping luminous plasma blobs across the full width
                let blobs = [
                    (0.18 + 0.10 * (t * 0.9).sin(), 0.48 + 0.14 * (t * 0.7).cos(), h * 0.66, ribbon_a),
                    (0.50 + 0.12 * (t * 0.8 + 1.5).cos(), 0.46 + 0.14 * (t * 1.0).sin(), h * 0.62, ribbon_mid),
                    (0.82 + 0.10 * (t * 0.65 + 2.4).sin(), 0.54 + 0.14 * (t * 0.9).cos(), h * 0.64, ribbon_b),
                ];
                for (nx, ny, r, col) in blobs {
                    fill_radial_glow(frame, Point::new(w * nx, h * ny), r, col, 0.54, 4);
                }

                // Flowing dual-ribbon artwork + blended highlight mid-wave
                for (phase, amp, col, stroke_w, alpha) in [
                    (1.05_f32, 0.15_f32, ribbon_mid, 1.0_f32, 0.42_f32),
                    (0.0_f32, 0.22_f32, ribbon_a, 1.35_f32, 0.92_f32),
                    (2.15_f32, 0.20_f32, ribbon_b, 1.35_f32, 0.92_f32),
                ] {
                    let ribbon = Path::new(|b| {
                        let steps = 16;
                        for i in 0..=steps {
                            let fx = i as f32 / steps as f32;
                            let y = h * (0.50 + amp * (fx * 5.2 + t * 1.4 + phase).sin());
                            let pt = Point::new(fx * w, y);
                            if i == 0 {
                                b.move_to(pt);
                            } else {
                                b.line_to(pt);
                            }
                        }
                    });
                    frame.stroke(
                        &ribbon,
                        Stroke::default()
                            .with_color(Color {
                                a: 0.34 * alpha,
                                ..col
                            })
                            .with_width(stroke_w * 3.1)
                            .with_line_cap(LineCap::Round),
                    );
                    frame.stroke(
                        &ribbon,
                        Stroke::default()
                            .with_color(Color {
                                a: alpha,
                                ..mix_color(col, Color::WHITE, 0.48)
                            })
                            .with_width(stroke_w)
                            .with_line_cap(LineCap::Round),
                    );
                }

                // Crisp top sparkle layer tinted by the blended preset highlight
                for i in 0..7 {
                    let sx = ((i * 23 + 11) % 86 + 7) as f32 / 100.0 * w;
                    let sy = ((i * 37 + 15) % 74 + 13) as f32 / 100.0 * h;
                    let tw =
                        0.35 + 0.65 * (0.5 + 0.5 * (t * (2.2 + i as f32 * 0.35) + i as f32).sin());
                    let pt = Point::new(sx, sy);
                    let sp_col = if i % 2 == 0 { ribbon_a } else { ribbon_b };
                    frame.fill(
                        &Path::circle(pt, 1.35),
                        Color {
                            a: 0.90 * tw,
                            ..mix_color(sp_col, Color::WHITE, 0.68)
                        },
                    );
                }
            }
            EffectId::Off => {
                let c = Point::new(w * 0.5, h * 0.5);
                let r = h * 0.25;
                let off_col = rgba(self.palette.ink_3, 0.65);
                let arc = Path::new(|b| {
                    b.arc(Arc {
                        center: c,
                        radius: r,
                        start_angle: iced::Radians(-60.0_f32.to_radians()),
                        end_angle: iced::Radians(240.0_f32.to_radians()),
                    });
                });
                frame.stroke(
                    &arc,
                    Stroke::default()
                        .with_color(off_col)
                        .with_width(1.6)
                        .with_line_cap(LineCap::Round),
                );
                frame.stroke(
                    &Path::line(
                        Point::new(c.x, c.y - r * 1.15),
                        Point::new(c.x, c.y - r * 0.2),
                    ),
                    Stroke::default()
                        .with_color(off_col)
                        .with_width(1.6)
                        .with_line_cap(LineCap::Round),
                );
            }
        }

        // Subtle inner glass highlight rim on static showcase thumbnails
        if static_glass_rim && !self.palette.square_corners && w >= 18.0 && h >= 14.0 {
            let inner_rim = Path::rounded_rectangle(
                Point::new(1.0, 1.0),
                Size::new((w - 2.0).max(2.0), (h - 2.0).max(2.0)),
                iced::border::Radius::from(5.0),
            );
            let rim_grad = gradient::Linear::new(Point::new(0.0, 1.0), Point::new(0.0, h - 1.0))
                .add_stop(
                    0.0,
                    Color::from_rgba(1.0, 1.0, 1.0, if self.selected { 0.28 } else { 0.18 }),
                )
                .add_stop(0.35, Color::from_rgba(1.0, 1.0, 1.0, 0.04))
                .add_stop(1.0, Color::from_rgba(0.0, 0.0, 0.0, 0.12));
            frame.stroke(
                &inner_rim,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(rim_grad)),
                    width: 1.0,
                    ..Stroke::default()
                },
            );
        }

        // Crisp subtle inner edge + selected accent outline. On glass the frosted card around
        // the thumbnail carries the selection ring, so a selected thumbnail only brightens its
        // hairline instead of drawing a second ring.
        let glass = is_aurora_palette(self.palette);
        let ring = self.selected && !glass;
        frame.stroke(
            &bg,
            Stroke::default()
                .with_color(if ring {
                    Color {
                        a: 0.90,
                        ..accent_hi
                    }
                } else if self.selected {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.22)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.08)
                })
                .with_width(if ring { 1.6 } else { 1.0 }),
        );
    }
}

impl<Message> canvas::Program<Message> for EffectThumbCanvas {
    type State = EffectThumbState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let is_truly_animated =
            self.animated && !matches!(self.effect, EffectId::Solid | EffectId::Off);
        // Quantize animated thumbnails to 24 Hz so hover/60Hz redraws hit cache;
        // Solid and Off always have t_q == 0 and stay permanently cached.
        let t_q = if is_truly_animated {
            (self.anim_t * 24.0).round() as i32
        } else {
            0
        };
        let key = EffectThumbKey {
            w_half: (bounds.width * 2.0).round() as i32,
            h_half: (bounds.height * 2.0).round() as i32,
            effect: self.effect,
            color: self.color,
            secondary: self.secondary,
            palette: PaletteVisualsKey::from_palette(self.palette),
            accent_override: self.accent_override,
            selected: self.selected,
            animated: self.animated,
            t_q,
        };
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }
        let draw_t = if is_truly_animated {
            t_q as f32 / 24.0
        } else if self.animated {
            0.0
        } else {
            1.35
        };
        let static_glass_rim = !self.animated;
        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            self.render_artwork(frame, bounds, draw_t, static_glass_rim);
        });
        vec![geom]
    }
}

/// Frosted glass panel used by the Aurora design preview: white haze lit from the top, a
/// hairline light edge that is brightest along the top, no shadow.
fn glass_preview_panel(frame: &mut Frame, origin: Point, size: Size, radius: f32, strength: f32) {
    let panel = Path::rounded_rectangle(origin, size, iced::border::Radius::from(radius));
    let plate = airglow_core::config::DesignId::Aurora.palette().panel;
    frame.fill(&panel, rgba(plate, 0.84 * strength));
    let edge = gradient::Linear::new(origin, Point::new(origin.x, origin.y + size.height))
        .add_stop(0.0, glass_fill(0.34))
        .add_stop(0.4, glass_fill(0.12))
        .add_stop(1.0, glass_fill(0.08));
    frame.stroke(
        &panel,
        Stroke {
            style: canvas::Style::Gradient(Gradient::Linear(edge)),
            width: 1.0,
            ..Stroke::default()
        },
    );
}

/// Aurora preview: frosted panels floating over soft colour fields (the live accent, glacier
/// mint and rose) on near-black, matching the real Aurora backdrop.
#[allow(clippy::too_many_arguments)]
fn draw_aurora_preview(
    frame: &mut Frame,
    w: f32,
    h: f32,
    r_win: f32,
    p: DesignPalette,
    accent: Color,
    accent_hi: Color,
    selected: bool,
) {
    let mint = Color::from_rgb8(139, 232, 208);
    let rose = Color::from_rgb8(255, 156, 200);
    let lilac = Color::from_rgb8(176, 156, 255);
    let outer = Path::rounded_rectangle(
        Point::ORIGIN,
        Size::new(w, h),
        iced::border::Radius::from(r_win),
    );

    // 1. Ground + colour fields (linear washes stay inside the rounded window; the radial
    //    blooms are sized to sit fully inside it).
    frame.fill(&outer, rgb(p.ground));
    let field_a = gradient::Linear::new(Point::ORIGIN, Point::new(w * 0.62, h))
        .add_stop(0.0, Color { a: 0.31, ..accent })
        .add_stop(0.45, Color { a: 0.24, ..accent })
        .add_stop(1.0, Color { a: 0.0, ..accent });
    frame.fill(&outer, Fill::from(Gradient::Linear(field_a)));
    let field_b = gradient::Linear::new(Point::new(w, 0.0), Point::new(w * 0.50, h))
        .add_stop(0.0, Color { a: 0.23, ..mint })
        .add_stop(0.50, Color { a: 0.10, ..mint })
        .add_stop(1.0, Color { a: 0.0, ..mint });
    frame.fill(&outer, Fill::from(Gradient::Linear(field_b)));
    let field_c = gradient::Linear::new(Point::new(w * 0.92, h), Point::new(w * 0.55, h * 0.15))
        .add_stop(0.0, Color { a: 0.12, ..rose })
        .add_stop(0.55, Color { a: 0.06, ..rose })
        .add_stop(1.0, Color { a: 0.0, ..rose });
    frame.fill(&outer, Fill::from(Gradient::Linear(field_c)));
    let bloom_r = (h * 0.40).min(w * 0.2);
    fill_radial_glow(
        frame,
        Point::new(w * 0.26, h * 0.56),
        bloom_r,
        mix_color(accent, lilac, 0.25),
        0.36,
        16,
    );
    fill_radial_glow(
        frame,
        Point::new(w * 0.80, h * 0.44),
        bloom_r * 0.85,
        mint,
        0.20,
        14,
    );

    // 2. Frosted app bar.
    let bar_h = 18.0;
    let bar = Path::rounded_rectangle(
        Point::ORIGIN,
        Size::new(w, bar_h),
        iced::border::Radius {
            top_left: r_win,
            top_right: r_win,
            bottom_right: 0.0,
            bottom_left: 0.0,
        },
    );
    frame.fill(&bar, glass_fill(0.07));
    frame.stroke(
        &Path::line(Point::new(0.0, bar_h), Point::new(w, bar_h)),
        Stroke::default().with_color(glass_fill(0.12)).with_width(1.0),
    );
    frame.fill(&Path::circle(Point::new(10.0, bar_h * 0.5), 3.2), accent_hi);
    let tab = Path::rounded_rectangle(
        Point::new(17.0, 4.0),
        Size::new(28.0, 10.0),
        iced::border::Radius::from(5.0),
    );
    frame.fill(&tab, glass_fill(0.16));
    frame.stroke(&tab, Stroke::default().with_color(glass_fill(0.26)).with_width(0.8));
    frame.fill_rectangle(Point::new(22.0, 7.75), Size::new(18.0, 2.5), rgba(p.ink, 0.9));
    frame.fill_rectangle(Point::new(50.0, 7.75), Size::new(16.0, 2.5), rgba(p.ink_3, 0.6));
    let chip = Path::rounded_rectangle(
        Point::new(w - 30.0, 4.0),
        Size::new(24.0, 10.0),
        iced::border::Radius::from(5.0),
    );
    frame.fill(&chip, glass_fill(0.10));
    frame.stroke(&chip, Stroke::default().with_color(glass_fill(0.18)).with_width(0.8));
    frame.fill(&Path::circle(Point::new(w - 23.0, 9.0), 2.0), rgb(p.ok));

    // 3. Body: frosted telemetry panel (left) + frosted controls panel (right).
    let pad = 8.0;
    let body_y = bar_h + 7.0;
    let body_h = (h - body_y - 7.0).max(24.0);
    let left_w = ((w - pad * 3.0) * 0.54).max(30.0);
    let right_x = pad * 2.0 + left_w;
    let right_w = (w - right_x - pad).max(24.0);
    let r_card = 8.0;
    glass_preview_panel(frame, Point::new(pad, body_y), Size::new(left_w, body_h), r_card, 1.0);
    glass_preview_panel(
        frame,
        Point::new(right_x - 4.0, body_y),
        Size::new(right_w + 4.0, body_h),
        r_card,
        0.75,
    );

    frame.fill_text(canvas::Text {
        content: "46°".to_string(),
        position: Point::new(pad + 8.0, body_y + 5.0),
        color: rgb(p.ink),
        size: iced::Pixels(16.0),
        font: glass_numeral_font(),
        ..canvas::Text::default()
    });

    // Accent sparkline with a wash fading to clear.
    let sp_y0 = body_y + body_h - 6.0;
    let sp_pts = [
        Point::new(pad + 8.0, sp_y0 - 4.0),
        Point::new(pad + left_w * 0.30, sp_y0 - 11.0),
        Point::new(pad + left_w * 0.52, sp_y0 - 6.0),
        Point::new(pad + left_w * 0.74, sp_y0 - 15.0),
        Point::new(pad + left_w - 10.0, sp_y0 - 10.0),
    ];
    let (area, sp_path) = build_smooth_area_and_stroke(&sp_pts, sp_y0 + 1.0);
    let wash = gradient::Linear::new(Point::new(0.0, sp_y0 - 16.0), Point::new(0.0, sp_y0 + 1.0))
        .add_stop(0.0, Color { a: 0.34, ..accent_hi })
        .add_stop(1.0, Color { a: 0.0, ..accent_hi });
    frame.fill(&area, Fill::from(Gradient::Linear(wash)));
    frame.stroke(
        &sp_path,
        Stroke::default()
            .with_color(Color { a: 0.22, ..accent_hi })
            .with_width(4.0)
            .with_line_cap(LineCap::Round),
    );
    frame.stroke(
        &sp_path,
        Stroke::default()
            .with_color(accent_hi)
            .with_width(1.5)
            .with_line_cap(LineCap::Round),
    );
    frame.fill(&Path::circle(sp_pts[sp_pts.len() - 1], 2.1), Color::WHITE);

    // Primary capsule button, glass toggle, translucent meter.
    let btn_rect = Path::rounded_rectangle(
        Point::new(right_x + 2.0, body_y + 5.0),
        Size::new(right_w - 8.0, 14.0),
        iced::border::Radius::from(7.0),
    );
    let btn_g = gradient::Linear::new(
        Point::new(right_x, body_y + 5.0),
        Point::new(right_x, body_y + 19.0),
    )
    .add_stop(0.0, mix_color(accent, Color::WHITE, 0.22))
    .add_stop(1.0, accent);
    frame.fill(&btn_rect, Fill::from(Gradient::Linear(btn_g)));
    frame.fill_rectangle(
        Point::new(right_x + 2.0 + (right_w - 8.0) * 0.26, body_y + 10.75),
        Size::new((right_w - 8.0) * 0.48, 2.5),
        Color::from_rgb8(22, 15, 46),
    );

    let tog_y = body_y + 26.0;
    let tog = Path::rounded_rectangle(
        Point::new(right_x + 2.0, tog_y),
        Size::new(22.0, 11.0),
        iced::border::Radius::from(5.5),
    );
    frame.fill(&tog, Color { a: 0.55, ..accent });
    frame.stroke(&tog, Stroke::default().with_color(glass_fill(0.22)).with_width(0.8));
    frame.fill(&Path::circle(Point::new(right_x + 18.5, tog_y + 5.5), 3.8), Color::WHITE);
    frame.fill(&Path::circle(Point::new(right_x + 33.0, tog_y + 5.5), 2.5), rgb(p.ok));
    frame.fill(&Path::circle(Point::new(right_x + 42.0, tog_y + 5.5), 2.5), rgb(p.hot));

    let met_y = body_y + body_h - 13.0;
    let met_w = right_w - 8.0;
    let met = Path::rounded_rectangle(
        Point::new(right_x + 2.0, met_y),
        Size::new(met_w, 6.0),
        iced::border::Radius::from(3.0),
    );
    frame.fill(&met, glass_fill(0.12));
    let fill_w = met_w * 0.72;
    let met_fill = Path::rounded_rectangle(
        Point::new(right_x + 2.0, met_y),
        Size::new(fill_w, 6.0),
        iced::border::Radius::from(3.0),
    );
    let met_g = gradient::Linear::new(
        Point::new(right_x + 2.0, met_y),
        Point::new(right_x + 2.0 + fill_w, met_y),
    )
    .add_stop(0.0, Color { a: 0.65, ..accent })
    .add_stop(1.0, accent_hi);
    frame.fill(&met_fill, Fill::from(Gradient::Linear(met_g)));

    // Window edge: light catching the glass.
    if !selected {
        frame.stroke(&outer, Stroke::default().with_color(glass_fill(0.16)).with_width(1.0));
    }
}

/// Authentic miniature Airglow UI preview for all 13 `DesignId`s on Settings, cached via
/// `canvas::Cache` so unselected cards perform zero per-frame tessellation and honoring
/// `accent_override`!
pub struct DesignPreviewCanvas {
    pub chapters_dark: bool,
    pub design: DesignId,
    pub accent_override: Option<[u8; 3]>,
    pub selected: bool,
    pub anim_t: f32,
}

impl<Message> canvas::Program<Message> for DesignPreviewCanvas {
    type State = DesignPreviewState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let p = self.design.palette_for(self.chapters_dark);
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);
        let w = bounds.width.max(40.0);
        let h = bounds.height.max(40.0);
        let r_win = if p.square_corners {
            0.0
        } else {
            (p.radius_panel * 0.55).min(9.0)
        };

        let w_half = (w * 2.0).round() as i32;
        let h_half = (h * 2.0).round() as i32;
        let key = DesignPreviewKey {
            chapters_dark: self.chapters_dark,
            w_half,
            h_half,
            design: self.design,
            accent_override: self.accent_override,
            selected: self.selected,
        };
        if state.static_key.get() != Some(key) {
            state.static_cache.clear();
            state.static_key.set(Some(key));
        }

        let static_geom = state.static_cache.draw(renderer, bounds.size(), |frame| {
            if self.design == DesignId::Aurora {
                draw_aurora_preview(frame, w, h, r_win, p, accent, accent_hi, self.selected);
                return;
            }
            // Nightlight: tone-stepped, border-free surfaces lit by the accent.
            let nightlight = self.design == DesignId::Nightlight;
            let r_card = if p.square_corners {
                0.0
            } else {
                (p.radius_panel * 0.45).min(8.0)
            };
            let r_btn = if p.square_corners {
                0.0
            } else if matches!(
                self.design,
                DesignId::Spore | DesignId::Kiln | DesignId::Lumen | DesignId::Firefly
            ) {
                999.0
            } else if nightlight {
                6.0
            } else {
                p.radius_ctl.min(4.0)
            };

            // 1. Mini window ground
            let outer = Path::rounded_rectangle(
                Point::ORIGIN,
                bounds.size(),
                iced::border::Radius::from(r_win),
            );
            frame.fill(&outer, rgb(p.ground));

            // 2. Mini appbar strip at top
            let bar_h = 18.0;
            let bar_rect = Path::rectangle(Point::ORIGIN, Size::new(w, bar_h));
            if self.design == DesignId::Firefly {
                let appbar_g = gradient::Linear::new(Point::ORIGIN, Point::new(w, 0.0))
                    .add_stop(0.0, Color::from_rgb8(48, 37, 50))
                    .add_stop(0.5, Color::from_rgb8(38, 31, 48))
                    .add_stop(1.0, Color::from_rgb8(33, 28, 41));
                frame.fill(&bar_rect, Fill::from(Gradient::Linear(appbar_g)));
            } else if nightlight {
                // Same tone as the ground; the bar is set apart by a soft accent glow only.
                let bar = Path::rounded_rectangle(
                    Point::ORIGIN,
                    Size::new(w, bar_h),
                    iced::border::Radius {
                        top_left: r_win,
                        top_right: r_win,
                        bottom_right: 0.0,
                        bottom_left: 0.0,
                    },
                );
                frame.fill(&bar, mix_color(rgb(p.ground), rgb(p.panel), 0.45));
            } else {
                frame.fill(&bar_rect, rgb(p.panel));
            }
            if !nightlight {
                frame.stroke(
                    &Path::line(Point::new(0.0, bar_h), Point::new(w, bar_h)),
                    Stroke::default()
                        .with_color(if self.design == DesignId::Contrast {
                            rgb(p.line)
                        } else {
                            rgba(p.line, 0.65)
                        })
                        .with_width(if self.design == DesignId::Contrast {
                            1.5
                        } else {
                            1.0
                        }),
                );
            }

            // Mini brand dot + active tab marker + right temp pill
            let dot_col = if self.accent_override.is_some() {
                accent
            } else {
                match self.design {
                    DesignId::Firefly => Color::from_rgb8(242, 169, 196),
                    DesignId::Ascii => accent,
                    _ => accent_hi,
                }
            };
            frame.fill(&Path::circle(Point::new(10.0, bar_h * 0.5), 3.2), dot_col);
            if self.design == DesignId::Firefly {
                let pill = Path::rounded_rectangle(
                    Point::new(19.0, 4.0),
                    Size::new(26.0, 10.0),
                    iced::border::Radius::from(5.0),
                );
                frame.fill(&pill, Color { a: 0.24, ..accent });
                frame.stroke(
                    &pill,
                    Stroke::default()
                        .with_color(Color { a: 0.50, ..accent })
                        .with_width(0.8),
                );
            } else if nightlight {
                // Selection is an accent wash, not a line.
                let pill = Path::rounded_rectangle(
                    Point::new(17.0, 4.0),
                    Size::new(28.0, 10.0),
                    iced::border::Radius::from(5.0),
                );
                frame.fill(&pill, Color { a: 0.20, ..accent });
                frame.fill_rectangle(
                    Point::new(22.0, 7.75),
                    Size::new(18.0, 2.5),
                    Color { a: 0.95, ..accent_hi },
                );
            } else {
                frame.fill_rectangle(
                    Point::new(20.0, 6.0),
                    Size::new(22.0, 4.5),
                    rgba(p.ink, 0.85),
                );
                frame.fill_rectangle(
                    Point::new(20.0, bar_h - 2.0),
                    Size::new(22.0, 2.0),
                    accent,
                );
            }
            frame.fill_rectangle(
                Point::new(48.0, 7.0),
                Size::new(16.0, 3.5),
                rgba(p.ink_3, 0.55),
            );
            let pill_bg = if p.is_light {
                Color::from_rgb8(22, 23, 26)
            } else {
                rgb(p.well)
            };
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(w - 30.0, 4.0),
                    Size::new(24.0, 10.0),
                    iced::border::Radius::from(if p.square_corners { 0.0 } else { 4.0 }),
                ),
                pill_bg,
            );
            frame.fill(
                &Path::circle(Point::new(w - 22.0, 9.0), 2.0),
                if self.design == DesignId::Firefly {
                    rgb(p.ok)
                } else {
                    Color::from_rgb8(233, 229, 218)
                },
            );

            // 3. Body split: Left mini telemetry plate + Right controls card
            let pad = 8.0;
            let body_y = bar_h + 7.0;
            let body_h = (h - body_y - 7.0).max(24.0);
            let left_w = ((w - pad * 3.0) * 0.54).max(30.0);
            let right_x = pad * 2.0 + left_w;
            let right_w = (w - right_x - pad).max(24.0);

            let left_card = Path::rounded_rectangle(
                Point::new(pad, body_y),
                Size::new(left_w, body_h),
                iced::border::Radius::from(r_card),
            );
            if self.design == DesignId::Graphite {
                let g = gradient::Linear::new(
                    Point::new(pad, body_y),
                    Point::new(pad, body_y + body_h),
                )
                .add_stop(0.0, Color::from_rgb8(40, 42, 46))
                .add_stop(0.35, rgb(p.panel))
                .add_stop(1.0, Color::from_rgb8(26, 27, 30));
                frame.fill(&left_card, Fill::from(Gradient::Linear(g)));
            } else if self.design == DesignId::Firefly {
                let g = gradient::Linear::new(
                    Point::new(pad, body_y),
                    Point::new(pad + left_w, body_y + body_h),
                )
                .add_stop(0.0, Color::from_rgb8(56, 46, 72))
                .add_stop(1.0, Color::from_rgb8(40, 33, 53));
                frame.fill(&left_card, Fill::from(Gradient::Linear(g)));
            } else if nightlight {
                // One tone up from the ground, no edge; the live accent warms its corner.
                frame.fill(&left_card, mix_color(rgb(p.panel), rgb(p.raised), 0.35));
                fill_radial_glow(
                    frame,
                    Point::new(pad + left_w * 0.80, body_y + body_h * 0.30),
                    (body_h * 0.62).min(left_w * 0.32),
                    accent,
                    0.13,
                    14,
                );
            } else {
                frame.fill(&left_card, rgb(p.panel));
            }

            // Design-specific structural motifs inside left panel
            match self.design {
                DesignId::Lumen => {
                    let grid_c = Color::from_rgba8(48, 44, 74, 0.7);
                    let mut gx = pad + 14.0;
                    while gx < pad + left_w {
                        frame.stroke(
                            &Path::line(
                                Point::new(gx, body_y),
                                Point::new(gx, body_y + body_h),
                            ),
                            Stroke::default().with_color(grid_c).with_width(0.8),
                        );
                        gx += 14.0;
                    }
                    let mut gy = body_y + 14.0;
                    while gy < body_y + body_h {
                        frame.stroke(
                            &Path::line(
                                Point::new(pad, gy),
                                Point::new(pad + left_w, gy),
                            ),
                            Stroke::default().with_color(grid_c).with_width(0.8),
                        );
                        gy += 14.0;
                    }
                }
                DesignId::Spore | DesignId::Darkroom => {
                    let grain_c = if self.design == DesignId::Spore {
                        rgba(0xe89f92, 0.14)
                    } else {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.10)
                    };
                    for i in 0..24 {
                        let gx =
                            pad + 4.0 + ((i * 29 + 7) % 100) as f32 / 100.0 * (left_w - 8.0);
                        let gy =
                            body_y + 4.0 + ((i * 47 + 13) % 100) as f32 / 100.0 * (body_h - 8.0);
                        frame.fill(&Path::circle(Point::new(gx, gy), 0.75), grain_c);
                    }
                }
                DesignId::Amber => {
                    let mut sy = body_y + 2.0;
                    while sy < body_y + body_h {
                        frame.stroke(
                            &Path::line(
                                Point::new(pad, sy),
                                Point::new(pad + left_w, sy),
                            ),
                            Stroke::default()
                                .with_color(Color::from_rgba(0.0, 0.0, 0.0, 0.28))
                                .with_width(1.0),
                        );
                        sy += 3.0;
                    }
                }
                DesignId::Firefly => {
                    let glow_pt = Point::new(pad + left_w - 12.0, body_y + 12.0);
                    fill_radial_glow(frame, glow_pt, 14.0, accent, 0.42, 4);
                    frame.fill(&Path::circle(glow_pt, 2.2), accent_hi);
                    frame.fill(
                        &Path::circle(Point::new(pad + left_w - 20.0, body_y + 16.0), 1.6),
                        Color::from_rgb8(242, 169, 196),
                    );
                }
                _ => {}
            }

            // Border rules per design
            match self.design {
                DesignId::Midnight | DesignId::Nightlight => {}
                DesignId::Rim => {
                    frame.stroke(
                        &Path::line(
                            Point::new(pad, body_y),
                            Point::new(pad + left_w, body_y),
                        ),
                        Stroke::default().with_color(rgb(p.line)).with_width(1.0),
                    );
                    let tl = Path::new(|b| {
                        b.move_to(Point::new(pad, body_y + 7.0));
                        b.line_to(Point::new(pad, body_y));
                        b.line_to(Point::new(pad + 7.0, body_y));
                    });
                    let br = Path::new(|b| {
                        b.move_to(Point::new(pad + left_w - 7.0, body_y + body_h));
                        b.line_to(Point::new(pad + left_w, body_y + body_h));
                        b.line_to(Point::new(pad + left_w, body_y + body_h - 7.0));
                    });
                    frame.stroke(
                        &tl,
                        Stroke::default().with_color(rgb(p.ink_3)).with_width(1.1),
                    );
                    frame.stroke(
                        &br,
                        Stroke::default().with_color(rgb(p.ink_3)).with_width(1.1),
                    );
                }
                DesignId::Darkroom => {
                    frame.stroke(
                        &Path::line(
                            Point::new(pad, body_y + 12.0),
                            Point::new(pad + left_w, body_y + 12.0),
                        ),
                        Stroke::default().with_color(rgb(p.line)).with_width(1.0),
                    );
                }
                _ => {
                    frame.stroke(
                        &left_card,
                        Stroke::default()
                            .with_color(rgb(p.line))
                            .with_width(if self.design == DesignId::Contrast {
                                1.8
                            } else {
                                1.0
                            }),
                    );
                }
            }

            if self.design == DesignId::Ascii {
                frame.fill_text(canvas::Text {
                    content: "+".to_string(),
                    position: Point::new(pad + 2.0, body_y - 1.0),
                    color: accent,
                    size: iced::Pixels(10.0),
                    ..canvas::Text::default()
                });
                frame.fill_text(canvas::Text {
                    content: "+".to_string(),
                    position: Point::new(pad + left_w - 8.0, body_y + body_h - 11.0),
                    color: accent,
                    size: iced::Pixels(10.0),
                    ..canvas::Text::default()
                });
            }

            frame.fill_text(canvas::Text {
                content: "46°".to_string(),
                position: Point::new(pad + 8.0, body_y + 6.0),
                color: rgb(p.ink),
                size: iced::Pixels(15.0),
                ..canvas::Text::default()
            });

            let spark_col = match self.design {
                DesignId::Firefly => Color::from_rgb8(165, 222, 206),
                DesignId::Nightlight => Color::from_rgb8(143, 227, 200),
                DesignId::Neon => Color::from_rgb8(47, 230, 255),
                DesignId::Rim => Color::from_rgb8(109, 176, 244),
                DesignId::Ascii | DesignId::Midnight => accent,
                _ => rgb(p.ink_2),
            };
            let sp_y0 = body_y + body_h - 6.0;
            let sp_pts = [
                Point::new(pad + 8.0, sp_y0 - 4.0),
                Point::new(pad + left_w * 0.30, sp_y0 - 11.0),
                Point::new(pad + left_w * 0.52, sp_y0 - 6.0),
                Point::new(pad + left_w * 0.74, sp_y0 - 15.0),
                Point::new(pad + left_w - 10.0, sp_y0 - 10.0),
            ];
            let sp_path = build_smooth_curve_path(&sp_pts, None);
            if matches!(
                self.design,
                DesignId::Firefly | DesignId::Neon | DesignId::Amber
            ) {
                frame.stroke(
                    &sp_path,
                    Stroke::default()
                        .with_color(Color {
                            a: 0.25,
                            ..spark_col
                        })
                        .with_width(4.5)
                        .with_line_cap(LineCap::Round),
                );
            }
            frame.stroke(
                &sp_path,
                Stroke::default()
                    .with_color(spark_col)
                    .with_width(1.6)
                    .with_line_cap(LineCap::Round),
            );
            let head = sp_pts[sp_pts.len() - 1];
            frame.fill(
                &Path::circle(head, 2.0),
                mix_color(spark_col, Color::WHITE, 0.5),
            );

            // 4. Right side: Mini primary button + toggle + segmented/heat meter
            let btn_h = 16.0;
            let btn_rect = Path::rounded_rectangle(
                Point::new(right_x, body_y + 2.0),
                Size::new(right_w, btn_h),
                iced::border::Radius::from(r_btn),
            );
            if self.design == DesignId::Neon {
                fill_radial_glow(
                    frame,
                    Point::new(right_x + right_w * 0.5, body_y + 10.0),
                    right_w * 0.52,
                    accent,
                    0.30,
                    4,
                );
            }
            if self.design == DesignId::Ascii {
                frame.stroke(
                    &btn_rect,
                    Stroke::default().with_color(accent).with_width(1.1),
                );
                frame.fill_text(canvas::Text {
                    content: "[SET]".to_string(),
                    position: Point::new(right_x + 6.0, body_y + 4.0),
                    color: accent_hi,
                    size: iced::Pixels(9.5),
                    ..canvas::Text::default()
                });
            } else {
                frame.fill(&btn_rect, accent);
                let btn_ink = if p.is_light {
                    Color::from_rgb8(255, 250, 240)
                } else if self.design == DesignId::Firefly {
                    Color::from_rgb8(55, 36, 31)
                } else if nightlight {
                    Color::from_rgb8(38, 20, 10)
                } else {
                    Color::from_rgb8(18, 16, 14)
                };
                frame.fill_rectangle(
                    Point::new(right_x + right_w * 0.24, body_y + 8.5),
                    Size::new(right_w * 0.52, 3.0),
                    btn_ink,
                );
            }

            // Mini toggle row
            let tog_y = body_y + 25.0;
            let tog_r = Path::rounded_rectangle(
                Point::new(right_x, tog_y),
                Size::new(22.0, 11.0),
                iced::border::Radius::from(if p.square_corners { 0.0 } else { 999.0 }),
            );
            frame.fill(&tog_r, Color { a: 0.25, ..accent });
            frame.stroke(
                &tog_r,
                Stroke::default().with_color(accent).with_width(1.0),
            );
            frame.fill(
                &Path::circle(Point::new(right_x + 16.0, tog_y + 5.5), 3.6),
                accent_hi,
            );
            frame.fill(
                &Path::circle(Point::new(right_x + 31.0, tog_y + 5.5), 2.5),
                rgb(p.ok),
            );
            frame.fill(
                &Path::circle(Point::new(right_x + 40.0, tog_y + 5.5), 2.5),
                rgb(p.hot),
            );

            // Mini meter bar at bottom-right
            let met_y = body_y + body_h - 11.0;
            let met_h = 7.0;
            let met_bg = Path::rounded_rectangle(
                Point::new(right_x, met_y),
                Size::new(right_w, met_h),
                iced::border::Radius::from(if p.square_corners { 0.0 } else { 4.0 }),
            );
            frame.fill(&met_bg, rgb(p.well));
            let fill_w = right_w * 0.72;
            if self.design == DesignId::Kiln && self.accent_override.is_none() {
                let heat = gradient::Linear::new(
                    Point::new(right_x, met_y),
                    Point::new(right_x + fill_w, met_y),
                )
                .add_stop(0.0, Color::from_rgb8(138, 5, 13))
                .add_stop(0.55, Color::from_rgb8(255, 138, 0))
                .add_stop(1.0, Color::from_rgb8(255, 249, 219));
                let fill_r = Path::rounded_rectangle(
                    Point::new(right_x, met_y),
                    Size::new(fill_w, met_h),
                    iced::border::Radius::from(4.0),
                );
                frame.fill(&fill_r, Fill::from(Gradient::Linear(heat)));
            } else if self.design == DesignId::Ascii {
                let mut bx = right_x + 1.0;
                while bx + 4.0 < right_x + fill_w {
                    frame.fill_rectangle(
                        Point::new(bx, met_y + 1.0),
                        Size::new(4.0, met_h - 2.0),
                        accent,
                    );
                    bx += 6.0;
                }
            } else {
                let mcol = if self.design == DesignId::Firefly && self.accent_override.is_none() {
                    Color::from_rgb8(165, 222, 206)
                } else {
                    accent
                };
                let fill_r = Path::rounded_rectangle(
                    Point::new(right_x, met_y),
                    Size::new(fill_w, met_h),
                    iced::border::Radius::from(if p.square_corners { 0.0 } else { 4.0 }),
                );
                frame.fill(&fill_r, mcol);
            }

            // Static outer border when NOT selected (zero dynamic work!)
            if !self.selected {
                frame.stroke(
                    &outer,
                    Stroke::default()
                        .with_color(rgba(p.line, 0.75))
                        .with_width(1.0),
                );
            }
        });

        if !self.selected {
            return vec![static_geom];
        }

        // Cached pulsing selection border only for the active card (zero re-tessellation when frozen)
        let pulse_raw = 0.78 + 0.22 * (self.anim_t * 2.4).sin();
        let pulse_q = if self.anim_t == 0.0 {
            0
        } else {
            (pulse_raw * 64.0).round() as i32
        };
        let bkey = DesignPreviewBorderKey {
            w_half,
            h_half,
            design: self.design,
            accent_override: self.accent_override,
            pulse_q,
        };
        if state.border_key.get() != Some(bkey) {
            state.border_cache.clear();
            state.border_key.set(Some(bkey));
        }
        let pulse = if pulse_q == 0 {
            0.78
        } else {
            pulse_q as f32 / 64.0
        };
        let sel_geom = state.border_cache.draw(renderer, bounds.size(), |sel_frame| {
            let outer = Path::rounded_rectangle(
                Point::ORIGIN,
                bounds.size(),
                iced::border::Radius::from(r_win),
            );
            sel_frame.stroke(
                &outer,
                Stroke::default()
                    .with_color(Color {
                        a: pulse,
                        ..accent_hi
                    })
                    .with_width(1.8),
            );
        });
        vec![static_geom, sel_geom]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ys(n: usize) -> Vec<f32> {
        (0..n).map(|i| 10.0 + i as f32).collect()
    }

    #[test]
    fn settled_series_spans_the_plot_with_the_head_on_the_right_edge() {
        let ys = ys(5);
        let (body, head) = layout_live_series(&ys, 10.0, 100.0, 1.0, 1.0, false, 1.0).unwrap();
        assert_eq!(body.len(), 4);
        assert!((body[0].x - 10.0).abs() < 1e-4);
        assert!((body[3].x - 85.0).abs() < 1e-4);
        assert_eq!(head, Point::new(110.0, 14.0));
    }

    #[test]
    fn glide_starts_where_the_previous_sample_left_off() {
        // Full history: right after a sample the old newest reading still sits on the right
        // edge; by the next sample the new one has arrived there.
        let ys = ys(5);
        let (body0, head0) = layout_live_series(&ys, 0.0, 100.0, 0.0, 0.0, false, 1.0).unwrap();
        assert_eq!(head0, Point::new(100.0, ys[3]));
        assert!(body0.iter().all(|p| p.x < 100.0));
        assert!((body0[0].x - 25.0).abs() < 1e-3, "scrolled in by one step");
        let (_, head1) = layout_live_series(&ys, 0.0, 100.0, 1.0, 1.0, false, 1.0).unwrap();
        assert_eq!(head1, Point::new(100.0, ys[4]));

        // Filling history: the x scale compresses instead of scrolling.
        let (grow0, _) = layout_live_series(&ys, 0.0, 100.0, 0.0, 0.0, true, 1.0).unwrap();
        assert!(grow0[0].x.abs() < 1e-4);
        assert!((grow0[1].x - 100.0 / 3.0).abs() < 1e-3);
    }

    #[test]
    fn reveal_cuts_the_line_and_rides_the_pen() {
        let ys = ys(5);
        let (body, head) = layout_live_series(&ys, 0.0, 100.0, 1.0, 1.0, false, 0.5).unwrap();
        assert!(body.iter().all(|p| p.x <= 50.0));
        assert!((head.x - 50.0).abs() < 1e-4);
        assert!(layout_live_series(&ys, 0.0, 100.0, 1.0, 1.0, false, 0.0).is_none());
    }

    #[test]
    fn glide_steps_stay_under_half_a_pixel() {
        assert_eq!(quantize_phase(1.0, 300, 280.0), 1.0);
        // ~0.94 px per sample: two body steps per sample.
        assert_eq!(quantize_phase(0.4, 300, 280.0), 0.0);
        assert_eq!(quantize_phase(0.6, 300, 280.0), 0.5);
        // Wide steps while the history fills are capped at 24 per sample.
        let q = quantize_phase(0.51, 4, 300.0);
        assert!((q - 12.0 / 24.0).abs() < 1e-5);
    }

    #[test]
    fn inline_mini_fan_curve_tracks_temp_unit_and_caps_points() {
        let pts = [
            CurvePoint { temp: 35, duty: 25 },
            CurvePoint { temp: 75, duty: 70 },
        ];
        let curve = MiniFanCurveCanvas::from_curve_points(
            &pts,
            Some(50.0),
            50.0,
            0.0,
            false,
            DesignId::Aurora.palette(),
            None,
            false,
        )
        .with_temp_unit(TempUnit::F);
        assert_eq!(curve.temp_unit, TempUnit::F);
        assert_eq!(curve.points_len, 2);
    }

    #[test]
    fn trace_keys_distinguish_fast_networks_and_small_energy_costs() {
        assert_ne!(hash_samples_fnv(&[2e6, 3e6]), hash_samples_fnv(&[3e6, 2e6]));
        assert_ne!(hash_samples_fnv(&[0.011]), hash_samples_fnv(&[0.012]));
    }

    #[test]
    fn glide_tracker_detects_interior_mutation_at_same_address() {
        let tracker = GlideTracker::default();
        let mut buf = vec![40.0_f32; 16];
        let (k1, _, _, max1, peak1) = tracker.observe_stats(&buf);
        assert_eq!(max1, 40.0);
        assert_eq!(peak1, 0);

        // Mutate interior index (neither 0, len/2, nor len-1) in place with identical ptr & len.
        buf[3] = 88.0;
        let (k2, _, _, max2, peak2) = tracker.observe_stats(&buf);
        assert_ne!(k1, k2);
        assert_eq!(max2, 88.0);
        assert_eq!(peak2, 3);
    }

    #[test]
    fn mini_curve_clip_preserves_safety_cliff_with_high_point() {
        let mut out = [(0.0_f32, 0.0_f32); 20];
        let safety_t = SAFETY_TEMP.min(95.0);
        let pts = [(35.0, 25.0), (75.0, 70.0), (99.0, 40.0)];
        let len = clip_mini_curve_pts(&pts, 25.0, 95.0, safety_t, &mut out);
        assert!(len >= 5);
        assert_eq!(out[len - 1], (95.0, 100.0));
        let expected_d = 70.0 + (40.0 - 70.0) * ((safety_t - 75.0) / (99.0 - 75.0));
        let pre_cliff = if safety_t < 95.0 {
            out[len - 3]
        } else {
            out[len - 2]
        };
        assert!((pre_cliff.0 - safety_t).abs() < 1e-4);
        assert!((pre_cliff.1 - expected_d).abs() < 1e-3);
        assert!(out[..len].iter().all(|&(t, _)| t <= 95.0));
    }

    #[test]
    fn aurora_power_series_stay_distinct_even_with_a_purple_lighting_accent() {
        use airglow_core::config::DesignId;
        let palette = DesignId::Aurora.palette();
        let colors = power_graph_colors(palette, Some([201, 184, 255]));
        assert_eq!(colors, power_graph_colors(palette, None));
        assert_ne!(colors.0, colors.1);
    }

    #[test]
    fn power_history_reports_only_observed_samples() {
        assert_eq!(power_history_label(0, 0), "Waiting for power data");
        assert_eq!(power_history_label(0, 1), "1 sample");
        assert_eq!(power_history_label(2, 2), "2 samples");
        assert_eq!(power_history_label(300, 0), "300 samples");
        assert_eq!(power_history_label(10, 7), "Samples · CPU 10 / GPU 7");
    }

    #[test]
    fn power_graph_max_watts_scales_dynamically_for_high_wattage_rigs() {
        assert_eq!(power_graph_max_watts(180.0), 250.0);
        assert_eq!(power_graph_max_watts(250.0), 250.0);
        assert_eq!(power_graph_max_watts(360.0), 420.0);
        assert_eq!(power_graph_max_watts(420.0), 420.0);
        assert_eq!(power_graph_max_watts(450.0), 500.0);
        assert_eq!(power_graph_max_watts(550.0), 600.0);
        assert_eq!(power_graph_max_watts(720.0), 800.0);
        assert_eq!(power_graph_max_watts(900.0), 1000.0);
        assert!(power_graph_max_watts(1000.0) >= 1000.0);
        assert_eq!(power_graph_max_watts(f32::NAN), 250.0);
    }
}
