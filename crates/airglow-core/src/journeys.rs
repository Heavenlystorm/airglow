//! Multi-minute choreographed lighting journeys (5-act seamless visual symphonies).
//!
//! Each journey runs 3m20s–3m40s at default speed (`speed = 40`), evolving smoothly
//! through five distinct acts across both 2D whole-rig coordinates (`norm_pos`) and
//! per-fan ring / strip geometry (`local`, `fan_index`), and loops seamlessly with
//! zero discontinuity across `t = duration_s -> 0.0`.

use std::f32::consts::{PI, TAU};

use crate::effects::{EffectId, SceneParams};
use crate::geometry::ZoneGeometry;

/// One named movement inside a multi-minute lighting journey.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JourneyAct {
    pub name: &'static str,
    pub summary: &'static str,
    pub start_s: f32,
    pub end_s: f32,
}

/// Static schedule metadata for a choreographed multi-minute journey.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JourneyMeta {
    pub duration_s: f32,
    pub acts: &'static [JourneyAct],
}

impl JourneyMeta {
    /// Returns the index of the act active at `t` (wrapped modulo `duration_s`).
    pub fn act_index_at(&self, t: f32) -> usize {
        let phase = t.rem_euclid(self.duration_s);
        for (idx, act) in self.acts.iter().enumerate() {
            if phase >= act.start_s && phase < act.end_s {
                return idx;
            }
        }
        self.acts.len().saturating_sub(1)
    }

    /// Returns `(act_index, act, local_progress_0_to_1)` at `t`.
    pub fn current_act(&self, t: f32) -> (usize, &'static JourneyAct, f32) {
        let phase = t.rem_euclid(self.duration_s);
        let idx = self.act_index_at(phase);
        let act = &self.acts[idx];
        let span = (act.end_s - act.start_s).max(1e-4);
        let local = ((phase - act.start_s) / span).clamp(0.0, 1.0);
        (idx, act, local)
    }
}

pub const CELESTIAL_ODYSSEY_META: JourneyMeta = JourneyMeta {
    duration_s: 210.0,
    acts: &[
        JourneyAct {
            name: "Deep Space Cradle",
            summary: "Midnight void with twinkling stars as indigo-violet nebula wisps awaken.",
            start_s: 0.0,
            end_s: 42.0,
        },
        JourneyAct {
            name: "Stellar Nursery",
            summary: "Domain-warped sapphire, orchid and rose-gold clouds ignite around protostars.",
            start_s: 42.0,
            end_s: 84.0,
        },
        JourneyAct {
            name: "Accretion Vortex",
            summary: "Spiral density waves pull light inward while orbital plasma races around every fan.",
            start_s: 84.0,
            end_s: 126.0,
        },
        JourneyAct {
            name: "Supernova Bloom",
            summary: "A white-gold singularity erupts in three radiant shockwaves across the rig.",
            start_s: 126.0,
            end_s: 168.0,
        },
        JourneyAct {
            name: "Starlight Afterglow",
            summary: "Gossamer turquoise and twilight-violet veils fade gently back into crisp starlight.",
            start_s: 168.0,
            end_s: 210.0,
        },
    ],
};

pub const ABYSSAL_REEF_META: JourneyMeta = JourneyMeta {
    duration_s: 200.0,
    acts: &[
        JourneyAct {
            name: "Sunlit Shallows",
            summary: "Dancing aqua caustics and warm golden sunbeams shimmer across turquoise water.",
            start_s: 0.0,
            end_s: 40.0,
        },
        JourneyAct {
            name: "Pelagic Descent",
            summary: "Surface light recedes as cobalt and glacial-cyan currents carry drifting plankton.",
            start_s: 40.0,
            end_s: 80.0,
        },
        JourneyAct {
            name: "Bioluminescent Drift",
            summary: "Translucent cyan and ultraviolet jellyfish pulse slowly across the midnight abyss.",
            start_s: 80.0,
            end_s: 120.0,
        },
        JourneyAct {
            name: "Abyssal Bloom",
            summary: "Electric turquoise and mint-orchid bioluminescent tides ripple through every zone.",
            start_s: 120.0,
            end_s: 160.0,
        },
        JourneyAct {
            name: "Rising Current",
            summary: "Luminous pearl bubbles lift upward from the depths, warming back into sunlit blue.",
            start_s: 160.0,
            end_s: 200.0,
        },
    ],
};

pub const TEMPEST_NOCTURNE_META: JourneyMeta = JourneyMeta {
    duration_s: 220.0,
    acts: &[
        JourneyAct {
            name: "Golden Dusk",
            summary: "Velvety amber, apricot and rose sunset clouds drift beneath a lavender twilight sky.",
            start_s: 0.0,
            end_s: 42.0,
        },
        JourneyAct {
            name: "Gathering Squall",
            summary: "Rolling slate-indigo thunderheads accelerate as distant heat lightning murmurs.",
            start_s: 42.0,
            end_s: 82.0,
        },
        JourneyAct {
            name: "Electric Tempest",
            summary: "Multi-stroke forked lightning flashes through slanted silver rain with thunder ripples.",
            start_s: 82.0,
            end_s: 132.0,
        },
        JourneyAct {
            name: "Silver Cloudbreak",
            summary: "Heavy rain eases into droplets as cool moonlit silver and sea-teal beams emerge.",
            start_s: 132.0,
            end_s: 176.0,
        },
        JourneyAct {
            name: "Dawn Horizon",
            summary: "Clear starlit indigo gently warms along the horizon back into golden twilight.",
            start_s: 176.0,
            end_s: 220.0,
        },
    ],
};

pub const SOLAR_GENESIS_META: JourneyMeta = JourneyMeta {
    duration_s: 210.0,
    acts: &[
        JourneyAct {
            name: "Obsidian Embers",
            summary: "Volcanic charcoal laced with breathing magma veins and rising golden sparks.",
            start_s: 0.0,
            end_s: 40.0,
        },
        JourneyAct {
            name: "Kiln Ignition",
            summary: "Convection currents sweep ruby and molten tangerine flame tongues around every fan.",
            start_s: 40.0,
            end_s: 82.0,
        },
        JourneyAct {
            name: "Coronal Prominence",
            summary: "Swirling solar granulation and blazing magnetic prominence arcs roar across the rig.",
            start_s: 82.0,
            end_s: 126.0,
        },
        JourneyAct {
            name: "Total Eclipse",
            summary: "A dark lunar shadow glides across the case, unveiling a diamond-ring corona.",
            start_s: 126.0,
            end_s: 168.0,
        },
        JourneyAct {
            name: "Cooling Forge",
            summary: "Liquid bronze and copper-rose twilight settles back into smoldering fissures.",
            start_s: 168.0,
            end_s: 210.0,
        },
    ],
};

/// Continuous piecewise-exponential pace multiplier anchored at `speed = 40 => 1.0`.
/// - `speed = 0`   => `0.35x` (~10 min meditative drift)
/// - `speed = 40`  => `1.00x` (canonical 3m20s–3m40s runtime)
/// - `speed = 100` => `2.50x` (~1m20s–1m28s brisk showcase)
pub fn journey_pace(speed: u8) -> f32 {
    let s = speed.min(100) as f32;
    if s <= 40.0 {
        0.35 * (1.0_f32 / 0.35).powf(s / 40.0)
    } else {
        2.5_f32.powf((s - 40.0) / 60.0)
    }
}

/// Effective wall-clock duration in seconds for a journey at the given `speed`.
pub fn effective_duration_s(base_s: f32, speed: u8) -> f32 {
    base_s / journey_pace(speed).max(1e-3)
}

/// Rotates an `[u8; 3]` RGB colour around the luminance axis by `deg` degrees.
pub fn rotate_hue_u8(c: [u8; 3], deg: u16) -> [u8; 3] {
    if deg.is_multiple_of(360) {
        return c;
    }
    let f = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0];
    let r = rotate_hue(f, deg);
    to_u8(r)
}

// ---------------------------------------------------------------------------
// Shared procedural math & filmic color science helpers
// ---------------------------------------------------------------------------

#[inline]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let u = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

#[inline]
fn smootherstep(e0: f32, e1: f32, x: f32) -> f32 {
    let u = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    u * u * u * (u * (u * 6.0 - 15.0) + 10.0)
}

#[inline]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let f = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

#[inline]
fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn scale3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

#[inline(always)]
fn to_u8(c: [f32; 3]) -> [u8; 3] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

const JOURNEY_CHUNK: usize = 64;

#[inline(always)]
fn fill_chunk_pos(pos_rot: PosRot2D, src: &[[f32; 2]], px: &mut [f32], py: &mut [f32]) {
    if !pos_rot.active {
        for (i, &p) in src.iter().enumerate() {
            px[i] = p[0];
            py[i] = p[1];
        }
    } else {
        for (i, &p) in src.iter().enumerate() {
            let r = pos_rot.apply(p);
            px[i] = r[0];
            py[i] = r[1];
        }
    }
}

#[inline(always)]
fn add_weighted(
    acc_r: &mut [f32],
    acc_g: &mut [f32],
    acc_b: &mut [f32],
    k: usize,
    a: [f32; 3],
    weight: f32,
) {
    acc_r[k] += a[0] * weight;
    acc_g[k] += a[1] * weight;
    acc_b[k] += a[2] * weight;
}

/// Precomputed Rodrigues 3×3 rotation matrix around `(1, 1, 1)` luminance axis.
#[derive(Clone, Copy)]
struct HueRotMatrix {
    active: bool,
    m00: f32,
    m01: f32,
    m02: f32,
}

impl HueRotMatrix {
    #[inline(always)]
    fn new(deg: u16) -> Self {
        let d = deg % 360;
        if d == 0 {
            return Self {
                active: false,
                m00: 1.0,
                m01: 0.0,
                m02: 0.0,
            };
        }
        let (sin_a, cos_a) = (d as f32).to_radians().sin_cos();
        let k = (1.0 - cos_a) * (1.0 / 3.0);
        let s = sin_a * (1.0 / 1.732_050_8);
        Self {
            active: true,
            m00: cos_a + k,
            m01: k - s,
            m02: k + s,
        }
    }

    #[inline(always)]
    fn apply(self, c: [f32; 3]) -> [f32; 3] {
        if !self.active {
            return c;
        }
        [
            (c[0] * self.m00 + c[1] * self.m01 + c[2] * self.m02).clamp(0.0, 1.0),
            (c[0] * self.m02 + c[1] * self.m00 + c[2] * self.m01).clamp(0.0, 1.0),
            (c[0] * self.m01 + c[1] * self.m02 + c[2] * self.m00).clamp(0.0, 1.0),
        ]
    }
}

/// Rodrigues rotation around the `(1, 1, 1)` luminance axis (preserves saturation & luma).
#[inline]
fn rotate_hue(c: [f32; 3], deg: u16) -> [f32; 3] {
    HueRotMatrix::new(deg).apply(c)
}

/// Precomputed 2D position rotation around `(0.5, 0.5)`.
#[derive(Clone, Copy)]
struct PosRot2D {
    active: bool,
    c: f32,
    s: f32,
}

impl PosRot2D {
    #[inline(always)]
    fn new(angle_deg: u16) -> Self {
        let d = angle_deg % 360;
        if d == 0 {
            return Self {
                active: false,
                c: 1.0,
                s: 0.0,
            };
        }
        let (s, c) = (d as f32).to_radians().sin_cos();
        Self { active: true, c, s }
    }

    #[inline(always)]
    fn apply(self, pos: [f32; 2]) -> [f32; 2] {
        if !self.active {
            return pos;
        }
        let dx = pos[0] - 0.5;
        let dy = pos[1] - 0.5;
        [0.5 + dx * self.c - dy * self.s, 0.5 + dx * self.s + dy * self.c]
    }
}

#[inline(always)]
fn hash2(ix: i32, iy: i32) -> f32 {
    let n = (ix.wrapping_mul(374_761_393))
        .wrapping_add(iy.wrapping_mul(668_265_263))
        ^ (ix.wrapping_mul(1_274_126_177));
    let m = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    let u = (m ^ (m >> 16)) as u32;
    (u & 0x00FF_FFFF) as f32 * (1.0 / 16_777_215.0)
}

#[inline(always)]
fn hash1(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x045D_9F3B) ^ salt;
    x = ((x >> 16) ^ x).wrapping_mul(0x045D_9F3B);
    x = (x >> 16) ^ x;
    (x & 0x00FF_FFFF) as f32 * (1.0 / 16_777_215.0)
}

/// Periodic angle with exact integer `cycles` over `duration` so `phase = duration -> 0` is C∞ seamless.
#[inline(always)]
fn loop_angle(phase: f32, duration: f32, cycles: i32) -> f32 {
    TAU * (cycles as f32) * (phase / duration)
}

/// Precomputed circularly-periodic FBM offset `(radius * cos(ang), radius * sin(ang))`.
#[inline(always)]
fn periodic_fbm_offset(phase: f32, duration: f32, cycles: i32, radius: f32) -> (f32, f32) {
    let (s, c) = loop_angle(phase, duration, cycles).sin_cos();
    (radius * c, radius * s)
}

/// Computes smooth quintic periodic weights for the 5 acts on `[0, duration_s)`.
fn circular_act_weights(meta: &JourneyMeta, phase: f32, fade_s: f32) -> [f32; 5] {
    let d = meta.duration_s;
    let half_fade = fade_s * 0.5;
    let mut w = [0.0f32; 5];
    let mut sum = 0.0f32;
    for (i, act) in meta.acts.iter().take(5).enumerate() {
        let mid = 0.5 * (act.start_s + act.end_s);
        let half = 0.5 * (act.end_s - act.start_s);
        let dist = ((phase - mid + 0.5 * d).rem_euclid(d) - 0.5 * d).abs();
        let outside = dist - half;
        let raw = 1.0 - smootherstep(-half_fade, half_fade, outside);
        w[i] = raw;
        sum += raw;
    }
    if sum > 1e-6 {
        let inv_sum = 1.0 / sum;
        for v in &mut w {
            *v *= inv_sum;
        }
    } else {
        w[0] = 1.0;
    }
    w
}

/// Normalized local progress `0.0..=1.0` across an act (clamped cleanly for non-wrapping inner acts).
#[inline(always)]
fn act_progress(act: &JourneyAct, phase: f32) -> f32 {
    let span = (act.end_s - act.start_s).max(1e-4);
    ((phase - act.start_s) / span).clamp(0.0, 1.0)
}

/// Circular distance on `[0, 1)` around a fan ring.
#[inline(always)]
fn ring_dist(a: f32, b: f32) -> f32 {
    let d = crate::effects::fract01(a - b);
    d.min(1.0 - d)
}

/// Evaluates a multi-stop colour gradient smoothly.
#[inline(always)]
fn palette_sample(stops: &[[f32; 3]], u: f32) -> [f32; 3] {
    let n = stops.len();
    if n == 0 {
        return [0.0, 0.0, 0.0];
    }
    if n == 1 {
        return stops[0];
    }
    let x = u.clamp(0.0, 1.0) * (n - 1) as f32;
    let idx = (x as usize).min(n - 2);
    mix3(stops[idx], stops[idx + 1], x - idx as f32)
}

// ---------------------------------------------------------------------------
// Public entry point
// ---------------------------------------------------------------------------

/// Renders one of the 4 multi-minute choreographed lighting journeys into a caller-provided
/// `out` buffer without reallocating once warmed up. Returns `true` if `effect` is a journey
/// (in which case `out` contains `geom.len()` RGB colors), or `false` otherwise.
///
/// `t` is accepted as `f64` seconds and reduced modulo `duration_s` before rendering so long
/// uptimes never lose sub-frame precision, and Wave 2 callers can pass per-zone elapsed times.
pub fn render_journey_into(
    effect: EffectId,
    params: &SceneParams,
    geom: &ZoneGeometry,
    t: f64,
    bright: f32,
    out: &mut Vec<[u8; 3]>,
) -> bool {
    match effect {
        EffectId::CelestialOdyssey => {
            render_celestial_odyssey_into(params, geom, t, bright, out);
            true
        }
        EffectId::AbyssalReef => {
            render_abyssal_reef_into(params, geom, t, bright, out);
            true
        }
        EffectId::TempestNocturne => {
            render_tempest_nocturne_into(params, geom, t, bright, out);
            true
        }
        EffectId::SolarGenesis => {
            render_solar_genesis_into(params, geom, t, bright, out);
            true
        }
        _ => false,
    }
}

/// Renders one of the 4 multi-minute choreographed lighting journeys.
/// Returns `None` if `effect` is not a journey effect.
pub fn render_journey(
    effect: EffectId,
    params: &SceneParams,
    geom: &ZoneGeometry,
    t: f32,
    bright: f32,
) -> Option<Vec<[u8; 3]>> {
    let mut out = Vec::with_capacity(geom.len());
    render_journey_into(effect, params, geom, t as f64, bright, &mut out).then_some(out)
}

// ---------------------------------------------------------------------------
// 1. CELESTIAL ODYSSEY (210s = 3m 30s)
// ---------------------------------------------------------------------------

fn render_celestial_odyssey_into(
    params: &SceneParams,
    geom: &ZoneGeometry,
    t: f64,
    bright: f32,
    out: &mut Vec<[u8; 3]>,
) {
    use crate::effects::{eval_pow_lut, fast_sin, fract01, pow_luts};

    let meta = &CELESTIAL_ODYSSEY_META;
    let d = meta.duration_s;
    let inv_d = 1.0 / d;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    out.clear();
    out.reserve(n);

    let pos_rot = PosRot2D::new(params.angle);
    let hue_rot = HueRotMatrix::new(params.hue_shift);
    let bright_255 = bright * 255.0;
    let luts = pow_luts();

    let (a0_ox, a0_oy) = if w[0] > 0.001 {
        periodic_fbm_offset(phase, d, 3, 1.35)
    } else {
        (0.0, 0.0)
    };
    let (a4_ox, a4_oy) = if w[4] > 0.001 {
        periodic_fbm_offset(phase, d, 2, 1.25)
    } else {
        (0.0, 0.0)
    };

    // Precompute Act II protostars
    let u1 = act_progress(&meta.acts[1], phase);
    let protostars = [
        (
            [
                0.28 + 0.16 * (phase * 0.13 + 0.4).sin(),
                0.34 + 0.18 * (phase * 0.11 + 1.2).cos(),
            ],
            scale3([1.00, 0.80, 0.56], (0.55 + 0.45 * (phase * 0.72 + 0.3).sin().powi(2)) * 0.92),
        ),
        (
            [
                0.70 + 0.15 * (phase * 0.15 + 2.5).cos(),
                0.56 + 0.19 * (phase * 0.09 + 0.8).sin(),
            ],
            scale3([0.98, 0.46, 0.82], (0.50 + 0.50 * (phase * 0.58 + 2.1).sin().powi(2)) * 0.92),
        ),
        (
            [
                0.48 + 0.20 * (phase * 0.10 + 4.1).sin(),
                0.68 + 0.14 * (phase * 0.14 + 3.0).cos(),
            ],
            scale3([0.42, 0.88, 1.00], (0.48 + 0.52 * (phase * 0.84 + 4.0).sin().powi(2)) * 0.92),
        ),
    ];
    let nursery_ignite = (0.55 + 0.45 * smoothstep(0.0, 0.65, u1)) * 0.88;
    const NEB_STOPS: [[f32; 3]; 5] = [
        [0.03, 0.02, 0.10],
        [0.08, 0.24, 0.68],
        [0.64, 0.18, 0.78],
        [0.98, 0.44, 0.66],
        [1.00, 0.80, 0.52],
    ];
    const WAVE3_STOPS: [[f32; 3]; 4] = [
        [0.18, 0.92, 0.76],
        [0.26, 0.68, 1.00],
        [0.88, 0.48, 0.86],
        [1.00, 0.78, 0.60],
    ];

    // Precompute Act III accretion parameters
    let u2 = act_progress(&meta.acts[2], phase);
    let vortex_spin22 = phase * (0.65 + 0.75 * u2) * 2.2;
    let ring_rate = 0.28 + 0.62 * smoothstep(0.0, 1.0, u2);
    let core_pull_scale = (0.45 + 0.55 * u2) * 0.90;

    // Precompute Act IV supernova timeline & envelopes once per frame
    let u3 = act_progress(&meta.acts[3], phase);
    let collapse = smoothstep(0.0, 0.18, u3) * (1.0 - smoothstep(0.18, 0.27, u3));
    let w1_u = ((u3 - 0.17) / 0.50).clamp(0.0, 1.0);
    let w2_u = ((u3 - 0.34) / 0.48).clamp(0.0, 1.0);
    let w3_u = ((u3 - 0.50) / 0.50).clamp(0.0, 1.0);
    let r_wave1 = w1_u * 1.05;
    let r_wave2 = w2_u * 1.08;
    let r_wave3_82 = w3_u * 1.12 * 0.82;
    let core_flash = (1.0 - smoothstep(0.16, 0.38, u3)) * smoothstep(0.10, 0.20, u3);
    let inv_sing_r = 1.0 / (0.26 - 0.14 * collapse).max(0.06);
    let sing_scale = (collapse + core_flash * 1.4) * 1.35;
    let w1_active = w1_u > 0.001 && w1_u < 0.999;
    let env1 = if w1_active { (1.0 - w1_u).powf(0.65) } else { 0.0 };
    let w2_active = w2_u > 0.001 && w2_u < 0.999;
    let env2 = if w2_active { (1.0 - w2_u).powf(0.7) } else { 0.0 };
    let w3_active = w3_u > 0.001;
    let env3 = if w3_active {
        smoothstep(0.0, 0.22, w3_u) * (1.0 - 0.35 * w3_u) * 0.85
    } else {
        0.0
    };
    let tau_phase_over_d = TAU * phase * inv_d;

    let mut px = [0.0f32; JOURNEY_CHUNK];
    let mut py = [0.0f32; JOURNEY_CHUNK];
    let mut acc_r = [0.0f32; JOURNEY_CHUNK];
    let mut acc_g = [0.0f32; JOURNEY_CHUNK];
    let mut acc_b = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_a = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_b = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_c = [0.0f32; JOURNEY_CHUNK];
    let mut tmp_x = [0.0f32; JOURNEY_CHUNK];
    let mut tmp_y = [0.0f32; JOURNEY_CHUNK];

    let mut base = 0usize;
    while base < n {
        let len = (n - base).min(JOURNEY_CHUNK);
        let px_s = &mut px[..len];
        let py_s = &mut py[..len];
        let r_s = &mut acc_r[..len];
        let g_s = &mut acc_g[..len];
        let b_s = &mut acc_b[..len];
        fill_chunk_pos(pos_rot, &geom.norm_pos[base..base + len], px_s, py_s);
        r_s.fill(0.0);
        g_s.fill(0.0);
        b_s.fill(0.0);

        // Act I: Deep Space Cradle (fully C∞ periodic across wrap!)
        if w[0] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.6,
                0.8,
                a0_ox,
                2.4,
                a0_oy,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let mut a = [0.014, 0.014, 0.052];
                let wisp = smoothstep(0.42, 0.82, fbm_a[k]);
                let wisp_col = mix3(
                    [0.16, 0.08, 0.42],
                    [0.58, 0.18, 0.66],
                    smoothstep(0.45, 0.85, px_s[k] * 0.6 + py_s[k] * 0.4),
                );
                a = add3(a, scale3(wisp_col, wisp * 0.62));

                let sh = hash1(base + k, 0x1357_9BDF);
                if sh > 0.58 {
                    let k_cyc = 18 + ((sh * 37.0) as i32);
                    let ang = tau_phase_over_d * (k_cyc as f32) + sh * TAU;
                    let s = 0.5 + 0.5 * fast_sin(ang);
                    let s2 = s * s;
                    let tw = s2 * s2;
                    let star_tint = if sh > 0.86 {
                        [1.0, 0.90, 0.72]
                    } else if sh > 0.72 {
                        [0.72, 0.90, 1.0]
                    } else {
                        [0.95, 0.94, 1.0]
                    };
                    a = add3(a, scale3(star_tint, tw * 0.95));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[0]);
            }
        }

        // Act II: Stellar Nursery
        if w[1] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.4,
                0.0,
                phase * 0.055,
                2.4,
                -phase * 0.042,
                &mut fbm_a[..len],
            );
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.4,
                0.0,
                -phase * 0.048 + 7.1,
                2.4,
                phase * 0.052 + 3.4,
                &mut fbm_b[..len],
            );
            for k in 0..len {
                tmp_x[k] = px_s[k] * 3.1 + (fbm_a[k] - 0.5) * 1.6 + phase * 0.03;
                tmp_y[k] = py_s[k] * 3.1 + (fbm_b[k] - 0.5) * 1.6 - phase * 0.025;
            }
            crate::effects::simd::fbm2_batch(&tmp_x[..len], &tmp_y[..len], &mut fbm_c[..len]);
            const PROTO_R_SQ: f32 = 0.34 * 0.34;
            const INV_PROTO_R: f32 = 1.0 / 0.34;
            for k in 0..len {
                let mut a = scale3(palette_sample(&NEB_STOPS, fbm_c[k]), nursery_ignite);
                let x = px_s[k];
                let y = py_s[k];
                for &(pcenter, pcol) in &protostars {
                    let dx = x - pcenter[0];
                    let dy = y - pcenter[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 < PROTO_R_SQ {
                        let halo = eval_pow_lut(1.0 - d2.sqrt() * INV_PROTO_R, &luts.p24);
                        a = add3(a, scale3(pcol, halo));
                    }
                }
                add_weighted(r_s, g_s, b_s, k, a, w[1]);
            }
        }

        // Act III: Accretion Vortex
        if w[2] > 0.001 {
            for k in 0..len {
                let i = base + k;
                let loc = geom.local[i];
                let fidx = geom.fan_index[i];
                let dx = px_s[k] - 0.5;
                let dy = py_s[k] - 0.5;
                let r = (dx * dx + dy * dy).sqrt();
                let theta = dy.atan2(dx);
                let spiral = 0.5 + 0.5 * fast_sin(theta * 2.0 + r * 11.5 + vortex_spin22);
                let arm =
                    eval_pow_lut(spiral, &luts.p22) * (0.28 + 0.72 * smoothstep(0.05, 0.58, r));
                let cp = (1.0 - r * (1.0 / 0.30)).max(0.0);
                let core_pull = cp * cp * core_pull_scale;

                let mut a = [0.02, 0.015, 0.08];
                let arm_col =
                    mix3([0.36, 0.14, 0.88], [0.16, 0.86, 1.0], smoothstep(0.15, 0.65, r));
                a = add3(a, scale3(arm_col, arm * 0.82));
                a = add3(a, scale3([1.0, 0.82, 0.50], core_pull));

                let dir = if fidx.is_multiple_of(2) { 1.0 } else { -1.0 };
                let head = fract01(phase * ring_rate * dir + fidx as f32 * 0.31);
                let d_ring = ring_dist(loc, head);
                if d_ring < 0.24 {
                    let arc = eval_pow_lut(1.0 - d_ring * (1.0 / 0.24), &luts.p22);
                    let arc_col = mix3([0.28, 0.92, 1.0], [1.0, 0.88, 0.64], arc);
                    a = add3(a, scale3(arc_col, arc * 0.78));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[2]);
            }
        }

        // Act IV: Supernova Bloom
        if w[3] > 0.001 {
            if w3_active {
                crate::effects::simd::fbm2_batch_affine(
                    px_s,
                    py_s,
                    3.4,
                    0.0,
                    phase * 0.05,
                    3.4,
                    -phase * 0.04,
                    &mut fbm_a[..len],
                );
            }
            for k in 0..len {
                let i = base + k;
                let loc = geom.local[i];
                let fidx = geom.fan_index[i];
                let dx = px_s[k] - 0.5;
                let dy = py_s[k] - 0.5;
                let r = (dx * dx + dy * dy).sqrt();
                let mut a = [0.018, 0.012, 0.048];

                let su = (1.0 - r * inv_sing_r).max(0.0);
                let sing = su * su * sing_scale;
                a = add3(a, scale3([1.0, 0.95, 0.82], sing));

                if w1_active {
                    let behind = r_wave1 - r;
                    if behind > -0.10 && behind < 0.34 {
                        let cu = (1.0 - (behind * 10.0).abs()).max(0.0);
                        let crest = cu * cu;
                        let wake = if behind >= 0.0 {
                            let wu = (1.0 - behind * (1.0 / 0.34)).max(0.0);
                            wu * wu.sqrt()
                        } else {
                            0.0
                        };
                        let wake_col = mix3([0.98, 0.28, 0.58], [0.22, 0.92, 1.0], wake);
                        a = add3(a, scale3(wake_col, wake * 0.95 * env1));
                        a = add3(a, scale3([1.0, 0.96, 0.84], crest * 1.25 * env1));
                    }
                }

                if w2_active {
                    let bu = (1.0 - ((r - r_wave2).abs() * (1.0 / 0.16))).max(0.0);
                    if bu > 0.0 {
                        let band = bu * bu;
                        let theta = dy.atan2(dx);
                        let ray = 0.65 + 0.35 * fast_sin(theta * 7.0 + phase * 1.6);
                        let shell_col = mix3([0.52, 0.22, 1.0], [0.18, 0.96, 0.86], ray);
                        a = add3(a, scale3(shell_col, band * 0.92 * env2));

                        let glint_p = fract01(loc * 3.0 - phase * 1.4 + fidx as f32 * 0.4);
                        let g1 = 1.0 - (glint_p - 0.5).abs() * 2.0;
                        let g2 = g1 * g1;
                        let glint = g2 * g2 * g1 * band * env2;
                        a = add3(a, scale3([0.96, 0.92, 1.0], glint * 0.85));
                    }
                }

                if w3_active {
                    let ring = (1.0 - ((r - r_wave3_82).abs() * (1.0 / 0.28))).max(0.0);
                    if ring > 0.0 {
                        let tex = fbm_a[k];
                        let neb_col = palette_sample(&WAVE3_STOPS, tex);
                        a = add3(a, scale3(neb_col, ring * (0.45 + 0.55 * tex) * env3));
                    }
                }
                add_weighted(r_s, g_s, b_s, k, a, w[3]);
            }
        }

        // Act V: Starlight Afterglow (fully C∞ periodic across wrap!)
        if w[4] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.5,
                -0.5,
                a4_ox,
                2.5,
                a4_oy,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let mut a = [0.016, 0.020, 0.062];
                let curtain = smoothstep(0.32, 0.82, fbm_a[k]);
                let veil_col = mix3(
                    [0.14, 0.78, 0.76],
                    [0.46, 0.24, 0.82],
                    smoothstep(0.15, 0.85, py_s[k]),
                );
                a = add3(a, scale3(veil_col, curtain * 0.68));

                let sh = hash1(base + k, 0x1357_9BDF);
                if sh > 0.58 {
                    let k_cyc = 18 + ((sh * 37.0) as i32);
                    let ang = tau_phase_over_d * (k_cyc as f32) + sh * TAU;
                    let s = 0.5 + 0.5 * fast_sin(ang);
                    let s2 = s * s;
                    let tw = s2 * s2;
                    a = add3(a, scale3([0.92, 0.97, 1.0], tw * 0.88));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[4]);
            }
        }

        crate::effects::simd::finalize_journey_chunk(
            r_s,
            g_s,
            b_s,
            hue_rot.active,
            hue_rot.m00,
            hue_rot.m01,
            hue_rot.m02,
            bright_255,
            out,
        );
        base += len;
    }
}

// ---------------------------------------------------------------------------
// 2. ABYSSAL REEF (200s = 3m 20s)
// ---------------------------------------------------------------------------

fn render_abyssal_reef_into(
    params: &SceneParams,
    geom: &ZoneGeometry,
    t: f64,
    bright: f32,
    out: &mut Vec<[u8; 3]>,
) {
    use crate::effects::{eval_pow_lut, fast_sin, fract01, pow_luts};

    let meta = &ABYSSAL_REEF_META;
    let d = meta.duration_s;
    let inv_d = 1.0 / d;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    out.clear();
    out.reserve(n);

    let pos_rot = PosRot2D::new(params.angle);
    let hue_rot = HueRotMatrix::new(params.hue_shift);
    let bright_255 = bright * 255.0;
    let luts = pow_luts();

    let u1 = act_progress(&meta.acts[1], phase);
    let surf_y = 0.55 - 0.52 * smoothstep(0.0, 0.85, u1);
    let top_glow_scale = (1.0 - 0.72 * u1) * 0.62;

    // Precompute Act I caustic loop angles
    let ca1 = loop_angle(phase, d, 14);
    let ca2 = loop_angle(phase, d, 11);
    let ca3 = loop_angle(phase, d, 9);
    let ca4 = loop_angle(phase, d, 17);
    let ca_beam = loop_angle(phase, d, 5);

    // Precompute Act III 4 bioluminescent jellyfish with derived radii
    let jellies = [
        {
            let pulse = 0.5 + 0.5 * (phase * 1.15 + 0.2).sin();
            let bell_r = 0.16 + 0.06 * pulse;
            (
                [
                    0.26 + 0.22 * (phase * 0.16 + 0.3).sin(),
                    0.38 + 0.24 * (phase * 0.11 + 1.1).cos(),
                ],
                bell_r,
                bell_r * 1.4,
                0.45 + 0.55 * pulse,
                [0.14, 0.96, 0.92],
                [0.44, 0.34, 1.00],
            )
        },
        {
            let pulse = 0.5 + 0.5 * (phase * 0.95 + 1.9).sin();
            let bell_r = 0.16 + 0.06 * pulse;
            (
                [
                    0.68 + 0.20 * (phase * 0.14 + 2.2).cos(),
                    0.52 + 0.22 * (phase * 0.13 + 0.7).sin(),
                ],
                bell_r,
                bell_r * 1.4,
                0.45 + 0.55 * pulse,
                [0.32, 0.88, 1.00],
                [0.86, 0.34, 0.92],
            )
        },
        {
            let pulse = 0.5 + 0.5 * (phase * 1.32 + 3.5).sin();
            let bell_r = 0.16 + 0.06 * pulse;
            (
                [
                    0.48 + 0.28 * (phase * 0.12 + 4.1).sin(),
                    0.64 + 0.20 * (phase * 0.15 + 2.8).cos(),
                ],
                bell_r,
                bell_r * 1.4,
                0.45 + 0.55 * pulse,
                [0.24, 1.00, 0.76],
                [0.18, 0.58, 1.00],
            )
        },
        {
            let pulse = 0.5 + 0.5 * (phase * 1.08 + 5.1).sin();
            let bell_r = 0.16 + 0.06 * pulse;
            (
                [
                    0.78 + 0.16 * (phase * 0.18 + 5.0).sin(),
                    0.28 + 0.18 * (phase * 0.12 + 4.2).cos(),
                ],
                bell_r,
                bell_r * 1.4,
                0.45 + 0.55 * pulse,
                [0.54, 0.76, 1.00],
                [0.96, 0.42, 0.78],
            )
        },
    ];

    // Precompute Act IV bio-ripple centers
    let ripples = [
        ([0.28, 0.62], fract01(phase * 0.22)),
        ([0.74, 0.42], fract01(phase * 0.22 + 0.36)),
        ([0.50, 0.78], fract01(phase * 0.22 + 0.71)),
    ];
    const TIDE_STOPS: [[f32; 3]; 4] = [
        [0.01, 0.05, 0.16],
        [0.06, 0.42, 0.88],
        [0.10, 0.94, 0.84],
        [0.54, 1.00, 0.86],
    ];

    // Precompute Act V periodic FBM offset & 5 bubble centers once per frame!
    let (a4_ox, a4_oy) = if w[4] > 0.001 {
        periodic_fbm_offset(phase, d, 3, 1.3)
    } else {
        (0.0, 0.0)
    };
    let mut bubbles = [[0.0f32; 2]; 5];
    if w[4] > 0.001 {
        for (b, slot) in bubbles.iter_mut().enumerate() {
            let bf = b as f32;
            let bx = 0.14 + bf * 0.18 + 0.04 * (loop_angle(phase, d, 6 + b as i32) + bf).sin();
            let by = 1.0 - fract01((phase * inv_d) * (10.0 + bf * 2.0) + bf * 0.23);
            *slot = [bx, by];
        }
    }

    let mut px = [0.0f32; JOURNEY_CHUNK];
    let mut py = [0.0f32; JOURNEY_CHUNK];
    let mut acc_r = [0.0f32; JOURNEY_CHUNK];
    let mut acc_g = [0.0f32; JOURNEY_CHUNK];
    let mut acc_b = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_a = [0.0f32; JOURNEY_CHUNK];

    let mut base = 0usize;
    while base < n {
        let len = (n - base).min(JOURNEY_CHUNK);
        let px_s = &mut px[..len];
        let py_s = &mut py[..len];
        let r_s = &mut acc_r[..len];
        let g_s = &mut acc_g[..len];
        let b_s = &mut acc_b[..len];
        fill_chunk_pos(pos_rot, &geom.norm_pos[base..base + len], px_s, py_s);
        r_s.fill(0.0);
        g_s.fill(0.0);
        b_s.fill(0.0);

        // Act I: Sunlit Shallows (fully C∞ periodic, AVX2 vectorized!)
        if w[0] > 0.001 {
            crate::effects::simd::abyssal_act1_batch(
                px_s, py_s, ca1, ca2, ca3, ca4, ca_beam, w[0], r_s, g_s, b_s,
            );
        }

        // Act II: Pelagic Descent
        if w[1] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.8,
                0.0,
                -phase * 0.12,
                3.8,
                phase * 0.03,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let y = py_s[k];
                let tgu = (1.0 - ((y - surf_y).max(0.0) * (1.0 / 0.45))).max(0.0);
                let top_glow = tgu * tgu * top_glow_scale;
                let mut a = mix3([0.015, 0.045, 0.16], [0.05, 0.34, 0.74], fbm_a[k] * 0.78);
                a = add3(a, scale3([0.24, 0.82, 0.96], top_glow));

                let ph = hash1(base + k, 0x2468_ACE1);
                if ph > 0.55 {
                    let rise = fract01(y + phase * (0.14 + ph * 0.12) + ph);
                    let m1 = 1.0 - (rise - 0.5).abs() * 2.0;
                    let m2 = m1 * m1;
                    let m4 = m2 * m2;
                    let mote = m4 * m4 * smoothstep(0.55, 0.95, ph);
                    a = add3(a, scale3([0.62, 0.98, 0.92], mote * 0.85));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[1]);
            }
        }

        // Act III: Bioluminescent Drift (midnight abyss + pulsing jellyfish)
        if w[2] > 0.001 {
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let loc = geom.local[base + k];
                let mut a = [0.008, 0.022, 0.070];
                let mut near_jelly = 0.0f32;
                for &(jpos, bell_r, outer_r, p_scale, bell_col, tent_col) in &jellies {
                    let dx = x - jpos[0];
                    let dy = y - jpos[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 < outer_r * outer_r {
                        let dist = d2.sqrt();
                        let umbrella = eval_pow_lut(1.0 - dist / outer_r, &luts.p19);
                        let ru =
                            (1.0 - ((dist - bell_r * 0.55).abs() * (1.0 / 0.075))).max(0.0);
                        let rim = ru * ru;
                        let glow = (umbrella * 0.70 + rim * 0.65) * p_scale;
                        a = add3(a, scale3(bell_col, glow));
                        near_jelly = near_jelly.max(umbrella);
                    }
                    if dy > 0.0 && dy < 0.34 && dx.abs() < 0.125 {
                        let sway = fast_sin(dy * 16.0 - phase * 2.6 + jpos[0] * 10.0) * 0.035;
                        let tx = (dx - sway).abs();
                        if tx < 0.09 {
                            let tu = 1.0 - tx * (1.0 / 0.09);
                            let tk = tu * tu * (1.0 - dy * (1.0 / 0.34)) * p_scale;
                            a = add3(a, scale3(tent_col, tk * 0.78));
                        }
                    }
                }
                if near_jelly > 0.08 {
                    let cs = 0.5 + 0.5 * fast_sin(loc * TAU * 4.0 - phase * 4.5);
                    let cilia = cs * cs * cs;
                    a = add3(a, scale3([0.55, 1.0, 0.94], cilia * near_jelly * 0.65));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[2]);
            }
        }

        // Act IV: Abyssal Bloom (sweeping dinoflagellate tides & bio-ripples)
        if w[3] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                3.0,
                0.0,
                -phase * 0.22,
                2.6,
                phase * 0.07,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let tide_wave = fbm_a[k];
                let cr = 0.5 + 0.5 * fast_sin(x * 6.5 - phase * 1.15 + tide_wave * 3.2);
                let crest = cr * cr;
                let mut a = palette_sample(&TIDE_STOPS, crest * 0.75 + tide_wave * 0.25);
                for &(rc, rp) in &ripples {
                    let dx = x - rc[0];
                    let dy = y - rc[1];
                    let rad = rp * 0.88;
                    let max_r = rad + 0.11;
                    let d2 = dx * dx + dy * dy;
                    if d2 < max_r * max_r {
                        let dist = d2.sqrt();
                        let ru = (1.0 - ((dist - rad).abs() * (1.0 / 0.11))).max(0.0);
                        if ru > 0.0 {
                            let ring = ru * ru * (1.0 - rp);
                            let rcol = mix3([0.48, 0.24, 1.0], [0.24, 1.0, 0.90], ring);
                            a = add3(a, scale3(rcol, ring * 0.95));
                        }
                    }
                }
                add_weighted(r_s, g_s, b_s, k, a, w[3]);
            }
        }

        // Act V: Rising Current (fully C∞ periodic!)
        if w[4] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.8,
                0.0,
                a4_ox,
                2.8,
                a4_oy,
                &mut fbm_a[..len],
            );
            const BUB_R_SQ: f32 = 0.15 * 0.15;
            const INV_BUB_R: f32 = 1.0 / 0.15;
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let depth = y.clamp(0.0, 1.0);
                let mut a = mix3([0.05, 0.42, 0.64], [0.02, 0.12, 0.30], depth);
                a = add3(
                    a,
                    scale3([0.16, 0.76, 0.86], fbm_a[k] * (1.0 - depth * 0.55) * 0.58),
                );
                for &[bx, by] in &bubbles {
                    let dx = x - bx;
                    let dy = y - by;
                    let d2 = dx * dx + dy * dy;
                    if d2 < BUB_R_SQ {
                        let bub = eval_pow_lut(1.0 - d2.sqrt() * INV_BUB_R, &luts.p24);
                        a = add3(a, scale3([0.74, 0.98, 1.0], bub * 0.75));
                    }
                }
                add_weighted(r_s, g_s, b_s, k, a, w[4]);
            }
        }

        crate::effects::simd::finalize_journey_chunk(
            r_s,
            g_s,
            b_s,
            hue_rot.active,
            hue_rot.m00,
            hue_rot.m01,
            hue_rot.m02,
            bright_255,
            out,
        );
        base += len;
    }
}

// ---------------------------------------------------------------------------
// 3. TEMPEST NOCTURNE (220s = 3m 40s)
// ---------------------------------------------------------------------------

struct BoltSpec {
    t_start: f32,
    x_top: f32,
    drift: f32,
    seed: f32,
}

const TEMPEST_BOLTS: [BoltSpec; 7] = [
    BoltSpec { t_start: 86.0, x_top: 0.26, drift: 0.10, seed: 1.7 },
    BoltSpec { t_start: 92.4, x_top: 0.72, drift: -0.14, seed: 4.3 },
    BoltSpec { t_start: 98.1, x_top: 0.48, drift: 0.08, seed: 7.9 },
    BoltSpec { t_start: 105.5, x_top: 0.18, drift: 0.18, seed: 11.2 },
    BoltSpec { t_start: 111.8, x_top: 0.62, drift: -0.12, seed: 15.6 },
    BoltSpec { t_start: 119.2, x_top: 0.38, drift: 0.14, seed: 19.4 },
    BoltSpec { t_start: 125.6, x_top: 0.80, drift: -0.16, seed: 23.1 },
];

/// Multi-stroke lightning flash intensity (leader + main bolt + 120ms re-strike + ozone decay).
fn bolt_envelope(dt: f32) -> (f32, f32) {
    if !(0.0..=2.6).contains(&dt) {
        return (0.0, 0.0);
    }
    let leader = (-((dt - 0.05) / 0.032).powi(2)).exp() * 0.48;
    let main_hit = (-((dt - 0.13) / 0.048).powi(2)).exp() * 1.25;
    let restrike = (-((dt - 0.27) / 0.055).powi(2)).exp() * 0.92;
    let ozone = if dt > 0.13 {
        (-(dt - 0.13) * 2.4).exp() * 0.42
    } else {
        0.0
    };
    let bolt_k = (leader + main_hit + restrike).min(1.35);
    let glow_k = (bolt_k * 0.55 + ozone).min(1.0);
    (bolt_k, glow_k)
}

fn render_tempest_nocturne_into(
    params: &SceneParams,
    geom: &ZoneGeometry,
    t: f64,
    bright: f32,
    out: &mut Vec<[u8; 3]>,
) {
    use crate::effects::{eval_pow_lut, fast_cos, fast_floor_i32, fast_sin, fract01, pow_luts};

    let meta = &TEMPEST_NOCTURNE_META;
    let d = meta.duration_s;
    let inv_d = 1.0 / d;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    out.clear();
    out.reserve(n);

    let pos_rot = PosRot2D::new(params.angle);
    let hue_rot = HueRotMatrix::new(params.hue_shift);
    let bright_255 = bright * 255.0;
    let luts = pow_luts();

    let (a0_ox, a0_oy) = if w[0] > 0.001 {
        periodic_fbm_offset(phase, d, 3, 1.25)
    } else {
        (0.0, 0.0)
    };
    let (a4_ox, a4_oy) = if w[4] > 0.001 {
        periodic_fbm_offset(phase, d, 2, 1.2)
    } else {
        (0.0, 0.0)
    };

    // Precompute active lightning bolts (including shock-ripple wave_r & exp decay) for Act III
    #[derive(Clone, Copy)]
    struct ActiveBolt {
        bi: usize,
        bk: f32,
        gk: f32,
        has_ripple: bool,
        imp_x: f32,
        wave_r: f32,
        rip_decay: f32,
    }
    let mut active_bolts: [Option<ActiveBolt>; 7] = [None; 7];
    let mut active_bolt_count = 0usize;
    if w[2] > 0.001 {
        for (bi, spec) in TEMPEST_BOLTS.iter().enumerate() {
            let dt = phase - spec.t_start;
            if (0.0..=2.6).contains(&dt) {
                let (bk, gk) = bolt_envelope(dt);
                let has_ripple = dt > 0.14;
                let (wave_r, rip_decay) = if has_ripple {
                    ((dt - 0.14) * 0.68, (-(dt - 0.14) * 1.35).exp() * 0.85)
                } else {
                    (0.0, 0.0)
                };
                active_bolts[active_bolt_count] = Some(ActiveBolt {
                    bi,
                    bk,
                    gk,
                    has_ripple,
                    imp_x: spec.x_top + spec.drift * 0.55,
                    wave_r,
                    rip_decay,
                });
                active_bolt_count += 1;
            }
        }
    }

    let u3 = act_progress(&meta.acts[3], phase);
    let parting = smoothstep(0.0, 0.9, u3);
    let moon_scale = (0.35 + 0.65 * parting) * 0.68;
    let drop_scale = (1.0 - 0.65 * parting) * 0.65;
    let tau_phase_over_d = TAU * phase * inv_d;

    const DUSK_STOPS: [[f32; 3]; 4] = [
        [0.10, 0.09, 0.28],
        [0.42, 0.22, 0.52],
        [0.92, 0.36, 0.44],
        [1.00, 0.62, 0.24],
    ];
    const SQUALL_STOPS: [[f32; 3]; 4] = [
        [0.025, 0.032, 0.085],
        [0.08, 0.14, 0.28],
        [0.18, 0.22, 0.42],
        [0.24, 0.40, 0.54],
    ];
    const HORIZON_STOPS: [[f32; 3]; 4] = [
        [0.035, 0.042, 0.14],
        [0.14, 0.12, 0.34],
        [0.58, 0.26, 0.48],
        [0.98, 0.56, 0.32],
    ];

    let mut px = [0.0f32; JOURNEY_CHUNK];
    let mut py = [0.0f32; JOURNEY_CHUNK];
    let mut acc_r = [0.0f32; JOURNEY_CHUNK];
    let mut acc_g = [0.0f32; JOURNEY_CHUNK];
    let mut acc_b = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_a = [0.0f32; JOURNEY_CHUNK];

    let mut base = 0usize;
    while base < n {
        let len = (n - base).min(JOURNEY_CHUNK);
        let px_s = &mut px[..len];
        let py_s = &mut py[..len];
        let r_s = &mut acc_r[..len];
        let g_s = &mut acc_g[..len];
        let b_s = &mut acc_b[..len];
        fill_chunk_pos(pos_rot, &geom.norm_pos[base..base + len], px_s, py_s);
        r_s.fill(0.0);
        g_s.fill(0.0);
        b_s.fill(0.0);

        // Act I: Golden Dusk (fully C∞ periodic!)
        if w[0] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.4,
                0.0,
                a0_ox,
                2.8,
                a0_oy,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let y = py_s[k].clamp(0.0, 1.0);
                let dusk = palette_sample(&DUSK_STOPS, y);
                let warm_edge = smoothstep(0.46, 0.84, fbm_a[k]) * (0.30 + 0.70 * y);
                let mut a = scale3(dusk, 0.78);
                a = add3(a, scale3([1.00, 0.76, 0.40], warm_edge * 0.48));
                add_weighted(r_s, g_s, b_s, k, a, w[0]);
            }
        }

        // Act II: Gathering Squall
        if w[1] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                3.1,
                0.0,
                -phase * 0.22,
                2.4,
                phase * 0.04,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let fidx = geom.fan_index[base + k];
                let cloud = fbm_a[k];
                let mut a = palette_sample(&SQUALL_STOPS, cloud);

                let hub_phase = fract01(phase * 0.58 + fidx as f32 * 0.37);
                if hub_phase < 0.55 {
                    let d1 = (hub_phase - 0.18) * (1.0 / 0.065);
                    let d2 = (hub_phase - 0.28) * (1.0 / 0.045);
                    let murmur = crate::effects::fast_exp(-d1 * d1)
                        + crate::effects::fast_exp(-d2 * d2) * 0.65;
                    a = add3(a, scale3([0.66, 0.64, 0.98], murmur * 0.42 * cloud));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[1]);
            }
        }

        // Act III: Electric Tempest (slanted rain + forked multi-stroke lightning + thunder ripples)
        if w[2] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                3.2,
                0.0,
                -phase * 0.32,
                2.6,
                phase * 0.06,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let mut a = mix3([0.012, 0.018, 0.058], [0.06, 0.11, 0.24], fbm_a[k]);

                let slant_x = x * 14.0 - y * 4.5;
                let lane = fast_floor_i32(slant_x);
                let lane_u = slant_x - lane as f32;
                let lane_h = hash2(lane, 17);
                let drop_y = fract01(y - phase * (0.95 + lane_h * 0.55) + lane_h * 3.0);
                let su = (1.0 - (lane_u - 0.5).abs() * 2.0).max(0.0);
                let streak = su * su * su * smoothstep(0.65, 0.98, drop_y);
                a = add3(a, scale3([0.46, 0.78, 0.98], streak * 0.42));

                for slot in active_bolts.iter().take(active_bolt_count) {
                    if let Some(ab) = *slot {
                        let spec = &TEMPEST_BOLTS[ab.bi];
                        let jag = fast_sin(y * 15.0 + spec.seed) * 0.045
                            + fast_cos(y * 31.0 - spec.seed * 1.7) * 0.022;
                        let main_x = spec.x_top + spec.drift * y + jag;
                        let d_main = (x - main_x).abs();
                        let core = if d_main < 0.065 {
                            eval_pow_lut(1.0 - d_main * (1.0 / 0.065), &luts.p24)
                        } else {
                            0.0
                        };
                        let hu = (1.0 - d_main * (1.0 / 0.26)).max(0.0);
                        let halo = hu * hu;

                        let fork_k = if y > 0.38 {
                            let fork_x = main_x
                                + (y - 0.38)
                                    * (if ab.bi.is_multiple_of(2) { 0.34 } else { -0.34 });
                            let d_fork = (x - fork_x).abs();
                            let fu = (1.0 - d_fork * (1.0 / 0.055)).max(0.0);
                            fu * fu * 0.78
                        } else {
                            0.0
                        };

                        a = add3(a, scale3([0.96, 0.97, 1.00], (core + fork_k) * ab.bk * 1.25));
                        a = add3(a, scale3([0.52, 0.62, 1.00], halo * ab.gk * 0.78));
                        a = add3(a, scale3([0.22, 0.44, 0.85], ab.gk * 0.18));

                        if ab.has_ripple {
                            let dx = x - ab.imp_x;
                            let dy = y - 0.55;
                            let r = (dx * dx + dy * dy).sqrt();
                            let ru = (1.0 - ((r - ab.wave_r).abs() * 10.0)).max(0.0);
                            if ru > 0.0 {
                                a = add3(a, scale3([0.24, 0.64, 1.0], ru * ru * ab.rip_decay));
                            }
                        }
                    }
                }
                add_weighted(r_s, g_s, b_s, k, a, w[2]);
            }
        }

        // Act IV: Silver Cloudbreak
        if w[3] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.4,
                0.0,
                -phase * 0.10,
                2.4,
                phase * 0.03,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let ms = fast_sin(x * 4.5 - phase * 0.25);
                let moon_beam = (1.0 - y * 0.75).clamp(0.0, 1.0)
                    * (0.45 + 0.55 * ms * ms)
                    * moon_scale;
                let mut a = mix3([0.025, 0.045, 0.12], [0.12, 0.36, 0.48], fbm_a[k] * 0.82);
                a = add3(a, scale3([0.74, 0.88, 1.00], moon_beam));

                let dh = hash1(base + k, 0x7711_3399);
                if dh > 0.74 {
                    let drop = fract01(y - phase * 0.62 + dh * 5.0);
                    let glint = smoothstep(0.84, 0.99, drop) * drop_scale;
                    a = add3(a, scale3([0.82, 0.94, 1.0], glint));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[3]);
            }
        }

        // Act V: Dawn Horizon (fully C∞ periodic!)
        if w[4] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                2.2,
                0.0,
                a4_ox,
                2.2,
                a4_oy,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let y = py_s[k].clamp(0.0, 1.0);
                let horizon = palette_sample(&HORIZON_STOPS, y);
                let mut a = scale3(horizon, 0.72 + 0.22 * fbm_a[k]);

                let sh = hash1(base + k, 0x99AA_BBCC);
                if sh > 0.66 && y < 0.62 {
                    let k_cyc = 16 + ((sh * 30.0) as i32);
                    let s = 0.5 + 0.5 * fast_sin(tau_phase_over_d * (k_cyc as f32) + sh * TAU);
                    let s2 = s * s;
                    let tw = s2 * s2;
                    a = add3(
                        a,
                        scale3([0.92, 0.95, 1.0], tw * (1.0 - y * (1.0 / 0.62)) * 0.85),
                    );
                }
                add_weighted(r_s, g_s, b_s, k, a, w[4]);
            }
        }

        crate::effects::simd::finalize_journey_chunk(
            r_s,
            g_s,
            b_s,
            hue_rot.active,
            hue_rot.m00,
            hue_rot.m01,
            hue_rot.m02,
            bright_255,
            out,
        );
        base += len;
    }
}

// ---------------------------------------------------------------------------
// 4. SOLAR GENESIS (210s = 3m 30s)
// ---------------------------------------------------------------------------

fn render_solar_genesis_into(
    params: &SceneParams,
    geom: &ZoneGeometry,
    t: f64,
    bright: f32,
    out: &mut Vec<[u8; 3]>,
) {
    use crate::effects::{eval_pow_lut, fast_cos, fast_sin, fract01, pow_luts};

    let meta = &SOLAR_GENESIS_META;
    let d = meta.duration_s;
    let inv_d = 1.0 / d;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    out.clear();
    out.reserve(n);

    let pos_rot = PosRot2D::new(params.angle);
    let hue_rot = HueRotMatrix::new(params.hue_shift);
    let bright_255 = bright * 255.0;
    let luts = pow_luts();

    let (a0_ox, a0_oy) = if w[0] > 0.001 {
        periodic_fbm_offset(phase, d, 3, 1.35)
    } else {
        (0.0, 0.0)
    };
    let (a4_ox, a4_oy) = if w[4] > 0.001 {
        periodic_fbm_offset(phase, d, 2, 1.25)
    } else {
        (0.0, 0.0)
    };
    let breath_ang = loop_angle(phase, d, 8);
    let phase_over_d = phase * inv_d;

    // Precompute Act IV Total Eclipse lunar trajectory + diamond-ring flash
    let u3 = act_progress(&meta.acts[3], phase);
    let eased_x = 0.08 + 0.84 * (0.55 * u3 + 0.45 * smootherstep(0.0, 1.0, u3));
    let moon_x = eased_x
        + (0.50 - eased_x) * (1.0 - ((u3 - 0.50) / 0.26).abs()).clamp(0.0, 1.0).powi(2) * 0.55;
    let sin_u3 = (u3 * PI).sin();
    let moon_y = 0.48 - 0.06 * sin_u3;
    let moon_r = 0.24 + 0.05 * sin_u3;
    let diamond_burst = (-((u3 - 0.62) / 0.075).powi(2)).exp();
    let diamond_pos = [moon_x + moon_r * 0.94, moon_y - moon_r * 0.22];
    let totality = (1.0 - ((u3 - 0.50) / 0.34).abs()).clamp(0.0, 1.0);
    let outer_sun_scale = 0.28 + 0.58 * (1.0 - totality);
    let outer_corona_scale = 0.72 * (0.4 + 0.6 * totality);
    let rim_arc_scale = 0.32 * totality;

    const FLAME_STOPS: [[f32; 3]; 4] = [
        [0.12, 0.015, 0.008],
        [0.68, 0.08, 0.03],
        [0.98, 0.36, 0.04],
        [1.00, 0.74, 0.16],
    ];
    const CORONA_STOPS: [[f32; 3]; 4] = [
        [0.26, 0.02, 0.01],
        [0.88, 0.18, 0.03],
        [1.00, 0.58, 0.08],
        [1.00, 0.94, 0.62],
    ];
    const BRONZE_STOPS: [[f32; 3]; 3] = [
        [0.34, 0.05, 0.06],
        [0.78, 0.24, 0.12],
        [0.96, 0.56, 0.22],
    ];

    let mut px = [0.0f32; JOURNEY_CHUNK];
    let mut py = [0.0f32; JOURNEY_CHUNK];
    let mut acc_r = [0.0f32; JOURNEY_CHUNK];
    let mut acc_g = [0.0f32; JOURNEY_CHUNK];
    let mut acc_b = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_a = [0.0f32; JOURNEY_CHUNK];
    let mut fbm_b = [0.0f32; JOURNEY_CHUNK];
    let mut tmp_x = [0.0f32; JOURNEY_CHUNK];
    let mut tmp_y = [0.0f32; JOURNEY_CHUNK];

    let mut base = 0usize;
    while base < n {
        let len = (n - base).min(JOURNEY_CHUNK);
        let px_s = &mut px[..len];
        let py_s = &mut py[..len];
        let r_s = &mut acc_r[..len];
        let g_s = &mut acc_g[..len];
        let b_s = &mut acc_b[..len];
        fill_chunk_pos(pos_rot, &geom.norm_pos[base..base + len], px_s, py_s);
        r_s.fill(0.0);
        g_s.fill(0.0);
        b_s.fill(0.0);

        // Act I: Obsidian Embers (fully C∞ periodic!)
        if w[0] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                3.4,
                0.0,
                a0_ox,
                3.4,
                a0_oy,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let crack = smoothstep(0.46, 0.82, fbm_a[k]);
                let breath = 0.72 + 0.28 * fast_sin(breath_ang + x * 2.0);
                let mut a = [0.042, 0.007, 0.004];
                let magma = mix3([0.62, 0.08, 0.02], [1.00, 0.42, 0.06], crack);
                a = add3(a, scale3(magma, crack * breath * 0.88));

                let sh = hash1(base + k, 0xFACE_B00C);
                if sh > 0.66 {
                    let cycles = 10 + ((sh * 12.0) as i32);
                    let rise = fract01(y + phase_over_d * cycles as f32 + sh);
                    let u = 1.0 - (rise - 0.5).abs() * 2.0;
                    let u2 = u * u;
                    let spark = u2 * u2 * u2;
                    a = add3(a, scale3([1.00, 0.78, 0.28], spark * 0.92));
                }
                add_weighted(r_s, g_s, b_s, k, a, w[0]);
            }
        }

        // Act II: Kiln Ignition
        if w[1] > 0.001 {
            for k in 0..len {
                tmp_x[k] = px_s[k] * 3.2 + fast_sin(py_s[k] * 4.0 - phase * 0.45) * 0.35;
                tmp_y[k] = py_s[k] * 3.0 + phase * 0.36;
            }
            crate::effects::simd::fbm2_batch(&tmp_x[..len], &tmp_y[..len], &mut fbm_a[..len]);
            for k in 0..len {
                let i = base + k;
                let loc = geom.local[i];
                let fidx = geom.fan_index[i];
                let mut a = palette_sample(
                    &FLAME_STOPS,
                    (fbm_a[k] * 0.78 + (1.0 - py_s[k]) * 0.26).clamp(0.0, 1.0),
                );
                let head = fract01(phase * 0.46 + fidx as f32 * 0.27);
                let tu = (1.0 - ring_dist(loc, head) * (1.0 / 0.28)).max(0.0);
                a = add3(a, scale3([1.00, 0.82, 0.34], tu * tu * 0.55));
                add_weighted(r_s, g_s, b_s, k, a, w[1]);
            }
        }

        // Act III: Coronal Prominence
        if w[2] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                4.2,
                0.0,
                phase * 0.18,
                4.2,
                -phase * 0.14,
                &mut fbm_a[..len],
            );
            for k in 0..len {
                let shift = (fbm_a[k] - 0.5) * 1.4;
                tmp_x[k] = px_s[k] * 4.8 + shift;
                tmp_y[k] = py_s[k] * 4.8 - phase * 0.22 + shift;
            }
            crate::effects::simd::fbm2_batch(&tmp_x[..len], &tmp_y[..len], &mut fbm_b[..len]);
            for k in 0..len {
                let i = base + k;
                let x = px_s[k];
                let y = py_s[k];
                let loc = geom.local[i];
                let fidx = geom.fan_index[i];
                let mut a = palette_sample(&CORONA_STOPS, fbm_b[k]);

                let arch_y =
                    0.52 - 0.26 * fast_sin(x * PI) + 0.08 * fast_sin(x * 6.0 - phase * 1.4);
                let d_arch = (y - arch_y).abs();
                if d_arch < 0.12 {
                    let ak = 1.0 - d_arch * (1.0 / 0.12);
                    let surge = 0.55 + 0.45 * fast_sin(x * 5.0 - phase * 2.1);
                    a = add3(a, scale3([1.00, 0.90, 0.58], ak * ak * surge * 0.85));
                }

                let v_head = fract01(phase * 0.72 + fidx as f32 * 0.33);
                let vu = (1.0 - ring_dist(loc, v_head) * (1.0 / 0.22)).max(0.0);
                a = add3(a, scale3([1.00, 0.96, 0.78], vu * vu * 0.62));
                add_weighted(r_s, g_s, b_s, k, a, w[2]);
            }
        }

        // Act IV: Total Eclipse (dark lunar umbra + blazing corona + diamond ring!)
        if w[3] > 0.001 {
            for k in 0..len {
                let x = px_s[k];
                let y = py_s[k];
                let loc = geom.local[base + k];
                let dx = x - moon_x;
                let dy = y - moon_y;
                let dist = (dx * dx + dy * dy).sqrt();

                let outer_sun =
                    eval_pow_lut(1.0 - dist * (1.0 / 0.85), &luts.p18) * outer_sun_scale;
                let mut a = mix3([0.014, 0.010, 0.028], [0.92, 0.44, 0.10], outer_sun);

                let corona_band =
                    eval_pow_lut(1.0 - (dist - moon_r).abs() * (1.0 / 0.11), &luts.p18);
                let oc_env = smoothstep(moon_r * 0.92, moon_r * 1.04, dist)
                    * (1.0 - ((dist - moon_r) * (1.0 / 0.36)).clamp(0.0, 1.0)).powi(2);
                let outer_corona = if oc_env > 0.0 {
                    let ang = dy.atan2(dx);
                    let ss = 0.5 + 0.5 * fast_sin(ang * 6.0 + phase * 0.7);
                    let streamer = ss * ss * (0.6 + 0.4 * fast_cos(ang * 11.0 - phase * 1.1));
                    oc_env * streamer
                } else {
                    0.0
                };

                let umbra = 1.0 - smoothstep(moon_r * 0.82, moon_r * 1.02, dist);
                a = mix3(a, [0.006, 0.005, 0.014], umbra);

                a = add3(a, scale3([1.00, 0.92, 0.72], corona_band * 1.12));
                a = add3(a, scale3([0.62, 0.82, 1.00], outer_corona * outer_corona_scale));

                if diamond_burst > 0.01 {
                    let ddx = x - diamond_pos[0];
                    let ddy = y - diamond_pos[1];
                    let d2 = ddx * ddx + ddy * ddy;
                    if d2 < 0.34 * 0.34 {
                        let flare =
                            eval_pow_lut(1.0 - d2.sqrt() * (1.0 / 0.34), &luts.p22) * diamond_burst;
                        a = add3(a, scale3([1.00, 0.97, 0.88], flare * 1.45));
                    }
                }

                let rs = 0.5 + 0.5 * fast_sin(loc * TAU * 2.0 + phase * 1.2);
                let rs2 = rs * rs;
                let rim_arc = rs2 * rs2 * (1.0 - umbra * 0.7);
                a = add3(a, scale3([0.96, 0.86, 0.66], rim_arc * rim_arc_scale));
                add_weighted(r_s, g_s, b_s, k, a, w[3]);
            }
        }

        // Act V: Cooling Forge (fully C∞ periodic!)
        if w[4] > 0.001 {
            crate::effects::simd::fbm2_batch_affine(
                px_s,
                py_s,
                3.0,
                0.0,
                a4_ox,
                3.0,
                a4_oy,
                &mut fbm_a[..len],
            );
            for (k, &vein) in fbm_a.iter().enumerate().take(len) {
                let glow = smoothstep(0.30, 0.82, vein);
                let mut a = [0.048, 0.010, 0.010];
                let bronze = palette_sample(&BRONZE_STOPS, glow);
                a = add3(a, scale3(bronze, 0.72));
                add_weighted(r_s, g_s, b_s, k, a, w[4]);
            }
        }

        crate::effects::simd::finalize_journey_chunk(
            r_s,
            g_s,
            b_s,
            hue_rot.active,
            hue_rot.m00,
            hue_rot.m01,
            hue_rot.m02,
            bright_255,
            out,
        );
        base += len;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::sample_case_zones;

    const ALL_JOURNEYS: [EffectId; 4] = [
        EffectId::CelestialOdyssey,
        EffectId::AbyssalReef,
        EffectId::TempestNocturne,
        EffectId::SolarGenesis,
    ];

    #[test]
    fn all_journeys_have_five_contiguous_acts_spanning_three_to_four_minutes() {
        for eff in ALL_JOURNEYS {
            let meta = eff.journey_meta().expect("journey metadata must exist");
            assert!(
                (180.0..=240.0).contains(&meta.duration_s),
                "{eff:?} duration {}s should be 3–4 minutes",
                meta.duration_s
            );
            assert_eq!(meta.acts.len(), 5, "{eff:?} should have 5 acts");
            assert_eq!(meta.acts[0].start_s, 0.0);
            for pair in meta.acts.windows(2) {
                assert!(
                    (pair[0].end_s - pair[1].start_s).abs() < 1e-4,
                    "{eff:?} acts must be contiguous"
                );
                assert!(pair[0].end_s > pair[0].start_s);
            }
            assert!((meta.acts[4].end_s - meta.duration_s).abs() < 1e-4);
            // Pace curve sanity
            assert!((journey_pace(40) - 1.0).abs() < 1e-5);
            assert!(journey_pace(0) < 0.5 && journey_pace(0) > 0.2);
            assert!(journey_pace(100) > 2.0);
        }
    }

    #[test]
    fn every_act_renders_vivid_spatially_diverse_and_distinct_frames() {
        let zones = sample_case_zones();
        let geoms: Vec<ZoneGeometry> = zones.iter().map(ZoneGeometry::from_layout).collect();
        let params = SceneParams::default();

        for eff in ALL_JOURNEYS {
            let meta = eff.journey_meta().unwrap();
            let mut act_frames: Vec<Vec<[u8; 3]>> = Vec::new();
            for act in meta.acts {
                let mid = 0.5 * (act.start_s + act.end_s);
                let combined: Vec<[u8; 3]> = geoms
                    .iter()
                    .flat_map(|g| render_journey(eff, &params, g, mid, 1.0).unwrap())
                    .collect();
                assert!(!combined.is_empty());
                let max_ch = combined
                    .iter()
                    .flat_map(|c| c.iter().copied())
                    .max()
                    .unwrap_or(0);
                assert!(
                    max_ch >= 60,
                    "{eff:?} act '{}' should be vivid (max_ch={max_ch})",
                    act.name
                );
                // Spatial diversity: not a single flat solid colour
                let first = combined[0];
                assert!(
                    combined.iter().any(|&c| c != first),
                    "{eff:?} act '{}' must be spatially varied",
                    act.name
                );
                act_frames.push(combined);
            }

            // Consecutive acts must evolve visibly from each other
            for pair in act_frames.windows(2) {
                let total_diff: u64 = pair[0]
                    .iter()
                    .zip(pair[1].iter())
                    .map(|(a, b)| {
                        (a[0] as i32 - b[0] as i32).unsigned_abs() as u64
                            + (a[1] as i32 - b[1] as i32).unsigned_abs() as u64
                            + (a[2] as i32 - b[2] as i32).unsigned_abs() as u64
                    })
                    .sum();
                assert!(
                    total_diff > 500,
                    "{eff:?} consecutive acts should differ significantly (diff={total_diff})"
                );
            }
        }
    }

    #[test]
    fn seamless_loop_across_wrap_boundary() {
        let zones = sample_case_zones();
        let geoms: Vec<ZoneGeometry> = zones.iter().map(ZoneGeometry::from_layout).collect();
        let params = SceneParams::default();

        for eff in ALL_JOURNEYS {
            let d = eff.journey_meta().unwrap().duration_s;
            let mut max_delta = 0u8;
            for g in &geoms {
                let f_end = render_journey(eff, &params, g, d - 0.033, 1.0).unwrap();
                let f_start = render_journey(eff, &params, g, 0.0, 1.0).unwrap();
                for (a, b) in f_end.iter().zip(f_start.iter()) {
                    for ch in 0..3 {
                        let diff = (a[ch] as i16 - b[ch] as i16).unsigned_abs() as u8;
                        max_delta = max_delta.max(diff);
                    }
                }
            }
            assert!(
                max_delta <= 12,
                "{eff:?} wrap-around jump too large: max_delta={max_delta}"
            );
        }
    }

    #[test]
    fn hue_shift_and_angle_transform_output_cleanly() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let base_params = SceneParams::default();
        let shifted_params = SceneParams {
            hue_shift: 140,
            angle: 90,
            ..SceneParams::default()
        };

        for eff in ALL_JOURNEYS {
            let f0 = render_journey(eff, &base_params, &geom, 60.0, 1.0).unwrap();
            let f1 = render_journey(eff, &shifted_params, &geom, 60.0, 1.0).unwrap();
            assert_ne!(f0, f1, "{eff:?} should respond to hue_shift and angle");
        }
    }

    #[test]
    fn render_journey_into_reuses_buffer_without_reallocating() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let params = SceneParams::default();
        let mut out = Vec::with_capacity(geom.len());

        assert!(!render_journey_into(
            EffectId::Solid,
            &params,
            &geom,
            10.0,
            1.0,
            &mut out
        ));
        assert!(out.is_empty());

        // Warm up once, then capture pointer/capacity and render all journeys across multiple times
        assert!(render_journey_into(
            EffectId::CelestialOdyssey,
            &params,
            &geom,
            12.5,
            1.0,
            &mut out
        ));
        let ptr = out.as_ptr();
        let cap = out.capacity();
        assert_eq!(out.len(), geom.len());

        for eff in ALL_JOURNEYS {
            assert!(render_journey_into(eff, &params, &geom, 45.0, 1.0, &mut out));
            assert_eq!(out.as_ptr(), ptr);
            assert_eq!(out.capacity(), cap);
            assert_eq!(out, render_journey(eff, &params, &geom, 45.0, 1.0).unwrap());
        }
    }

    #[test]
    fn tempest_nocturne_act3_rain_wraps_negative_slant_x() {
        use crate::config::{ColorOrder, ZoneConfig};
        use crate::geometry::ZoneLayout;

        let act3 = &TEMPEST_NOCTURNE_META.acts[2];
        let base_t = (act3.start_s + act3.end_s) * 0.5;
        let strip = ZoneConfig {
            id: "rain-left".to_string(),
            name: "Rain Left".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Matrix {
                leds: 64,
                rows: 8,
                cols: 8,
                x: 0.08,
                y: 0.88,
                angle: 0.0,
                length: 0.12,
                reverse: false,
                map: (0..64).collect(),
            },
        };
        let geom = ZoneGeometry::from_layout(&strip);
        let params = SceneParams::default();
        // Verify slant_x < 0 for every pixel in this bottom-left patch.
        assert!(geom.norm_pos.iter().all(|p| p[0] * 14.0 - p[1] * 4.5 < 0.0));
        // Over multiple timestamps, rain streaks should create temporal/spatial variance in cyan-blue.
        let mut saw_bright_streak = false;
        let first = render_journey(EffectId::TempestNocturne, &params, &geom, base_t, 1.0)
            .unwrap();
        for step in 1..20 {
            let cur = render_journey(
                EffectId::TempestNocturne,
                &params,
                &geom,
                base_t + step as f32 * 0.12,
                1.0,
            )
            .unwrap();
            if cur.iter().zip(&first).any(|(a, b)| a[2].abs_diff(b[2]) > 35) {
                saw_bright_streak = true;
                break;
            }
        }
        assert!(
            saw_bright_streak,
            "Act III rain streaks must appear where slant_x is negative"
        );
    }
}
