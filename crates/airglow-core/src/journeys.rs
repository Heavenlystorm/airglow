//! Multi-minute choreographed lighting journeys (5-act seamless visual symphonies).
//!
//! Each journey runs 3m20s–3m40s at default speed (`speed = 40`), evolving smoothly
//! through five distinct acts across both 2D whole-rig coordinates (`norm_pos`) and
//! per-fan ring / strip geometry (`local`, `fan_index`), and loops seamlessly with
//! zero discontinuity across `t = duration_s -> 0.0`.

use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;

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
    const INV_255: f32 = 1.0 / 255.0;
    let f = [
        c[0] as f32 * INV_255,
        c[1] as f32 * INV_255,
        c[2] as f32 * INV_255,
    ];
    let r = HueRot::new(deg).apply(f);
    to_u8(r)
}

// ---------------------------------------------------------------------------
// Shared procedural math & filmic color science helpers
// ---------------------------------------------------------------------------

const INV_TAU: f32 = 1.0 / TAU;
const FRAC_PI_2: f32 = std::f32::consts::FRAC_PI_2;

#[inline(always)]
fn floor_i32(x: f32) -> i32 {
    let i = x as i32;
    i - (x < i as f32) as i32
}

#[inline(always)]
fn wrap01(x: f32) -> f32 {
    let f = x - floor_i32(x) as f32;
    if f >= 1.0 { 0.0 } else { f }
}

/// Fast branchless sine approximation (`|err| < 5e-6` across finite inputs, bounded in `[-1, 1]`).
/// Pure inline IEEE float arithmetic — zero CRT `sinf` calls, fully SIMD auto-vectorizable.
#[inline(always)]
pub(crate) fn fast_sin(x: f32) -> f32 {
    let turns = x * INV_TAU;
    let t = turns - floor_i32(turns + 0.5) as f32;
    let abs_t = t.abs();
    let folded = abs_t.min(0.5 - abs_t).copysign(t);
    let z = folded * TAU;
    let z2 = z * z;
    z * (1.0
        + z2 * (-0.166_666_57
            + z2 * (8.333_026e-3 + z2 * (-1.980_741_8e-4 + z2 * 2.601_903e-6))))
}

/// Fast branchless cosine approximation (`|err| < 5e-6`, zero CRT `cosf` calls).
#[inline(always)]
pub(crate) fn fast_cos(x: f32) -> f32 {
    fast_sin(x + FRAC_PI_2)
}

/// Fast `exp(-x)` approximation for `x >= 0.0` (`|err| < 1e-4`, zero CRT `expf` calls).
#[inline(always)]
fn fast_exp_neg(x: f32) -> f32 {
    if x <= 0.0 {
        return 1.0;
    }
    if x >= 87.0 {
        return 0.0;
    }
    let u = x * std::f32::consts::LOG2_E;
    let n = u as i32;
    let f = u - n as f32;
    let p = 1.0
        + f * (-std::f32::consts::LN_2
            + f * (0.240_226_5 + f * (-0.055_504_11 + f * 0.008_424_8)));
    let scale = f32::from_bits(((127 - n) as u32) << 23);
    p * scale
}

/// Fast `atan2(y, x)` approximation (`|err| < 1.5e-4 rad`, zero CRT `atan2f` calls).
#[inline(always)]
fn fast_atan2(y: f32, x: f32) -> f32 {
    let ax = x.abs();
    let ay = y.abs();
    let max_v = ax.max(ay);
    if max_v == 0.0 {
        return 0.0;
    }
    let r = ax.min(ay) / max_v;
    let r2 = r * r;
    let mut a = r
        * (0.999_866
            + r2 * (-0.330_299_5 + r2 * (0.180_141 + r2 * (-0.085_133_0 + r2 * 0.020_835_1))));
    if ay > ax {
        a = FRAC_PI_2 - a;
    }
    if x < 0.0 {
        a = PI - a;
    }
    if y < 0.0 { -a } else { a }
}

fn make_pow01_lut(exp: f32) -> [f32; 258] {
    let mut lut = [0.0f32; 258];
    for (i, slot) in lut.iter_mut().take(257).enumerate() {
        *slot = (i as f32 / 256.0).powf(exp);
    }
    lut[257] = 1.0;
    lut
}

#[inline(always)]
fn pow01_lut(lut: &[f32; 258], x: f32) -> f32 {
    let f = x.clamp(0.0, 1.0) * 256.0;
    let i = f as usize;
    let a = lut[i];
    a + (lut[i + 1] - a) * (f - i as f32)
}

#[inline]
fn pow01_18_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(1.8))
}

#[inline]
fn pow01_19_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(1.9))
}

#[inline]
fn pow01_22_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(2.2))
}

#[inline]
fn pow01_24_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(2.4))
}

#[inline]
fn pow01_28_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(2.8))
}

#[inline(always)]
fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let u = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

#[inline(always)]
fn smootherstep(e0: f32, e1: f32, x: f32) -> f32 {
    let u = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    u * u * u * (u * (u * 6.0 - 15.0) + 10.0)
}

#[inline(always)]
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let f = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

#[inline(always)]
fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline(always)]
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

/// Filmic highlight rolloff: linear below `0.85`, gently compressing excess energy
/// with a subtle incandescent core bleed so intense highlights never look flatly clipped.
#[inline(always)]
fn filmic_tone(c: [f32; 3]) -> [f32; 3] {
    let r = c[0].max(0.0);
    let g = c[1].max(0.0);
    let b = c[2].max(0.0);
    let peak = r.max(g).max(b);
    if peak <= 0.85 {
        return [r, g, b];
    }
    let bleed = ((peak - 0.85) * 0.24).min(0.45);
    #[inline(always)]
    fn comp(v: f32, bleed: f32) -> f32 {
        let boosted = v + bleed;
        if boosted <= 0.85 {
            boosted
        } else {
            let over = boosted - 0.85;
            (0.85 + 0.15 * (1.0 - fast_exp_neg(over * 2.6))).min(1.0)
        }
    }
    [comp(r, bleed), comp(g, bleed), comp(b, bleed)]
}

/// Precomputed Rodrigues rotation matrix around the `(1, 1, 1)` luminance axis.
#[derive(Clone, Copy)]
struct HueRot(Option<(f32, f32, f32)>);

impl HueRot {
    #[inline]
    fn new(deg: u16) -> Self {
        let d = deg % 360;
        if d == 0 {
            Self(None)
        } else {
            let (sin_a, cos_a) = (d as f32).to_radians().sin_cos();
            let k = (1.0 - cos_a) * (1.0 / 3.0);
            let s = sin_a * 0.577_350_26; // 1 / sqrt(3)
            Self(Some((cos_a + k, k - s, k + s)))
        }
    }

    #[inline(always)]
    fn apply(self, c: [f32; 3]) -> [f32; 3] {
        match self.0 {
            None => c,
            Some((m00, m01, m02)) => [
                (c[0] * m00 + c[1] * m01 + c[2] * m02).clamp(0.0, 1.0),
                (c[0] * m02 + c[1] * m00 + c[2] * m01).clamp(0.0, 1.0),
                (c[0] * m01 + c[1] * m02 + c[2] * m00).clamp(0.0, 1.0),
            ],
        }
    }
}

/// Pre-scaled finalizer combining `filmic_tone`, optional hue rotation, `bright`, and `u8` scaling
/// with `bright * 255.0` folded into the matrix to avoid 3 redundant per-LED multiplies.
#[derive(Clone, Copy)]
struct LedFinalizer {
    b255: f32,
    rot: Option<(f32, f32, f32)>,
}

impl LedFinalizer {
    #[inline]
    fn new(hue_shift: u16, bright: f32) -> Self {
        let b255 = bright.clamp(0.0, 1.0) * 255.0;
        let rot = HueRot::new(hue_shift)
            .0
            .map(|(m00, m01, m02)| (m00 * b255, m01 * b255, m02 * b255));
        Self { b255, rot }
    }

    #[inline(always)]
    fn finalize(self, col: [f32; 3]) -> [u8; 3] {
        let t = filmic_tone(col);
        match self.rot {
            None => [
                (t[0] * self.b255 + 0.5) as u8,
                (t[1] * self.b255 + 0.5) as u8,
                (t[2] * self.b255 + 0.5) as u8,
            ],
            Some((m00, m01, m02)) => {
                let lim = self.b255;
                [
                    ((t[0] * m00 + t[1] * m01 + t[2] * m02).clamp(0.0, lim) + 0.5) as u8,
                    ((t[0] * m02 + t[1] * m00 + t[2] * m01).clamp(0.0, lim) + 0.5) as u8,
                    ((t[0] * m01 + t[1] * m02 + t[2] * m00).clamp(0.0, lim) + 0.5) as u8,
                ]
            }
        }
    }
}

/// Precomputed affine 2D position rotation around `(0.5, 0.5)` (branchless, SIMD-friendly).
#[derive(Clone, Copy)]
struct PosRot {
    c: f32,
    s: f32,
    tx: f32,
    ty: f32,
}

impl PosRot {
    #[inline]
    fn new(angle_deg: u16) -> Self {
        let d = angle_deg % 360;
        if d == 0 {
            Self {
                c: 1.0,
                s: 0.0,
                tx: 0.0,
                ty: 0.0,
            }
        } else {
            let (s, c) = (d as f32).to_radians().sin_cos();
            Self {
                c,
                s,
                tx: 0.5 - 0.5 * c + 0.5 * s,
                ty: 0.5 - 0.5 * s - 0.5 * c,
            }
        }
    }

    #[inline(always)]
    fn apply(self, pos: [f32; 2]) -> [f32; 2] {
        [
            pos[0] * self.c - pos[1] * self.s + self.tx,
            pos[0] * self.s + pos[1] * self.c + self.ty,
        ]
    }
}

/// Converts a 32-bit hash word into a uniform `f32` in `[0.0, 1.0)` via IEEE-754 mantissa
/// packing (zero int-to-float conversion, zero float multiply, vectorizable in 3 ops).
#[inline(always)]
fn u32_to_unit_f32(u: u32) -> f32 {
    f32::from_bits(0x3F80_0000 | (u >> 9)) - 1.0
}

#[inline(always)]
fn mix_hash_u32(v: u32) -> f32 {
    let m = (v ^ (v >> 13)).wrapping_mul(1_274_126_177);
    u32_to_unit_f32(m ^ (m >> 16))
}

#[inline(always)]
fn hash2(ix: i32, iy: i32) -> f32 {
    const KX: u32 = 374_761_393;
    const KY: u32 = 668_265_263;
    mix_hash_u32((ix as u32).wrapping_mul(KX) ^ (iy as u32).wrapping_mul(KY))
}

#[inline(always)]
fn hash1(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x045D_9F3B) ^ salt;
    x = ((x >> 16) ^ x).wrapping_mul(0x045D_9F3B);
    u32_to_unit_f32((x >> 16) ^ x)
}

/// Smooth 2D value noise in `[0.0, 1.0)` with hoisted row/column hash terms (6 muls instead of 12).
#[inline(always)]
fn noise2(x: f32, y: f32) -> f32 {
    let ix = floor_i32(x);
    let iy = floor_i32(y);
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    const KX: u32 = 374_761_393;
    const KY: u32 = 668_265_263;
    let x0 = (ix as u32).wrapping_mul(KX);
    let x1 = x0.wrapping_add(KX);
    let y0 = (iy as u32).wrapping_mul(KY);
    let y1 = y0.wrapping_add(KY);
    let a = mix_hash_u32(x0 ^ y0);
    let b = mix_hash_u32(x1 ^ y0);
    let c = mix_hash_u32(x0 ^ y1);
    let d = mix_hash_u32(x1 ^ y1);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

/// Lightweight 3-octave FBM in `[0.0, 1.0)` (`0.56 + 0.30 + 0.14 == 1.0`, no clamp needed).
#[inline(always)]
fn fbm2(x: f32, y: f32) -> f32 {
    let n1 = noise2(x, y);
    let n2 = noise2(x * 2.03 + 17.3, y * 2.03 - 9.1);
    let n3 = noise2(x * 4.07 - 5.4, y * 4.07 + 23.8);
    n1 * 0.56 + n2 * 0.30 + n3 * 0.14
}

/// Periodic angle with exact integer `cycles` over `duration` so `phase = duration -> 0` is C∞ seamless.
#[inline(always)]
fn loop_angle(phase: f32, duration: f32, cycles: i32) -> f32 {
    TAU * (cycles as f32) * (phase / duration)
}

/// Precomputed circular periodic FBM offset `(ox, oy)` for a frame.
#[inline]
fn periodic_offset(phase: f32, duration: f32, cycles: i32, radius: f32) -> (f32, f32) {
    let (s, c) = loop_angle(phase, duration, cycles).sin_cos();
    (radius * c, radius * s)
}

/// Computes smooth quintic periodic weights for the 5 acts on `[0, duration_s)` without `fmodf`.
fn circular_act_weights(meta: &JourneyMeta, phase: f32, fade_s: f32) -> [f32; 5] {
    let d = meta.duration_s;
    let half_d = 0.5 * d;
    let half_fade = fade_s * 0.5;
    let mut w = [0.0f32; 5];
    let mut sum = 0.0f32;
    for (i, act) in meta.acts.iter().take(5).enumerate() {
        let mid = 0.5 * (act.start_s + act.end_s);
        let half = 0.5 * (act.end_s - act.start_s);
        let mut delta = phase - mid;
        if delta > half_d {
            delta -= d;
        } else if delta < -half_d {
            delta += d;
        }
        let outside = delta.abs() - half;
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

/// Returns `Some(k)` if act `k` carries essentially 100% of the frame weight so the inner LED
/// loop can skip all multi-act branches and weighting.
#[inline]
fn single_active_act(w: &[f32; 5]) -> Option<usize> {
    for (idx, &wt) in w.iter().enumerate() {
        if wt > 0.999 {
            return Some(idx);
        }
    }
    None
}

#[inline]
fn prepare_out(out: &mut Vec<[u8; 3]>, n: usize) {
    if out.len() != n {
        out.resize(n, [0, 0, 0]);
    }
}

/// Normalized local progress `0.0..=1.0` across an act (clamped cleanly for non-wrapping inner acts).
#[inline]
fn act_progress(act: &JourneyAct, phase: f32) -> f32 {
    let span = (act.end_s - act.start_s).max(1e-4);
    ((phase - act.start_s) / span).clamp(0.0, 1.0)
}

/// Circular distance on `[0, 1)` around a fan ring (inputs in `[0, 1]`).
#[inline]
fn ring_dist(a: f32, b: f32) -> f32 {
    let d = (a - b).abs();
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

/// Returns `true` on x86_64 CPUs supporting both AVX2 and FMA (cached by std).
#[inline(always)]
pub(crate) fn has_avx2_fma() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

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
    #[cfg(target_arch = "x86_64")]
    if has_avx2_fma() && geom.len() >= 8 {
        return unsafe { avx2::render_journey_into_avx2(effect, params, geom, t, bright, out) };
    }
    render_journey_into_scalar(effect, params, geom, t, bright, out)
}

fn render_journey_into_scalar(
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
    let meta = &CELESTIAL_ODYSSEY_META;
    let d = meta.duration_s;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    prepare_out(out, n);

    let pos_rot = PosRot::new(params.angle);
    let fin = LedFinalizer::new(params.hue_shift, bright);
    let tau_phase_over_d = TAU * (phase / d);
    let single = single_active_act(&w);

    let act0_on = w[0] > 0.001;
    let act1_on = w[1] > 0.001;
    let act2_on = w[2] > 0.001;
    let act3_on = w[3] > 0.001;
    let act4_on = w[4] > 0.001;

    let (neb_ox, neb_oy) = if act0_on {
        periodic_offset(phase, d, 3, 1.35)
    } else {
        (0.0, 0.0)
    };

    let mut protostars = [([0.0f32; 2], [0.0f32; 3]); 3];
    let mut nursery_scale = 0.0f32;
    if act1_on {
        let u1 = act_progress(&meta.acts[1], phase);
        nursery_scale = 0.88 * (0.55 + 0.45 * smoothstep(0.0, 0.65, u1));
        let p0 = 0.55 + 0.45 * fast_sin(phase * 0.72 + 0.3).powi(2);
        let p1 = 0.50 + 0.50 * fast_sin(phase * 0.58 + 2.1).powi(2);
        let p2 = 0.48 + 0.52 * fast_sin(phase * 0.84 + 4.0).powi(2);
        protostars = [
            (
                [
                    0.28 + 0.16 * fast_sin(phase * 0.13 + 0.4),
                    0.34 + 0.18 * fast_cos(phase * 0.11 + 1.2),
                ],
                scale3([1.00, 0.80, 0.56], p0 * 0.92),
            ),
            (
                [
                    0.70 + 0.15 * fast_cos(phase * 0.15 + 2.5),
                    0.56 + 0.19 * fast_sin(phase * 0.09 + 0.8),
                ],
                scale3([0.98, 0.46, 0.82], p1 * 0.92),
            ),
            (
                [
                    0.48 + 0.20 * fast_sin(phase * 0.10 + 4.1),
                    0.68 + 0.14 * fast_cos(phase * 0.14 + 3.0),
                ],
                scale3([0.42, 0.88, 1.00], p2 * 0.92),
            ),
        ];
    }
    const NEB_STOPS: [[f32; 3]; 5] = [
        [0.03, 0.02, 0.10],
        [0.08, 0.24, 0.68],
        [0.64, 0.18, 0.78],
        [0.98, 0.44, 0.66],
        [1.00, 0.80, 0.52],
    ];
    let p_055 = phase * 0.055;
    let p_042 = phase * 0.042;
    let p_048 = phase * 0.048;
    let p_052 = phase * 0.052;
    let p_030 = phase * 0.03;
    let p_025 = phase * 0.025;

    let (vortex_spin_22, ring_phase, core_pull_amp) = if act2_on {
        let u2 = act_progress(&meta.acts[2], phase);
        let vortex_spin = phase * (0.65 + 0.75 * u2);
        let ring_rate = 0.28 + 0.62 * smoothstep(0.0, 1.0, u2);
        (vortex_spin * 2.2, phase * ring_rate, (0.45 + 0.55 * u2) * 0.90)
    } else {
        (0.0, 0.0, 0.0)
    };
    let fan_count = geom.fan_rings.len().clamp(1, 32);
    let mut act3_fan_heads = [0.0f32; 32];
    if act2_on {
        for (fidx, slot) in act3_fan_heads.iter_mut().take(fan_count).enumerate() {
            let dir = if fidx.is_multiple_of(2) { 1.0 } else { -1.0 };
            *slot = wrap01(ring_phase * dir + fidx as f32 * 0.31);
        }
    }

    let (
        inv_sing_r,
        sing_amp,
        w1_active,
        w2_active,
        w3_active,
        r_wave1,
        r_wave2,
        r_wave3_82,
        env1,
        env2,
        env3,
    ) = if act3_on {
        let u3 = act_progress(&meta.acts[3], phase);
        let collapse = smoothstep(0.0, 0.18, u3) * (1.0 - smoothstep(0.18, 0.27, u3));
        let w1_u = ((u3 - 0.17) * 2.0).clamp(0.0, 1.0);
        let w2_u = ((u3 - 0.34) / 0.48).clamp(0.0, 1.0);
        let w3_u = ((u3 - 0.50) * 2.0).clamp(0.0, 1.0);
        let core_flash = (1.0 - smoothstep(0.16, 0.38, u3)) * smoothstep(0.10, 0.20, u3);
        let sing_r = (0.26 - 0.14 * collapse).max(0.06);
        let w1_act = w1_u > 0.001 && w1_u < 0.999;
        let w2_act = w2_u > 0.001 && w2_u < 0.999;
        let w3_act = w3_u > 0.001;
        let e1 = if w1_act { (1.0 - w1_u).powf(0.65) } else { 0.0 };
        let e2 = if w2_act { (1.0 - w2_u).powf(0.7) } else { 0.0 };
        let e3 = if w3_act {
            smoothstep(0.0, 0.22, w3_u) * (1.0 - 0.35 * w3_u)
        } else {
            0.0
        };
        (
            1.0 / sing_r,
            (collapse + core_flash * 1.4) * 1.35,
            w1_act,
            w2_act,
            w3_act,
            w1_u * 1.05,
            w2_u * 1.08,
            w3_u * (1.12 * 0.82),
            e1,
            e2,
            e3,
        )
    } else {
        (0.0, 0.0, false, false, false, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
    };
    const WAVE3_STOPS: [[f32; 3]; 4] = [
        [0.18, 0.92, 0.76],
        [0.26, 0.68, 1.00],
        [0.88, 0.48, 0.86],
        [1.00, 0.78, 0.60],
    ];
    let p_05 = phase * 0.05;
    let p_04 = phase * 0.04;
    let p_16 = phase * 1.6;
    let p_14 = phase * 1.4;

    let (veil_ox, veil_oy) = if act4_on {
        periodic_offset(phase, d, 2, 1.25)
    } else {
        (0.0, 0.0)
    };

    const INV_034: f32 = 1.0 / 0.34;
    const R2_034: f32 = 0.34 * 0.34;
    const INV_030: f32 = 1.0 / 0.30;
    const INV_024: f32 = 1.0 / 0.24;
    const INV_016: f32 = 1.0 / 0.16;
    const INV_028: f32 = 1.0 / 0.28;

    let lut22 = pow01_22_lut();
    let lut24 = pow01_24_lut();

    let eval_act0 = |i: usize, pos: [f32; 2]| -> [f32; 3] {
        let mut a = [0.014, 0.014, 0.052];
        let neb = fbm2(pos[0] * 2.6 + pos[1] * 0.8 + neb_ox, pos[1] * 2.4 + neb_oy);
        let wisp = smoothstep(0.42, 0.82, neb);
        let wisp_col = mix3(
            [0.16, 0.08, 0.42],
            [0.58, 0.18, 0.66],
            smoothstep(0.45, 0.85, pos[0] * 0.6 + pos[1] * 0.4),
        );
        a = add3(a, scale3(wisp_col, wisp * 0.62));
        let sh = hash1(i, 0x1357_9BDF);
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
        a
    };

    let eval_act1 = |pos: [f32; 2]| -> [f32; 3] {
        let wx = fbm2(pos[0] * 2.4 + p_055, pos[1] * 2.4 - p_042);
        let wy = fbm2(pos[0] * 2.4 - p_048 + 7.1, pos[1] * 2.4 + p_052 + 3.4);
        let cloud = fbm2(
            pos[0] * 3.1 + (wx - 0.5) * 1.6 + p_030,
            pos[1] * 3.1 + (wy - 0.5) * 1.6 - p_025,
        );
        let mut a = scale3(palette_sample(&NEB_STOPS, cloud), nursery_scale);
        for &(pcenter, pcol_scaled) in &protostars {
            let dx = pos[0] - pcenter[0];
            let dy = pos[1] - pcenter[1];
            let d2 = dx * dx + dy * dy;
            if d2 < R2_034 {
                let halo = pow01_lut(lut24, 1.0 - d2.sqrt() * INV_034);
                a = add3(a, scale3(pcol_scaled, halo));
            }
        }
        a
    };

    let eval_act2 = |r: f32, theta: f32, loc: f32, fidx: usize| -> [f32; 3] {
        let spiral = 0.5 + 0.5 * fast_sin(theta * 2.0 + r * 11.5 + vortex_spin_22);
        let arm = pow01_lut(lut22, spiral) * (0.28 + 0.72 * smoothstep(0.05, 0.58, r));
        let cp = (1.0 - r * INV_030).max(0.0);
        let core_pull = cp * cp * core_pull_amp;
        let mut a = [0.02, 0.015, 0.08];
        let arm_col = mix3([0.36, 0.14, 0.88], [0.16, 0.86, 1.0], smoothstep(0.15, 0.65, r));
        a = add3(a, scale3(arm_col, arm * 0.82));
        a = add3(a, scale3([1.0, 0.82, 0.50], core_pull));
        let head = if fidx < fan_count {
            act3_fan_heads[fidx]
        } else {
            let dir = if fidx.is_multiple_of(2) { 1.0 } else { -1.0 };
            wrap01(ring_phase * dir + fidx as f32 * 0.31)
        };
        let d_ring = ring_dist(loc, head);
        if d_ring < 0.24 {
            let arc = pow01_lut(lut22, 1.0 - d_ring * INV_024);
            let arc_col = mix3([0.28, 0.92, 1.0], [1.0, 0.88, 0.64], arc);
            a = add3(a, scale3(arc_col, arc * 0.78));
        }
        a
    };

    let eval_act3 = |pos: [f32; 2], r: f32, theta: f32, loc: f32, fidx: usize| -> [f32; 3] {
        let mut a = [0.018, 0.012, 0.048];
        let s0 = (1.0 - r * inv_sing_r).max(0.0);
        if s0 > 0.0 {
            a = add3(a, scale3([1.0, 0.95, 0.82], s0 * s0 * sing_amp));
        }
        if w1_active {
            let behind = r_wave1 - r;
            if behind > -0.10 && behind < 0.34 {
                let c0 = (1.0 - behind.abs() * 10.0).max(0.0);
                let crest = c0 * c0;
                let wake = if behind >= 0.0 {
                    let u = (1.0 - behind * INV_034).max(0.0);
                    u * u.sqrt()
                } else {
                    0.0
                };
                let wake_col = mix3([0.98, 0.28, 0.58], [0.22, 0.92, 1.0], wake);
                a = add3(a, scale3(wake_col, wake * 0.95 * env1));
                a = add3(a, scale3([1.0, 0.96, 0.84], crest * 1.25 * env1));
            }
        }
        if w2_active {
            let b0 = (1.0 - (r - r_wave2).abs() * INV_016).max(0.0);
            if b0 > 0.0 {
                let band = b0 * b0;
                let ray = 0.65 + 0.35 * fast_sin(theta * 7.0 + p_16);
                let shell_col = mix3([0.52, 0.22, 1.0], [0.18, 0.96, 0.86], ray);
                a = add3(a, scale3(shell_col, band * 0.92 * env2));
                let glint_p = wrap01(loc * 3.0 - p_14 + fidx as f32 * 0.4);
                let g = 1.0 - (glint_p - 0.5).abs() * 2.0;
                let g2 = g * g;
                let glint = g2 * g2 * g * band * env2;
                a = add3(a, scale3([0.96, 0.92, 1.0], glint * 0.85));
            }
        }
        if w3_active {
            let ring = (1.0 - (r - r_wave3_82).abs() * INV_028).max(0.0);
            if ring > 0.0 {
                let tex = fbm2(pos[0] * 3.4 + p_05, pos[1] * 3.4 - p_04);
                let neb_col = palette_sample(&WAVE3_STOPS, tex);
                a = add3(a, scale3(neb_col, ring * (0.45 + 0.55 * tex) * 0.85 * env3));
            }
        }
        a
    };

    let eval_act4 = |i: usize, pos: [f32; 2]| -> [f32; 3] {
        let mut a = [0.016, 0.020, 0.062];
        let veil = fbm2(pos[0] * 2.5 - pos[1] * 0.5 + veil_ox, pos[1] * 2.5 + veil_oy);
        let curtain = smoothstep(0.32, 0.82, veil);
        let veil_col = mix3([0.14, 0.78, 0.76], [0.46, 0.24, 0.82], smoothstep(0.15, 0.85, pos[1]));
        a = add3(a, scale3(veil_col, curtain * 0.68));
        let sh = hash1(i, 0x1357_9BDF);
        if sh > 0.58 {
            let k_cyc = 18 + ((sh * 37.0) as i32);
            let ang = tau_phase_over_d * (k_cyc as f32) + sh * TAU;
            let s = 0.5 + 0.5 * fast_sin(ang);
            let s2 = s * s;
            let tw = s2 * s2;
            a = add3(a, scale3([0.92, 0.97, 1.0], tw * 0.88));
        }
        a
    };

    match single {
        Some(0) => {
            for (i, (dst, &raw_pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                *dst = fin.finalize(eval_act0(i, pos_rot.apply(raw_pos)));
            }
        }
        Some(1) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act1(pos_rot.apply(raw_pos)));
            }
        }
        Some(2) => {
            for (((dst, &raw_pos), &loc), &fidx) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .zip(geom.fan_index.iter())
            {
                let pos = pos_rot.apply(raw_pos);
                let dx = pos[0] - 0.5;
                let dy = pos[1] - 0.5;
                let r = (dx * dx + dy * dy).sqrt();
                let th = fast_atan2(dy, dx);
                *dst = fin.finalize(eval_act2(r, th, loc, fidx));
            }
        }
        Some(3) => {
            for (((dst, &raw_pos), &loc), &fidx) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .zip(geom.fan_index.iter())
            {
                let pos = pos_rot.apply(raw_pos);
                let dx = pos[0] - 0.5;
                let dy = pos[1] - 0.5;
                let r = (dx * dx + dy * dy).sqrt();
                let th = if w2_active { fast_atan2(dy, dx) } else { 0.0 };
                *dst = fin.finalize(eval_act3(pos, r, th, loc, fidx));
            }
        }
        Some(4) => {
            for (i, (dst, &raw_pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                *dst = fin.finalize(eval_act4(i, pos_rot.apply(raw_pos)));
            }
        }
        _ => {
            for (i, (((dst, &raw_pos), &loc), &fidx)) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .zip(geom.fan_index.iter())
                .enumerate()
            {
                let pos = pos_rot.apply(raw_pos);
                let mut col = [0.0f32; 3];
                if act0_on {
                    col = add3(col, scale3(eval_act0(i, pos), w[0]));
                }
                if act1_on {
                    col = add3(col, scale3(eval_act1(pos), w[1]));
                }
                if act2_on || act3_on {
                    let dx = pos[0] - 0.5;
                    let dy = pos[1] - 0.5;
                    let r = (dx * dx + dy * dy).sqrt();
                    let th = if act2_on || w2_active {
                        fast_atan2(dy, dx)
                    } else {
                        0.0
                    };
                    if act2_on {
                        col = add3(col, scale3(eval_act2(r, th, loc, fidx), w[2]));
                    }
                    if act3_on {
                        col = add3(col, scale3(eval_act3(pos, r, th, loc, fidx), w[3]));
                    }
                }
                if act4_on {
                    col = add3(col, scale3(eval_act4(i, pos), w[4]));
                }
                *dst = fin.finalize(col);
            }
        }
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
    let meta = &ABYSSAL_REEF_META;
    let d = meta.duration_s;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    prepare_out(out, n);

    let pos_rot = PosRot::new(params.angle);
    let fin = LedFinalizer::new(params.hue_shift, bright);
    let single = single_active_act(&w);

    let act0_on = w[0] > 0.001;
    let act1_on = w[1] > 0.001;
    let act2_on = w[2] > 0.001;
    let act3_on = w[3] > 0.001;
    let act4_on = w[4] > 0.001;

    let (la14, la11, la9, la17, la5) = if act0_on {
        (
            loop_angle(phase, d, 14),
            loop_angle(phase, d, 11),
            loop_angle(phase, d, 9),
            loop_angle(phase, d, 17),
            loop_angle(phase, d, 5),
        )
    } else {
        (0.0, 0.0, 0.0, 0.0, 0.0)
    };

    let (surf_y, top_amp, cur_ox, cur_oy) = if act1_on {
        let u1 = act_progress(&meta.acts[1], phase);
        (
            0.55 - 0.52 * smoothstep(0.0, 0.85, u1),
            (1.0 - 0.72 * u1) * 0.62,
            -phase * 0.12,
            phase * 0.03,
        )
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };

    #[derive(Clone, Copy, Default)]
    struct JellyPre {
        pos: [f32; 2],
        outer_r_sq: f32,
        inv_outer_r: f32,
        rim_r: f32,
        sway_base: f32,
        bell_col: [f32; 3],
        tent_col: [f32; 3],
    }
    let mut jellies = [JellyPre::default(); 4];
    if act2_on {
        let raw = [
            (
                [
                    0.26 + 0.22 * fast_sin(phase * 0.16 + 0.3),
                    0.38 + 0.24 * fast_cos(phase * 0.11 + 1.1),
                ],
                0.5 + 0.5 * fast_sin(phase * 1.15 + 0.2),
                [0.14, 0.96, 0.92],
                [0.44, 0.34, 1.00],
            ),
            (
                [
                    0.68 + 0.20 * fast_cos(phase * 0.14 + 2.2),
                    0.52 + 0.22 * fast_sin(phase * 0.13 + 0.7),
                ],
                0.5 + 0.5 * fast_sin(phase * 0.95 + 1.9),
                [0.32, 0.88, 1.00],
                [0.86, 0.34, 0.92],
            ),
            (
                [
                    0.48 + 0.28 * fast_sin(phase * 0.12 + 4.1),
                    0.64 + 0.20 * fast_cos(phase * 0.15 + 2.8),
                ],
                0.5 + 0.5 * fast_sin(phase * 1.32 + 3.5),
                [0.24, 1.00, 0.76],
                [0.18, 0.58, 1.00],
            ),
            (
                [
                    0.78 + 0.16 * fast_sin(phase * 0.18 + 5.0),
                    0.28 + 0.18 * fast_cos(phase * 0.12 + 4.2),
                ],
                0.5 + 0.5 * fast_sin(phase * 1.08 + 5.1),
                [0.54, 0.76, 1.00],
                [0.96, 0.42, 0.78],
            ),
        ];
        for (dst, (pos, pulse, bell_col, tent_col)) in jellies.iter_mut().zip(raw) {
            let bell_r = 0.16 + 0.06 * pulse;
            let outer_r = bell_r * 1.4;
            let pulse_gain = 0.45 + 0.55 * pulse;
            *dst = JellyPre {
                pos,
                outer_r_sq: outer_r * outer_r,
                inv_outer_r: 1.0 / outer_r,
                rim_r: bell_r * 0.55,
                sway_base: -phase * 2.6 + pos[0] * 10.0,
                bell_col: scale3(bell_col, pulse_gain),
                tent_col: scale3(tent_col, pulse_gain * 0.78),
            };
        }
    }
    let cilia_phase = phase * 4.5;

    let mut ripples = [([0.0f32; 2], 0.0f32, 0.0f32, 0.0f32, 0.0f32); 3];
    if act3_on {
        let raw = [
            ([0.28, 0.62], wrap01(phase * 0.22)),
            ([0.74, 0.42], wrap01(phase * 0.22 + 0.36)),
            ([0.50, 0.78], wrap01(phase * 0.22 + 0.71)),
        ];
        for (dst, (rc, rp)) in ripples.iter_mut().zip(raw) {
            let rad = rp * 0.88;
            let lo = (rad - 0.11).max(0.0);
            let hi = rad + 0.11;
            *dst = (rc, rad, 1.0 - rp, lo * lo, hi * hi);
        }
    }
    const TIDE_STOPS: [[f32; 3]; 4] = [
        [0.01, 0.05, 0.16],
        [0.06, 0.42, 0.88],
        [0.10, 0.94, 0.84],
        [0.54, 1.00, 0.86],
    ];
    let tide_ox = -phase * 0.22;
    let tide_oy = phase * 0.07;
    let tide_phase = phase * 1.15;

    let (swirl_ox, swirl_oy) = if act4_on {
        periodic_offset(phase, d, 3, 1.3)
    } else {
        (0.0, 0.0)
    };
    let mut bubbles = [[0.0f32; 2]; 5];
    if act4_on {
        let phase_over_d = phase / d;
        for (b, slot) in bubbles.iter_mut().enumerate() {
            let bf = b as f32;
            let bx = 0.14 + bf * 0.18 + 0.04 * fast_sin(loop_angle(phase, d, 6 + b as i32) + bf);
            let by = 1.0 - wrap01(phase_over_d * (10.0 + bf * 2.0) + bf * 0.23);
            *slot = [bx, by];
        }
    }

    const INV_045: f32 = 1.0 / 0.45;
    const INV_0075: f32 = 1.0 / 0.075;
    const INV_009: f32 = 1.0 / 0.09;
    const INV_034: f32 = 1.0 / 0.34;
    const INV_011: f32 = 1.0 / 0.11;
    const R2_BUB: f32 = 0.15 * 0.15;
    const INV_015: f32 = 1.0 / 0.15;

    let lut19 = pow01_19_lut();
    let lut24 = pow01_24_lut();
    let lut28 = pow01_28_lut();

    let eval_act0 = |pos: [f32; 2]| -> [f32; 3] {
        let depth = pos[1].clamp(0.0, 1.0);
        let water = mix3([0.06, 0.52, 0.68], [0.02, 0.14, 0.34], depth);
        let c1 = fast_sin(pos[0] * 11.0 + pos[1] * 6.0 + la14);
        let c2 = fast_cos(pos[0] * 8.5 - pos[1] * 9.5 - la11);
        let c3 = fast_sin(pos[0] * 6.0 + pos[1] * 12.5 + la9);
        let c4 = fast_cos(pos[0] * 13.0 - pos[1] * 4.5 + la17);
        let caustic = pow01_lut(lut28, (c1 + c2 + c3 + c4) * 0.125 + 0.5);
        let surface_k = (1.0 - depth * 0.72).clamp(0.18, 1.0);
        let beam_x = pos[0] - pos[1] * 0.28;
        let b0 = 0.5 + 0.5 * fast_sin(beam_x * 9.0 + la5);
        let b2 = b0 * b0;
        let beam = b2 * b2 * (1.0 - depth * 0.65);
        let mut a = water;
        a = add3(a, scale3([0.36, 0.98, 0.94], caustic * surface_k * 0.95));
        add3(a, scale3([1.00, 0.94, 0.72], beam * 0.48))
    };

    let eval_act1 = |i: usize, pos: [f32; 2]| -> [f32; 3] {
        let tg = (1.0 - (pos[1] - surf_y).max(0.0) * INV_045).max(0.0);
        let top_glow = tg * tg * top_amp;
        let current = fbm2(pos[0] * 2.8 + cur_ox, pos[1] * 3.8 + cur_oy);
        let mut a = mix3([0.015, 0.045, 0.16], [0.05, 0.34, 0.74], current * 0.78);
        a = add3(a, scale3([0.24, 0.82, 0.96], top_glow));
        let ph = hash1(i, 0x2468_ACE1);
        if ph > 0.55 {
            let rise = wrap01(pos[1] + phase * (0.14 + ph * 0.12) + ph);
            let m = 1.0 - (rise - 0.5).abs() * 2.0;
            let m2 = m * m;
            let m4 = m2 * m2;
            let mote = m4 * m4 * smoothstep(0.55, 0.95, ph);
            a = add3(a, scale3([0.62, 0.98, 0.92], mote * 0.85));
        }
        a
    };

    let eval_act2 = |pos: [f32; 2], loc: f32| -> [f32; 3] {
        let mut a = [0.008, 0.022, 0.070];
        let mut near_jelly = 0.0f32;
        for j in &jellies {
            let dx = pos[0] - j.pos[0];
            let dy = pos[1] - j.pos[1];
            let d2 = dx * dx + dy * dy;
            if d2 < j.outer_r_sq {
                let dist = d2.sqrt();
                let umbrella = pow01_lut(lut19, 1.0 - dist * j.inv_outer_r);
                let r0 = (1.0 - (dist - j.rim_r).abs() * INV_0075).max(0.0);
                let glow = umbrella * 0.70 + r0 * r0 * 0.65;
                a = add3(a, scale3(j.bell_col, glow));
                near_jelly = near_jelly.max(umbrella);
            }
            if dy > 0.0 && dy < 0.34 && dx.abs() < 0.125 {
                let sway = fast_sin(dy * 16.0 + j.sway_base) * 0.035;
                let tx = (dx - sway).abs();
                if tx < 0.09 {
                    let u = 1.0 - tx * INV_009;
                    let tk = u * u * (1.0 - dy * INV_034);
                    a = add3(a, scale3(j.tent_col, tk));
                }
            }
        }
        if near_jelly > 0.08 {
            let c = 0.5 + 0.5 * fast_sin(loc * (TAU * 4.0) - cilia_phase);
            let cilia = c * c * c;
            a = add3(a, scale3([0.55, 1.0, 0.94], cilia * near_jelly * 0.65));
        }
        a
    };

    let eval_act3 = |pos: [f32; 2]| -> [f32; 3] {
        let tide_wave = fbm2(pos[0] * 3.0 + tide_ox, pos[1] * 2.6 + tide_oy);
        let cr = 0.5 + 0.5 * fast_sin(pos[0] * 6.5 - tide_phase + tide_wave * 3.2);
        let crest = cr * cr;
        let mut a = palette_sample(&TIDE_STOPS, crest * 0.75 + tide_wave * 0.25);
        for &(rc, rad, fade, lo_sq, hi_sq) in &ripples {
            let dx = pos[0] - rc[0];
            let dy = pos[1] - rc[1];
            let d2 = dx * dx + dy * dy;
            if d2 > lo_sq && d2 < hi_sq {
                let dist = d2.sqrt();
                let u = (1.0 - (dist - rad).abs() * INV_011).max(0.0);
                if u > 0.0 {
                    let ring = u * u * fade;
                    let rcol = mix3([0.48, 0.24, 1.0], [0.24, 1.0, 0.90], ring);
                    a = add3(a, scale3(rcol, ring * 0.95));
                }
            }
        }
        a
    };

    let eval_act4 = |pos: [f32; 2]| -> [f32; 3] {
        let depth = pos[1].clamp(0.0, 1.0);
        let up_swirl = fbm2(pos[0] * 2.8 + swirl_ox, pos[1] * 2.8 + swirl_oy);
        let mut a = mix3([0.05, 0.42, 0.64], [0.02, 0.12, 0.30], depth);
        a = add3(a, scale3([0.16, 0.76, 0.86], up_swirl * (1.0 - depth * 0.55) * 0.58));
        for &[bx, by] in &bubbles {
            let dx = pos[0] - bx;
            let dy = pos[1] - by;
            let d2 = dx * dx + dy * dy;
            if d2 < R2_BUB {
                let bub = pow01_lut(lut24, 1.0 - d2.sqrt() * INV_015);
                a = add3(a, scale3([0.74, 0.98, 1.0], bub * 0.75));
            }
        }
        a
    };

    match single {
        Some(0) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act0(pos_rot.apply(raw_pos)));
            }
        }
        Some(1) => {
            for (i, (dst, &raw_pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                *dst = fin.finalize(eval_act1(i, pos_rot.apply(raw_pos)));
            }
        }
        Some(2) => {
            for ((dst, &raw_pos), &loc) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
            {
                *dst = fin.finalize(eval_act2(pos_rot.apply(raw_pos), loc));
            }
        }
        Some(3) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act3(pos_rot.apply(raw_pos)));
            }
        }
        Some(4) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act4(pos_rot.apply(raw_pos)));
            }
        }
        _ => {
            for (i, ((dst, &raw_pos), &loc)) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .enumerate()
            {
                let pos = pos_rot.apply(raw_pos);
                let mut col = [0.0f32; 3];
                if act0_on {
                    col = add3(col, scale3(eval_act0(pos), w[0]));
                }
                if act1_on {
                    col = add3(col, scale3(eval_act1(i, pos), w[1]));
                }
                if act2_on {
                    col = add3(col, scale3(eval_act2(pos, loc), w[2]));
                }
                if act3_on {
                    col = add3(col, scale3(eval_act3(pos), w[3]));
                }
                if act4_on {
                    col = add3(col, scale3(eval_act4(pos), w[4]));
                }
                *dst = fin.finalize(col);
            }
        }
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
    let leader = fast_exp_neg(((dt - 0.05) * (1.0 / 0.032)).powi(2)) * 0.48;
    let main_hit = fast_exp_neg(((dt - 0.13) * (1.0 / 0.048)).powi(2)) * 1.25;
    let restrike = fast_exp_neg(((dt - 0.27) * (1.0 / 0.055)).powi(2)) * 0.92;
    let ozone = if dt > 0.13 {
        fast_exp_neg((dt - 0.13) * 2.4) * 0.42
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
    let meta = &TEMPEST_NOCTURNE_META;
    let d = meta.duration_s;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    prepare_out(out, n);

    let pos_rot = PosRot::new(params.angle);
    let fin = LedFinalizer::new(params.hue_shift, bright);
    let tau_phase_over_d = TAU * (phase / d);
    let single = single_active_act(&w);

    let act0_on = w[0] > 0.001;
    let act1_on = w[1] > 0.001;
    let act2_on = w[2] > 0.001;
    let act3_on = w[3] > 0.001;
    let act4_on = w[4] > 0.001;

    let (dusk_ox, dusk_oy) = if act0_on {
        periodic_offset(phase, d, 3, 1.25)
    } else {
        (0.0, 0.0)
    };
    const DUSK_STOPS: [[f32; 3]; 4] = [
        [0.10, 0.09, 0.28], // twilight indigo top
        [0.42, 0.22, 0.52], // dusky lavender
        [0.92, 0.36, 0.44], // rose horizon
        [1.00, 0.62, 0.24], // molten amber-apricot bottom
    ];

    const SQUALL_STOPS: [[f32; 3]; 4] = [
        [0.025, 0.032, 0.085],
        [0.08, 0.14, 0.28],
        [0.18, 0.22, 0.42],
        [0.24, 0.40, 0.54],
    ];
    let fan_count = geom.fan_rings.len().clamp(1, 32);
    let mut fan_murmur = [0.0f32; 32];
    let squall_ox = -phase * 0.22;
    let squall_oy = phase * 0.04;
    let hub_phase_base = phase * 0.58;
    if act1_on {
        for (fidx, slot) in fan_murmur.iter_mut().take(fan_count).enumerate() {
            let hub_phase = wrap01(hub_phase_base + fidx as f32 * 0.37);
            let m1 = (hub_phase - 0.18) * (1.0 / 0.065);
            let m2 = (hub_phase - 0.28) * (1.0 / 0.045);
            *slot = fast_exp_neg(m1 * m1) + fast_exp_neg(m2 * m2) * 0.65;
        }
    }

    #[derive(Clone, Copy, Default)]
    struct ActiveBolt {
        x_top: f32,
        drift: f32,
        seed: f32,
        seed_17: f32,
        bk_125: f32,
        gk_078: f32,
        gk_ambient: [f32; 3],
        fork_slope: f32,
        has_ripple: bool,
        imp_x: f32,
        wave_r: f32,
        rip_lo_sq: f32,
        rip_hi_sq: f32,
        rip_amp: f32,
    }
    let mut active_bolts = [ActiveBolt::default(); 7];
    let mut active_bolt_count = 0usize;
    if act2_on {
        for (bi, spec) in TEMPEST_BOLTS.iter().enumerate() {
            let dt = phase - spec.t_start;
            if (0.0..=2.6).contains(&dt) {
                let (bk, gk) = bolt_envelope(dt);
                let has_ripple = dt > 0.14;
                let (wave_r, rip_lo_sq, rip_hi_sq, rip_amp) = if has_ripple {
                    let wr = (dt - 0.14) * 0.68;
                    let lo = (wr - 0.10).max(0.0);
                    let hi = wr + 0.10;
                    let decay = fast_exp_neg((dt - 0.14) * 1.35) * 0.85;
                    (wr, lo * lo, hi * hi, decay)
                } else {
                    (0.0, 0.0, 0.0, 0.0)
                };
                active_bolts[active_bolt_count] = ActiveBolt {
                    x_top: spec.x_top,
                    drift: spec.drift,
                    seed: spec.seed,
                    seed_17: spec.seed * 1.7,
                    bk_125: bk * 1.25,
                    gk_078: gk * 0.78,
                    gk_ambient: scale3([0.22, 0.44, 0.85], gk * 0.18),
                    fork_slope: if bi.is_multiple_of(2) { 0.34 } else { -0.34 },
                    has_ripple,
                    imp_x: spec.x_top + spec.drift * 0.55,
                    wave_r,
                    rip_lo_sq,
                    rip_hi_sq,
                    rip_amp,
                };
                active_bolt_count += 1;
            }
        }
    }
    let storm_ox = -phase * 0.32;
    let storm_oy = phase * 0.06;

    let (beam_amp, drop_amp, cb_ox, cb_oy, cb_phase) = if act3_on {
        let u3 = act_progress(&meta.acts[3], phase);
        let parting = smoothstep(0.0, 0.9, u3);
        (
            (0.35 + 0.65 * parting) * 0.68,
            (1.0 - 0.65 * parting) * 0.65,
            -phase * 0.10,
            phase * 0.03,
            phase * 0.25,
        )
    } else {
        (0.0, 0.0, 0.0, 0.0, 0.0)
    };
    let drop_phase = phase * 0.62;

    let (dawn_ox, dawn_oy) = if act4_on {
        periodic_offset(phase, d, 2, 1.2)
    } else {
        (0.0, 0.0)
    };
    const DAWN_STOPS: [[f32; 3]; 4] = [
        [0.035, 0.042, 0.14], // starlit indigo zenith
        [0.14, 0.12, 0.34],   // twilight violet
        [0.58, 0.26, 0.48],   // rose-violet mid
        [0.98, 0.56, 0.32],   // glowing peach-amber horizon
    ];

    const INV_0065: f32 = 1.0 / 0.065;
    const INV_026: f32 = 1.0 / 0.26;
    const INV_0055: f32 = 1.0 / 0.055;
    const INV_062: f32 = 1.0 / 0.62;

    let lut24 = pow01_24_lut();
    let bolts_slice = &active_bolts[..active_bolt_count];

    let eval_act0 = |pos: [f32; 2]| -> [f32; 3] {
        let y = pos[1].clamp(0.0, 1.0);
        let dusk = palette_sample(&DUSK_STOPS, y);
        let cloud = fbm2(pos[0] * 2.4 + dusk_ox, pos[1] * 2.8 + dusk_oy);
        let warm_edge = smoothstep(0.46, 0.84, cloud) * (0.30 + 0.70 * y);
        add3(scale3(dusk, 0.78), scale3([1.00, 0.76, 0.40], warm_edge * 0.48))
    };

    let eval_act1 = |pos: [f32; 2], fidx: usize| -> [f32; 3] {
        let cloud = fbm2(pos[0] * 3.1 + squall_ox, pos[1] * 2.4 + squall_oy);
        let a = palette_sample(&SQUALL_STOPS, cloud);
        let murmur = if fidx < fan_count {
            fan_murmur[fidx]
        } else {
            let hub_phase = wrap01(hub_phase_base + fidx as f32 * 0.37);
            let m1 = (hub_phase - 0.18) * (1.0 / 0.065);
            let m2 = (hub_phase - 0.28) * (1.0 / 0.045);
            fast_exp_neg(m1 * m1) + fast_exp_neg(m2 * m2) * 0.65
        };
        add3(a, scale3([0.66, 0.64, 0.98], murmur * 0.42 * cloud))
    };

    let eval_act2 = |pos: [f32; 2]| -> [f32; 3] {
        let cloud = fbm2(pos[0] * 3.2 + storm_ox, pos[1] * 2.6 + storm_oy);
        let mut a = mix3([0.012, 0.018, 0.058], [0.06, 0.11, 0.24], cloud);
        let slant_x = pos[0] * 14.0 - pos[1] * 4.5;
        let lane = floor_i32(slant_x);
        let lane_u = slant_x - lane as f32;
        let lane_h = hash2(lane, 17);
        let drop_y = wrap01(pos[1] - phase * (0.95 + lane_h * 0.55) + lane_h * 3.0);
        let su = (1.0 - (lane_u - 0.5).abs() * 2.0).max(0.0);
        let streak = su * su * su * smoothstep(0.65, 0.98, drop_y);
        a = add3(a, scale3([0.46, 0.78, 0.98], streak * 0.42));
        for bolt in bolts_slice {
            let y = pos[1];
            let jag = fast_sin(y * 15.0 + bolt.seed) * 0.045
                + fast_cos(y * 31.0 - bolt.seed_17) * 0.022;
            let main_x = bolt.x_top + bolt.drift * y + jag;
            let d_main = (pos[0] - main_x).abs();
            let core = if d_main < 0.065 {
                pow01_lut(lut24, 1.0 - d_main * INV_0065)
            } else {
                0.0
            };
            let halo = if d_main < 0.26 {
                let h = 1.0 - d_main * INV_026;
                h * h
            } else {
                0.0
            };
            let fork_k = if y > 0.38 {
                let fork_x = main_x + (y - 0.38) * bolt.fork_slope;
                let d_fork = (pos[0] - fork_x).abs();
                if d_fork < 0.055 {
                    let f = 1.0 - d_fork * INV_0055;
                    f * f * 0.78
                } else {
                    0.0
                }
            } else {
                0.0
            };
            a = add3(a, scale3([0.96, 0.97, 1.00], (core + fork_k) * bolt.bk_125));
            a = add3(a, scale3([0.52, 0.62, 1.00], halo * bolt.gk_078));
            a = add3(a, bolt.gk_ambient);
            if bolt.has_ripple {
                let dx = pos[0] - bolt.imp_x;
                let dy = y - 0.55;
                let d2 = dx * dx + dy * dy;
                if d2 > bolt.rip_lo_sq && d2 < bolt.rip_hi_sq {
                    let r = d2.sqrt();
                    let u = (1.0 - (r - bolt.wave_r).abs() * 10.0).max(0.0);
                    if u > 0.0 {
                        a = add3(a, scale3([0.24, 0.64, 1.0], u * u * bolt.rip_amp));
                    }
                }
            }
        }
        a
    };

    let eval_act3 = |i: usize, pos: [f32; 2]| -> [f32; 3] {
        let cloud = fbm2(pos[0] * 2.4 + cb_ox, pos[1] * 2.4 + cb_oy);
        let s = fast_sin(pos[0] * 4.5 - cb_phase);
        let moon_beam =
            (1.0 - pos[1] * 0.75).clamp(0.0, 1.0) * (0.45 + 0.55 * s * s) * beam_amp;
        let mut a = mix3([0.025, 0.045, 0.12], [0.12, 0.36, 0.48], cloud * 0.82);
        a = add3(a, scale3([0.74, 0.88, 1.00], moon_beam));
        let dh = hash1(i, 0x7711_3399);
        if dh > 0.74 {
            let drop = wrap01(pos[1] - drop_phase + dh * 5.0);
            let glint = smoothstep(0.84, 0.99, drop) * drop_amp;
            a = add3(a, scale3([0.82, 0.94, 1.0], glint));
        }
        a
    };

    let eval_act4 = |i: usize, pos: [f32; 2]| -> [f32; 3] {
        let y = pos[1].clamp(0.0, 1.0);
        let horizon = palette_sample(&DAWN_STOPS, y);
        let drift = fbm2(pos[0] * 2.2 + dawn_ox, pos[1] * 2.2 + dawn_oy);
        let mut a = scale3(horizon, 0.72 + 0.22 * drift);
        if y < 0.62 {
            let sh = hash1(i, 0x99AA_BBCC);
            if sh > 0.66 {
                let k_cyc = 16 + ((sh * 30.0) as i32);
                let s = 0.5 + 0.5 * fast_sin(tau_phase_over_d * (k_cyc as f32) + sh * TAU);
                let s2 = s * s;
                let tw = s2 * s2;
                a = add3(a, scale3([0.92, 0.95, 1.0], tw * (1.0 - y * INV_062) * 0.85));
            }
        }
        a
    };

    match single {
        Some(0) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act0(pos_rot.apply(raw_pos)));
            }
        }
        Some(1) => {
            for ((dst, &raw_pos), &fidx) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.fan_index.iter())
            {
                *dst = fin.finalize(eval_act1(pos_rot.apply(raw_pos), fidx));
            }
        }
        Some(2) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act2(pos_rot.apply(raw_pos)));
            }
        }
        Some(3) => {
            for (i, (dst, &raw_pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                *dst = fin.finalize(eval_act3(i, pos_rot.apply(raw_pos)));
            }
        }
        Some(4) => {
            for (i, (dst, &raw_pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                *dst = fin.finalize(eval_act4(i, pos_rot.apply(raw_pos)));
            }
        }
        _ => {
            for (i, ((dst, &raw_pos), &fidx)) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.fan_index.iter())
                .enumerate()
            {
                let pos = pos_rot.apply(raw_pos);
                let mut col = [0.0f32; 3];
                if act0_on {
                    col = add3(col, scale3(eval_act0(pos), w[0]));
                }
                if act1_on {
                    col = add3(col, scale3(eval_act1(pos, fidx), w[1]));
                }
                if act2_on {
                    col = add3(col, scale3(eval_act2(pos), w[2]));
                }
                if act3_on {
                    col = add3(col, scale3(eval_act3(i, pos), w[3]));
                }
                if act4_on {
                    col = add3(col, scale3(eval_act4(i, pos), w[4]));
                }
                *dst = fin.finalize(col);
            }
        }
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
    let meta = &SOLAR_GENESIS_META;
    let d = meta.duration_s;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    prepare_out(out, n);

    let pos_rot = PosRot::new(params.angle);
    let fin = LedFinalizer::new(params.hue_shift, bright);
    let single = single_active_act(&w);

    let act0_on = w[0] > 0.001;
    let act1_on = w[1] > 0.001;
    let act2_on = w[2] > 0.001;
    let act3_on = w[3] > 0.001;
    let act4_on = w[4] > 0.001;

    let (emb_ox, emb_oy, la8, phase_over_d) = if act0_on {
        let (ox, oy) = periodic_offset(phase, d, 3, 1.35);
        (ox, oy, loop_angle(phase, d, 8), phase / d)
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };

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
    let fan_count = geom.fan_rings.len().clamp(1, 32);
    let mut act1_fan_heads = [0.0f32; 32];
    let mut act2_fan_heads = [0.0f32; 32];
    let p_045 = phase * 0.45;
    let p_036 = phase * 0.36;
    let p_046 = phase * 0.46;
    let p_018 = phase * 0.18;
    let p_014 = phase * 0.14;
    let p_022 = phase * 0.22;
    let p_14 = phase * 1.4;
    let p_21 = phase * 2.1;
    let p_072 = phase * 0.72;
    if act1_on {
        for (fidx, slot) in act1_fan_heads.iter_mut().take(fan_count).enumerate() {
            *slot = wrap01(p_046 + fidx as f32 * 0.27);
        }
    }
    if act2_on {
        for (fidx, slot) in act2_fan_heads.iter_mut().take(fan_count).enumerate() {
            *slot = wrap01(p_072 + fidx as f32 * 0.33);
        }
    }

    let (
        moon_x,
        moon_y,
        moon_r,
        sun_amp,
        outer_corona_amp,
        rim_amp,
        diamond_burst_amp,
        diamond_pos,
    ) = if act3_on {
        let u3 = act_progress(&meta.acts[3], phase);
        let eased_x = 0.08 + 0.84 * (0.55 * u3 + 0.45 * smootherstep(0.0, 1.0, u3));
        let u_mid = (1.0 - ((u3 - 0.50) * (1.0 / 0.26)).abs()).clamp(0.0, 1.0);
        let moon_x = eased_x + (0.50 - eased_x) * u_mid * u_mid * 0.55;
        let sin_u3 = fast_sin(u3 * PI);
        let moon_y = 0.48 - 0.06 * sin_u3;
        let moon_r = 0.24 + 0.05 * sin_u3;
        let d_arg = (u3 - 0.62) * (1.0 / 0.075);
        let diamond_burst = fast_exp_neg(d_arg * d_arg);
        let diamond_pos = [moon_x + moon_r * 0.94, moon_y - moon_r * 0.22];
        let totality = (1.0 - ((u3 - 0.50) * (1.0 / 0.34)).abs()).clamp(0.0, 1.0);
        (
            moon_x,
            moon_y,
            moon_r,
            0.28 + 0.58 * (1.0 - totality),
            0.72 * (0.4 + 0.6 * totality),
            0.32 * totality,
            if diamond_burst > 0.01 {
                diamond_burst * 1.45
            } else {
                0.0
            },
            diamond_pos,
        )
    } else {
        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, [0.0, 0.0])
    };
    let p_07 = phase * 0.7;
    let p_11 = phase * 1.1;
    let p_12 = phase * 1.2;

    let (forge_ox, forge_oy) = if act4_on {
        periodic_offset(phase, d, 2, 1.25)
    } else {
        (0.0, 0.0)
    };
    const BRONZE_STOPS: [[f32; 3]; 3] = [
        [0.34, 0.05, 0.06], // deep claret
        [0.78, 0.24, 0.12], // copper-rose
        [0.96, 0.56, 0.22], // liquid bronze
    ];

    const INV_028: f32 = 1.0 / 0.28;
    const INV_012: f32 = 1.0 / 0.12;
    const INV_022: f32 = 1.0 / 0.22;
    const INV_085: f32 = 1.0 / 0.85;
    const INV_011: f32 = 1.0 / 0.11;
    const INV_036: f32 = 1.0 / 0.36;
    const R2_DIA: f32 = 0.34 * 0.34;
    const INV_034: f32 = 1.0 / 0.34;

    let lut18 = pow01_18_lut();
    let lut22 = pow01_22_lut();

    let eval_act0 = |i: usize, pos: [f32; 2]| -> [f32; 3] {
        let vein = fbm2(pos[0] * 3.4 + emb_ox, pos[1] * 3.4 + emb_oy);
        let crack = smoothstep(0.46, 0.82, vein);
        let breath = 0.72 + 0.28 * fast_sin(la8 + pos[0] * 2.0);
        let mut a = [0.042, 0.007, 0.004];
        let magma = mix3([0.62, 0.08, 0.02], [1.00, 0.42, 0.06], crack);
        a = add3(a, scale3(magma, crack * breath * 0.88));
        let sh = hash1(i, 0xFACE_B00C);
        if sh > 0.66 {
            let cycles = 10 + ((sh * 12.0) as i32);
            let rise = wrap01(pos[1] + phase_over_d * cycles as f32 + sh);
            let u = 1.0 - (rise - 0.5).abs() * 2.0;
            let u2 = u * u;
            let spark = u2 * u2 * u2;
            a = add3(a, scale3([1.00, 0.78, 0.28], spark * 0.92));
        }
        a
    };

    let eval_act1 = |pos: [f32; 2], loc: f32, fidx: usize| -> [f32; 3] {
        let conv = fbm2(
            pos[0] * 3.2 + fast_sin(pos[1] * 4.0 - p_045) * 0.35,
            pos[1] * 3.0 + p_036,
        );
        let mut a = palette_sample(&FLAME_STOPS, (conv * 0.78 + (1.0 - pos[1]) * 0.26).clamp(0.0, 1.0));
        let head = if fidx < fan_count {
            act1_fan_heads[fidx]
        } else {
            wrap01(p_046 + fidx as f32 * 0.27)
        };
        let tu = (1.0 - ring_dist(loc, head) * INV_028).max(0.0);
        if tu > 0.0 {
            a = add3(a, scale3([1.00, 0.82, 0.34], tu * tu * 0.55));
        }
        a
    };

    let eval_act2 = |pos: [f32; 2], loc: f32, fidx: usize| -> [f32; 3] {
        let wx = fbm2(pos[0] * 4.2 + p_018, pos[1] * 4.2 - p_014);
        let w_off = (wx - 0.5) * 1.4;
        let gran = fbm2(pos[0] * 4.8 + w_off, pos[1] * 4.8 - p_022 + w_off);
        let mut a = palette_sample(&CORONA_STOPS, gran);
        let arch_y =
            0.52 - 0.26 * fast_sin(pos[0] * PI) + 0.08 * fast_sin(pos[0] * 6.0 - p_14);
        let d_arch = (pos[1] - arch_y).abs();
        if d_arch < 0.12 {
            let ak = 1.0 - d_arch * INV_012;
            let surge = 0.55 + 0.45 * fast_sin(pos[0] * 5.0 - p_21);
            a = add3(a, scale3([1.00, 0.90, 0.58], ak * ak * surge * 0.85));
        }
        let v_head = if fidx < fan_count {
            act2_fan_heads[fidx]
        } else {
            wrap01(p_072 + fidx as f32 * 0.33)
        };
        let vu = (1.0 - ring_dist(loc, v_head) * INV_022).max(0.0);
        if vu > 0.0 {
            a = add3(a, scale3([1.00, 0.96, 0.78], vu * vu * 0.62));
        }
        a
    };

    let eval_act3 = |pos: [f32; 2], loc: f32| -> [f32; 3] {
        let dx = pos[0] - moon_x;
        let dy = pos[1] - moon_y;
        let dist = (dx * dx + dy * dy).sqrt();
        let outer_sun = if dist < 0.85 {
            pow01_lut(lut18, 1.0 - dist * INV_085) * sun_amp
        } else {
            0.0
        };
        let mut a = mix3([0.014, 0.010, 0.028], [0.92, 0.44, 0.10], outer_sun);
        let umbra = 1.0 - smoothstep(moon_r * 0.82, moon_r * 1.02, dist);
        a = mix3(a, [0.006, 0.005, 0.014], umbra);
        let d_rim = (dist - moon_r).abs();
        if d_rim < 0.11 {
            let corona_band = pow01_lut(lut18, 1.0 - d_rim * INV_011);
            a = add3(a, scale3([1.00, 0.92, 0.72], corona_band * 1.12));
        }
        if dist > moon_r * 0.92 && dist < moon_r + 0.36 {
            let ang = fast_atan2(dy, dx);
            let st0 = 0.5 + 0.5 * fast_sin(ang * 6.0 + p_07);
            let streamer = st0 * st0 * (0.6 + 0.4 * fast_cos(ang * 11.0 - p_11));
            let fall = 1.0 - ((dist - moon_r) * INV_036).clamp(0.0, 1.0);
            let outer_corona =
                smoothstep(moon_r * 0.92, moon_r * 1.04, dist) * fall * fall * streamer;
            a = add3(a, scale3([0.62, 0.82, 1.00], outer_corona * outer_corona_amp));
        }
        if diamond_burst_amp > 0.0 {
            let ddx = pos[0] - diamond_pos[0];
            let ddy = pos[1] - diamond_pos[1];
            let d2 = ddx * ddx + ddy * ddy;
            if d2 < R2_DIA {
                let flare = pow01_lut(lut22, 1.0 - d2.sqrt() * INV_034) * diamond_burst_amp;
                a = add3(a, scale3([1.00, 0.97, 0.88], flare));
            }
        }
        if rim_amp > 0.0 {
            let rs = 0.5 + 0.5 * fast_sin(loc * (TAU * 2.0) + p_12);
            let rs2 = rs * rs;
            let rim_arc = rs2 * rs2 * (1.0 - umbra * 0.7);
            a = add3(a, scale3([0.96, 0.86, 0.66], rim_arc * rim_amp));
        }
        a
    };

    let eval_act4 = |pos: [f32; 2]| -> [f32; 3] {
        let vein = fbm2(pos[0] * 3.0 + forge_ox, pos[1] * 3.0 + forge_oy);
        let glow = smoothstep(0.30, 0.82, vein);
        let bronze = palette_sample(&BRONZE_STOPS, glow);
        add3([0.048, 0.010, 0.010], scale3(bronze, 0.72))
    };

    match single {
        Some(0) => {
            for (i, (dst, &raw_pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                *dst = fin.finalize(eval_act0(i, pos_rot.apply(raw_pos)));
            }
        }
        Some(1) => {
            for (((dst, &raw_pos), &loc), &fidx) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .zip(geom.fan_index.iter())
            {
                *dst = fin.finalize(eval_act1(pos_rot.apply(raw_pos), loc, fidx));
            }
        }
        Some(2) => {
            for (((dst, &raw_pos), &loc), &fidx) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .zip(geom.fan_index.iter())
            {
                *dst = fin.finalize(eval_act2(pos_rot.apply(raw_pos), loc, fidx));
            }
        }
        Some(3) => {
            for ((dst, &raw_pos), &loc) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
            {
                *dst = fin.finalize(eval_act3(pos_rot.apply(raw_pos), loc));
            }
        }
        Some(4) => {
            for (dst, &raw_pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = fin.finalize(eval_act4(pos_rot.apply(raw_pos)));
            }
        }
        _ => {
            for (i, (((dst, &raw_pos), &loc), &fidx)) in out
                .iter_mut()
                .zip(geom.norm_pos.iter())
                .zip(geom.local.iter())
                .zip(geom.fan_index.iter())
                .enumerate()
            {
                let pos = pos_rot.apply(raw_pos);
                let mut col = [0.0f32; 3];
                if act0_on {
                    col = add3(col, scale3(eval_act0(i, pos), w[0]));
                }
                if act1_on {
                    col = add3(col, scale3(eval_act1(pos, loc, fidx), w[1]));
                }
                if act2_on {
                    col = add3(col, scale3(eval_act2(pos, loc, fidx), w[2]));
                }
                if act3_on {
                    col = add3(col, scale3(eval_act3(pos, loc), w[3]));
                }
                if act4_on {
                    col = add3(col, scale3(eval_act4(pos), w[4]));
                }
                *dst = fin.finalize(col);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Portable runtime-dispatched AVX2+FMA 8-wide SIMD kernels (shared with effects.rs)
// ---------------------------------------------------------------------------

#[cfg(target_arch = "x86_64")]
pub(crate) mod avx2 {
    use super::*;
    use std::arch::x86_64::*;

    #[derive(Clone, Copy)]
    pub(crate) struct Rgb8 {
        pub r: __m256,
        pub g: __m256,
        pub b: __m256,
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_splat(c: [f32; 3]) -> Rgb8 {
        Rgb8 {
            r: _mm256_set1_ps(c[0]),
            g: _mm256_set1_ps(c[1]),
            b: _mm256_set1_ps(c[2]),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_zero() -> Rgb8 {
        let z = _mm256_setzero_ps();
        Rgb8 { r: z, g: z, b: z }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_add_scaled(acc: Rgb8, c: Rgb8, k: __m256) -> Rgb8 {
        Rgb8 {
            r: _mm256_fmadd_ps(c.r, k, acc.r),
            g: _mm256_fmadd_ps(c.g, k, acc.g),
            b: _mm256_fmadd_ps(c.b, k, acc.b),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_add_const_scaled(acc: Rgb8, c: [f32; 3], k: __m256) -> Rgb8 {
        Rgb8 {
            r: _mm256_fmadd_ps(_mm256_set1_ps(c[0]), k, acc.r),
            g: _mm256_fmadd_ps(_mm256_set1_ps(c[1]), k, acc.g),
            b: _mm256_fmadd_ps(_mm256_set1_ps(c[2]), k, acc.b),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_scale(c: Rgb8, k: __m256) -> Rgb8 {
        Rgb8 {
            r: _mm256_mul_ps(c.r, k),
            g: _mm256_mul_ps(c.g, k),
            b: _mm256_mul_ps(c.b, k),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_mix_const(a: [f32; 3], b: [f32; 3], t: __m256) -> Rgb8 {
        let f = clamp01_8(t);
        Rgb8 {
            r: _mm256_fmadd_ps(_mm256_set1_ps(b[0] - a[0]), f, _mm256_set1_ps(a[0])),
            g: _mm256_fmadd_ps(_mm256_set1_ps(b[1] - a[1]), f, _mm256_set1_ps(a[1])),
            b: _mm256_fmadd_ps(_mm256_set1_ps(b[2] - a[2]), f, _mm256_set1_ps(a[2])),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn rgb8_mix_to_const(a: Rgb8, b: [f32; 3], t: __m256) -> Rgb8 {
        let f = clamp01_8(t);
        Rgb8 {
            r: _mm256_fmadd_ps(_mm256_sub_ps(_mm256_set1_ps(b[0]), a.r), f, a.r),
            g: _mm256_fmadd_ps(_mm256_sub_ps(_mm256_set1_ps(b[1]), a.g), f, a.g),
            b: _mm256_fmadd_ps(_mm256_sub_ps(_mm256_set1_ps(b[2]), a.b), f, a.b),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn clamp01_8(x: __m256) -> __m256 {
        _mm256_min_ps(_mm256_max_ps(x, _mm256_setzero_ps()), _mm256_set1_ps(1.0))
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn abs8(x: __m256) -> __m256 {
        _mm256_andnot_ps(_mm256_set1_ps(-0.0), x)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn wrap01_8(x: __m256) -> __m256 {
        let f = _mm256_sub_ps(x, _mm256_floor_ps(x));
        let lt1 = _mm256_cmp_ps::<_CMP_LT_OQ>(f, _mm256_set1_ps(1.0));
        _mm256_and_ps(f, lt1)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn ring_dist8(a: __m256, b: __m256) -> __m256 {
        let d = abs8(_mm256_sub_ps(a, b));
        _mm256_min_ps(d, _mm256_sub_ps(_mm256_set1_ps(1.0), d))
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn smoothstep8(e0: f32, e1: f32, x: __m256) -> __m256 {
        let inv = 1.0 / (e1 - e0).max(1e-6);
        let u = clamp01_8(_mm256_mul_ps(_mm256_sub_ps(x, _mm256_set1_ps(e0)), _mm256_set1_ps(inv)));
        let u2 = _mm256_mul_ps(u, u);
        _mm256_mul_ps(u2, _mm256_fmadd_ps(_mm256_set1_ps(-2.0), u, _mm256_set1_ps(3.0)))
    }

    /// Loads 8 interleaved `[x, y]` pairs from `pos[..8]` into planar `(xs, ys)`.
    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn load_xy8(pos: &[[f32; 2]]) -> (__m256, __m256) {
        assert!(pos.len() >= 8);
        let ptr = pos.as_ptr() as *const f32;
        let a = unsafe { _mm256_loadu_ps(ptr) };
        let b = unsafe { _mm256_loadu_ps(ptr.add(8)) };
        let x_shuf = _mm256_shuffle_ps::<0x88>(a, b);
        let y_shuf = _mm256_shuffle_ps::<0xDD>(a, b);
        let xs = _mm256_castsi256_ps(_mm256_permute4x64_epi64::<0xD8>(_mm256_castps_si256(x_shuf)));
        let ys = _mm256_castsi256_ps(_mm256_permute4x64_epi64::<0xD8>(_mm256_castps_si256(y_shuf)));
        (xs, ys)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn apply_pos_rot8(rot: PosRot, xs: __m256, ys: __m256) -> (__m256, __m256) {
        let c = _mm256_set1_ps(rot.c);
        let s = _mm256_set1_ps(rot.s);
        let px = _mm256_fnmadd_ps(ys, s, _mm256_fmadd_ps(xs, c, _mm256_set1_ps(rot.tx)));
        let py = _mm256_fmadd_ps(ys, c, _mm256_fmadd_ps(xs, s, _mm256_set1_ps(rot.ty)));
        (px, py)
    }

    /// Stores 8 RGB triplets already scaled/clamped to `[0.0, 255.0]` into `out[..8]`
    /// via register-only AVX2/SSSE3 packing (24 bytes in 16B + 8B unaligned stores).
    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn store_rgb8_prescaled(
        out: &mut [[u8; 3]],
        r: __m256,
        g: __m256,
        b: __m256,
    ) {
        assert!(out.len() >= 8);
        let half = _mm256_set1_ps(0.5);
        let ri = _mm256_cvttps_epi32(_mm256_add_ps(r, half));
        let gi = _mm256_cvttps_epi32(_mm256_add_ps(g, half));
        let bi = _mm256_cvttps_epi32(_mm256_add_ps(b, half));
        let p_rg = _mm256_packus_epi32(ri, gi);
        let p_bb = _mm256_packus_epi32(bi, bi);
        let bytes = _mm256_packus_epi16(p_rg, p_bb);
        let lo = _mm256_castsi256_si128(bytes);
        let hi = _mm256_extracti128_si256::<1>(bytes);
        let shuf = _mm_setr_epi8(0, 4, 8, 1, 5, 9, 2, 6, 10, 3, 7, 11, -1, -1, -1, -1);
        let rgb03 = _mm_shuffle_epi8(lo, shuf);
        let rgb47 = _mm_shuffle_epi8(hi, shuf);
        let first16 = _mm_or_si128(rgb03, _mm_slli_si128::<12>(rgb47));
        let last8 = _mm_srli_si128::<4>(rgb47);
        let ptr = out.as_mut_ptr() as *mut u8;
        unsafe {
            _mm_storeu_si128(ptr as *mut __m128i, first16);
            std::ptr::write_unaligned(ptr.add(16) as *mut u64, _mm_cvtsi128_si64(last8) as u64);
        }
    }

    /// 8-wide branchless AVX2+FMA sine (`|err| < 5e-6`, matches scalar `fast_sin`).
    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn sin8(x: __m256) -> __m256 {
        let sign_mask = _mm256_set1_ps(-0.0);
        let half = _mm256_set1_ps(0.5);
        let turns = _mm256_mul_ps(x, _mm256_set1_ps(INV_TAU));
        let t = _mm256_sub_ps(turns, _mm256_floor_ps(_mm256_add_ps(turns, half)));
        let abs_t = _mm256_andnot_ps(sign_mask, t);
        let folded_abs = _mm256_min_ps(abs_t, _mm256_sub_ps(half, abs_t));
        let s = _mm256_or_ps(folded_abs, _mm256_and_ps(sign_mask, t));
        let z = _mm256_mul_ps(s, _mm256_set1_ps(TAU));
        let z2 = _mm256_mul_ps(z, z);
        let p = _mm256_fmadd_ps(z2, _mm256_set1_ps(2.601_903e-6), _mm256_set1_ps(-1.980_741_8e-4));
        let p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(8.333_026e-3));
        let p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(-0.166_666_57));
        let p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(1.0));
        _mm256_mul_ps(z, p)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn cos8(x: __m256) -> __m256 {
        sin8(_mm256_add_ps(x, _mm256_set1_ps(FRAC_PI_2)))
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn exp_neg8(x: __m256) -> __m256 {
        let zero = _mm256_setzero_ps();
        let cap = _mm256_set1_ps(87.0);
        let xc = _mm256_min_ps(_mm256_max_ps(x, zero), cap);
        let u = _mm256_mul_ps(xc, _mm256_set1_ps(std::f32::consts::LOG2_E));
        let nf = _mm256_floor_ps(u);
        let f = _mm256_sub_ps(u, nf);
        let ni = _mm256_cvttps_epi32(nf);
        let p = _mm256_fmadd_ps(f, _mm256_set1_ps(0.008_424_8), _mm256_set1_ps(-0.055_504_11));
        let p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(0.240_226_5));
        let p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(-std::f32::consts::LN_2));
        let p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(1.0));
        let bits = _mm256_slli_epi32::<23>(_mm256_sub_epi32(_mm256_set1_epi32(127), ni));
        let res = _mm256_mul_ps(p, _mm256_castsi256_ps(bits));
        let lt_cap = _mm256_cmp_ps::<_CMP_LT_OQ>(x, cap);
        _mm256_and_ps(res, lt_cap)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn atan2_8(y: __m256, x: __m256) -> __m256 {
        let zero = _mm256_setzero_ps();
        let sign_mask = _mm256_set1_ps(-0.0);
        let ax = _mm256_andnot_ps(sign_mask, x);
        let ay = _mm256_andnot_ps(sign_mask, y);
        let max_v = _mm256_max_ps(ax, ay);
        let min_v = _mm256_min_ps(ax, ay);
        let r = _mm256_div_ps(min_v, _mm256_max_ps(max_v, _mm256_set1_ps(1e-30)));
        let r2 = _mm256_mul_ps(r, r);
        let p = _mm256_fmadd_ps(r2, _mm256_set1_ps(0.020_835_1), _mm256_set1_ps(-0.085_133_0));
        let p = _mm256_fmadd_ps(p, r2, _mm256_set1_ps(0.180_141));
        let p = _mm256_fmadd_ps(p, r2, _mm256_set1_ps(-0.330_299_5));
        let p = _mm256_fmadd_ps(p, r2, _mm256_set1_ps(0.999_866));
        let mut a = _mm256_mul_ps(r, p);
        let swap = _mm256_cmp_ps::<_CMP_GT_OQ>(ay, ax);
        a = _mm256_blendv_ps(a, _mm256_sub_ps(_mm256_set1_ps(FRAC_PI_2), a), swap);
        let neg_x = _mm256_cmp_ps::<_CMP_LT_OQ>(x, zero);
        a = _mm256_blendv_ps(a, _mm256_sub_ps(_mm256_set1_ps(PI), a), neg_x);
        let nonzero = _mm256_cmp_ps::<_CMP_GT_OQ>(max_v, zero);
        a = _mm256_and_ps(a, nonzero);
        _mm256_or_ps(a, _mm256_and_ps(sign_mask, y))
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn pow01_lut8(lut: &[f32; 258], x: __m256) -> __m256 {
        let f = _mm256_mul_ps(clamp01_8(x), _mm256_set1_ps(256.0));
        let fi = _mm256_floor_ps(f);
        let idx = _mm256_cvttps_epi32(fi);
        let frac = _mm256_sub_ps(f, fi);
        let ptr = lut.as_ptr();
        let a = unsafe { _mm256_i32gather_ps::<4>(ptr, idx) };
        let b = unsafe { _mm256_i32gather_ps::<4>(ptr.add(1), idx) };
        _mm256_fmadd_ps(_mm256_sub_ps(b, a), frac, a)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn mix_hash8(v: __m256i) -> __m256 {
        let k = _mm256_set1_epi32(1_274_126_177_u32 as i32);
        let exp = _mm256_set1_epi32(0x3F80_0000_u32 as i32);
        let one = _mm256_set1_ps(1.0);
        let m = _mm256_mullo_epi32(_mm256_xor_si256(v, _mm256_srli_epi32::<13>(v)), k);
        let u = _mm256_xor_si256(m, _mm256_srli_epi32::<16>(m));
        let bits = _mm256_or_si256(exp, _mm256_srli_epi32::<9>(u));
        _mm256_sub_ps(_mm256_castsi256_ps(bits), one)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn hash1_8(base_idx: usize, salt: u32) -> __m256 {
        let ramp = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
        let idxs = _mm256_add_epi32(_mm256_set1_epi32(base_idx as i32), ramp);
        let k = _mm256_set1_epi32(0x045D_9F3B_u32 as i32);
        let mut x = _mm256_xor_si256(_mm256_mullo_epi32(idxs, k), _mm256_set1_epi32(salt as i32));
        x = _mm256_mullo_epi32(_mm256_xor_si256(_mm256_srli_epi32::<16>(x), x), k);
        let u = _mm256_xor_si256(_mm256_srli_epi32::<16>(x), x);
        let bits = _mm256_or_si256(
            _mm256_set1_epi32(0x3F80_0000_u32 as i32),
            _mm256_srli_epi32::<9>(u),
        );
        _mm256_sub_ps(_mm256_castsi256_ps(bits), _mm256_set1_ps(1.0))
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn noise2_8(x: __m256, y: __m256) -> __m256 {
        let fx_floor = _mm256_floor_ps(x);
        let fy_floor = _mm256_floor_ps(y);
        let ix = _mm256_cvttps_epi32(fx_floor);
        let iy = _mm256_cvttps_epi32(fy_floor);
        let fx = _mm256_sub_ps(x, fx_floor);
        let fy = _mm256_sub_ps(y, fy_floor);
        let three = _mm256_set1_ps(3.0);
        let neg_two = _mm256_set1_ps(-2.0);
        let ux = _mm256_mul_ps(_mm256_mul_ps(fx, fx), _mm256_fmadd_ps(neg_two, fx, three));
        let uy = _mm256_mul_ps(_mm256_mul_ps(fy, fy), _mm256_fmadd_ps(neg_two, fy, three));
        let kx = _mm256_set1_epi32(374_761_393_u32 as i32);
        let ky = _mm256_set1_epi32(668_265_263_u32 as i32);
        let x0 = _mm256_mullo_epi32(ix, kx);
        let x1 = _mm256_add_epi32(x0, kx);
        let y0 = _mm256_mullo_epi32(iy, ky);
        let y1 = _mm256_add_epi32(y0, ky);
        let a = mix_hash8(_mm256_xor_si256(x0, y0));
        let b = mix_hash8(_mm256_xor_si256(x1, y0));
        let c = mix_hash8(_mm256_xor_si256(x0, y1));
        let d = mix_hash8(_mm256_xor_si256(x1, y1));
        let ab = _mm256_fmadd_ps(_mm256_sub_ps(b, a), ux, a);
        let cd = _mm256_fmadd_ps(_mm256_sub_ps(d, c), ux, c);
        _mm256_fmadd_ps(_mm256_sub_ps(cd, ab), uy, ab)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    pub(crate) fn fbm2_8(x: __m256, y: __m256) -> __m256 {
        let n1 = noise2_8(x, y);
        let s2 = _mm256_set1_ps(2.03);
        let n2 = noise2_8(
            _mm256_fmadd_ps(x, s2, _mm256_set1_ps(17.3)),
            _mm256_fmadd_ps(y, s2, _mm256_set1_ps(-9.1)),
        );
        let s3 = _mm256_set1_ps(4.07);
        let n3 = noise2_8(
            _mm256_fmadd_ps(x, s3, _mm256_set1_ps(-5.4)),
            _mm256_fmadd_ps(y, s3, _mm256_set1_ps(23.8)),
        );
        _mm256_fmadd_ps(
            n3,
            _mm256_set1_ps(0.14),
            _mm256_fmadd_ps(n2, _mm256_set1_ps(0.30), _mm256_mul_ps(n1, _mm256_set1_ps(0.56))),
        )
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn palette_sample_3(stops: &[[f32; 3]; 3], u: __m256) -> Rgb8 {
        let x = _mm256_mul_ps(clamp01_8(u), _mm256_set1_ps(2.0));
        let ge1 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, _mm256_set1_ps(1.0));
        let f = _mm256_blendv_ps(x, _mm256_sub_ps(x, _mm256_set1_ps(1.0)), ge1);
        let lerp_ch = |ch: usize| {
            let a = _mm256_blendv_ps(_mm256_set1_ps(stops[0][ch]), _mm256_set1_ps(stops[1][ch]), ge1);
            let b = _mm256_blendv_ps(_mm256_set1_ps(stops[1][ch]), _mm256_set1_ps(stops[2][ch]), ge1);
            _mm256_fmadd_ps(_mm256_sub_ps(b, a), f, a)
        };
        Rgb8 {
            r: lerp_ch(0),
            g: lerp_ch(1),
            b: lerp_ch(2),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn palette_sample_4(stops: &[[f32; 3]; 4], u: __m256) -> Rgb8 {
        let x = _mm256_mul_ps(clamp01_8(u), _mm256_set1_ps(3.0));
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let ge1 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, one);
        let ge2 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, two);
        let f01 = _mm256_blendv_ps(x, _mm256_sub_ps(x, one), ge1);
        let f = _mm256_blendv_ps(f01, _mm256_sub_ps(x, two), ge2);
        let lerp_ch = |ch: usize| {
            let a01 = _mm256_blendv_ps(_mm256_set1_ps(stops[0][ch]), _mm256_set1_ps(stops[1][ch]), ge1);
            let a = _mm256_blendv_ps(a01, _mm256_set1_ps(stops[2][ch]), ge2);
            let b01 = _mm256_blendv_ps(_mm256_set1_ps(stops[1][ch]), _mm256_set1_ps(stops[2][ch]), ge1);
            let b = _mm256_blendv_ps(b01, _mm256_set1_ps(stops[3][ch]), ge2);
            _mm256_fmadd_ps(_mm256_sub_ps(b, a), f, a)
        };
        Rgb8 {
            r: lerp_ch(0),
            g: lerp_ch(1),
            b: lerp_ch(2),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn palette_sample_5(stops: &[[f32; 3]; 5], u: __m256) -> Rgb8 {
        let x = _mm256_mul_ps(clamp01_8(u), _mm256_set1_ps(4.0));
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let three = _mm256_set1_ps(3.0);
        let ge1 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, one);
        let ge2 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, two);
        let ge3 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, three);
        let f01 = _mm256_blendv_ps(x, _mm256_sub_ps(x, one), ge1);
        let f02 = _mm256_blendv_ps(f01, _mm256_sub_ps(x, two), ge2);
        let f = _mm256_blendv_ps(f02, _mm256_sub_ps(x, three), ge3);
        let lerp_ch = |ch: usize| {
            let a = _mm256_blendv_ps(_mm256_set1_ps(stops[0][ch]), _mm256_set1_ps(stops[1][ch]), ge1);
            let a = _mm256_blendv_ps(a, _mm256_set1_ps(stops[2][ch]), ge2);
            let a = _mm256_blendv_ps(a, _mm256_set1_ps(stops[3][ch]), ge3);
            let b = _mm256_blendv_ps(_mm256_set1_ps(stops[1][ch]), _mm256_set1_ps(stops[2][ch]), ge1);
            let b = _mm256_blendv_ps(b, _mm256_set1_ps(stops[3][ch]), ge2);
            let b = _mm256_blendv_ps(b, _mm256_set1_ps(stops[4][ch]), ge3);
            _mm256_fmadd_ps(_mm256_sub_ps(b, a), f, a)
        };
        Rgb8 {
            r: lerp_ch(0),
            g: lerp_ch(1),
            b: lerp_ch(2),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn finalize_store8(col: Rgb8, fin: LedFinalizer, out: &mut [[u8; 3]]) {
        let zero = _mm256_setzero_ps();
        let mut r = _mm256_max_ps(col.r, zero);
        let mut g = _mm256_max_ps(col.g, zero);
        let mut b = _mm256_max_ps(col.b, zero);
        let peak = _mm256_max_ps(_mm256_max_ps(r, g), b);
        let k85 = _mm256_set1_ps(0.85);
        let high_mask = _mm256_cmp_ps::<_CMP_GT_OQ>(peak, k85);
        if _mm256_movemask_ps(high_mask) != 0 {
            let bleed = _mm256_min_ps(
                _mm256_mul_ps(_mm256_max_ps(_mm256_sub_ps(peak, k85), zero), _mm256_set1_ps(0.24)),
                _mm256_set1_ps(0.45),
            );
            let one = _mm256_set1_ps(1.0);
            let k15 = _mm256_set1_ps(0.15);
            let k26 = _mm256_set1_ps(2.6);
            let comp = |v: __m256| {
                let boosted = _mm256_add_ps(v, bleed);
                let over_mask = _mm256_cmp_ps::<_CMP_GT_OQ>(boosted, k85);
                let over = _mm256_max_ps(_mm256_sub_ps(boosted, k85), zero);
                let rolled = _mm256_min_ps(
                    _mm256_fmadd_ps(k15, _mm256_sub_ps(one, exp_neg8(_mm256_mul_ps(over, k26))), k85),
                    one,
                );
                _mm256_blendv_ps(boosted, rolled, over_mask)
            };
            r = _mm256_blendv_ps(r, comp(r), high_mask);
            g = _mm256_blendv_ps(g, comp(g), high_mask);
            b = _mm256_blendv_ps(b, comp(b), high_mask);
        }

        let b255 = _mm256_set1_ps(fin.b255);
        let (or, og, ob) = match fin.rot {
            None => (
                _mm256_mul_ps(r, b255),
                _mm256_mul_ps(g, b255),
                _mm256_mul_ps(b, b255),
            ),
            Some((m00, m01, m02)) => {
                let v00 = _mm256_set1_ps(m00);
                let v01 = _mm256_set1_ps(m01);
                let v02 = _mm256_set1_ps(m02);
                let rr = _mm256_fmadd_ps(b, v02, _mm256_fmadd_ps(g, v01, _mm256_mul_ps(r, v00)));
                let gg = _mm256_fmadd_ps(b, v01, _mm256_fmadd_ps(g, v00, _mm256_mul_ps(r, v02)));
                let bb = _mm256_fmadd_ps(b, v00, _mm256_fmadd_ps(g, v02, _mm256_mul_ps(r, v01)));
                (
                    _mm256_min_ps(_mm256_max_ps(rr, zero), b255),
                    _mm256_min_ps(_mm256_max_ps(gg, zero), b255),
                    _mm256_min_ps(_mm256_max_ps(bb, zero), b255),
                )
            }
        };
        store_rgb8_prescaled(out, or, og, ob);
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn load_fan_table8(
        fan_indices: &[usize],
        table: &[f32; 32],
        fan_count: usize,
        fallback: impl Fn(usize) -> f32,
    ) -> __m256 {
        let mut arr = [0.0f32; 8];
        for k in 0..8 {
            let fidx = fan_indices[k];
            arr[k] = if fidx < fan_count {
                table[fidx]
            } else {
                fallback(fidx)
            };
        }
        unsafe { _mm256_loadu_ps(arr.as_ptr()) }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn load_fidx_f32_8(fan_indices: &[usize]) -> __m256 {
        let mut arr = [0.0f32; 8];
        for k in 0..8 {
            arr[k] = fan_indices[k] as f32;
        }
        unsafe { _mm256_loadu_ps(arr.as_ptr()) }
    }

    #[target_feature(enable = "avx2,fma")]
    pub(crate) fn render_journey_into_avx2(
        effect: EffectId,
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        bright: f32,
        out: &mut Vec<[u8; 3]>,
    ) -> bool {
        match effect {
            EffectId::CelestialOdyssey => {
                render_celestial_avx2(params, geom, t, bright, out);
                true
            }
            EffectId::AbyssalReef => {
                render_abyssal_avx2(params, geom, t, bright, out);
                true
            }
            EffectId::TempestNocturne => {
                render_tempest_avx2(params, geom, t, bright, out);
                true
            }
            EffectId::SolarGenesis => {
                render_solar_avx2(params, geom, t, bright, out);
                true
            }
            _ => false,
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_celestial_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        bright: f32,
        out: &mut Vec<[u8; 3]>,
    ) {
        let meta = &CELESTIAL_ODYSSEY_META;
        let d = meta.duration_s;
        let phase = t.rem_euclid(d as f64) as f32;
        let w = circular_act_weights(meta, phase, 12.0);
        let n = geom.len();
        prepare_out(out, n);

        let pos_rot = PosRot::new(params.angle);
        let fin = LedFinalizer::new(params.hue_shift, bright);
        let tau_phase_over_d = TAU * (phase / d);
        let single = single_active_act(&w);

        let act0_on = w[0] > 0.001;
        let act1_on = w[1] > 0.001;
        let act2_on = w[2] > 0.001;
        let act3_on = w[3] > 0.001;
        let act4_on = w[4] > 0.001;

        let (neb_ox, neb_oy) = if act0_on { periodic_offset(phase, d, 3, 1.35) } else { (0.0, 0.0) };

        let mut protostars = [([0.0f32; 2], [0.0f32; 3]); 3];
        let mut nursery_scale = 0.0f32;
        if act1_on {
            let u1 = act_progress(&meta.acts[1], phase);
            nursery_scale = 0.88 * (0.55 + 0.45 * smoothstep(0.0, 0.65, u1));
            let p0 = 0.55 + 0.45 * fast_sin(phase * 0.72 + 0.3).powi(2);
            let p1 = 0.50 + 0.50 * fast_sin(phase * 0.58 + 2.1).powi(2);
            let p2 = 0.48 + 0.52 * fast_sin(phase * 0.84 + 4.0).powi(2);
            protostars = [
                (
                    [0.28 + 0.16 * fast_sin(phase * 0.13 + 0.4), 0.34 + 0.18 * fast_cos(phase * 0.11 + 1.2)],
                    scale3([1.00, 0.80, 0.56], p0 * 0.92),
                ),
                (
                    [0.70 + 0.15 * fast_cos(phase * 0.15 + 2.5), 0.56 + 0.19 * fast_sin(phase * 0.09 + 0.8)],
                    scale3([0.98, 0.46, 0.82], p1 * 0.92),
                ),
                (
                    [0.48 + 0.20 * fast_sin(phase * 0.10 + 4.1), 0.68 + 0.14 * fast_cos(phase * 0.14 + 3.0)],
                    scale3([0.42, 0.88, 1.00], p2 * 0.92),
                ),
            ];
        }
        const NEB_STOPS: [[f32; 3]; 5] = [
            [0.03, 0.02, 0.10],
            [0.08, 0.24, 0.68],
            [0.64, 0.18, 0.78],
            [0.98, 0.44, 0.66],
            [1.00, 0.80, 0.52],
        ];
        let p_055 = phase * 0.055;
        let p_042 = phase * 0.042;
        let p_048 = phase * 0.048;
        let p_052 = phase * 0.052;
        let p_030 = phase * 0.03;
        let p_025 = phase * 0.025;

        let (vortex_spin_22, ring_phase, core_pull_amp) = if act2_on {
            let u2 = act_progress(&meta.acts[2], phase);
            let vortex_spin = phase * (0.65 + 0.75 * u2);
            let ring_rate = 0.28 + 0.62 * smoothstep(0.0, 1.0, u2);
            (vortex_spin * 2.2, phase * ring_rate, (0.45 + 0.55 * u2) * 0.90)
        } else {
            (0.0, 0.0, 0.0)
        };
        let fan_count = geom.fan_rings.len().clamp(1, 32);
        let mut act3_fan_heads = [0.0f32; 32];
        if act2_on {
            for (fidx, slot) in act3_fan_heads.iter_mut().take(fan_count).enumerate() {
                let dir = if fidx.is_multiple_of(2) { 1.0 } else { -1.0 };
                *slot = wrap01(ring_phase * dir + fidx as f32 * 0.31);
            }
        }

        let (inv_sing_r, sing_amp, w1_active, w2_active, w3_active, r_wave1, r_wave2, r_wave3_82, env1, env2, env3) =
            if act3_on {
                let u3 = act_progress(&meta.acts[3], phase);
                let collapse = smoothstep(0.0, 0.18, u3) * (1.0 - smoothstep(0.18, 0.27, u3));
                let w1_u = ((u3 - 0.17) * 2.0).clamp(0.0, 1.0);
                let w2_u = ((u3 - 0.34) / 0.48).clamp(0.0, 1.0);
                let w3_u = ((u3 - 0.50) * 2.0).clamp(0.0, 1.0);
                let core_flash = (1.0 - smoothstep(0.16, 0.38, u3)) * smoothstep(0.10, 0.20, u3);
                let sing_r = (0.26 - 0.14 * collapse).max(0.06);
                let w1_act = w1_u > 0.001 && w1_u < 0.999;
                let w2_act = w2_u > 0.001 && w2_u < 0.999;
                let w3_act = w3_u > 0.001;
                let e1 = if w1_act { (1.0 - w1_u).powf(0.65) } else { 0.0 };
                let e2 = if w2_act { (1.0 - w2_u).powf(0.7) } else { 0.0 };
                let e3 = if w3_act {
                    smoothstep(0.0, 0.22, w3_u) * (1.0 - 0.35 * w3_u)
                } else {
                    0.0
                };
                (
                    1.0 / sing_r,
                    (collapse + core_flash * 1.4) * 1.35,
                    w1_act,
                    w2_act,
                    w3_act,
                    w1_u * 1.05,
                    w2_u * 1.08,
                    w3_u * (1.12 * 0.82),
                    e1,
                    e2,
                    e3,
                )
            } else {
                (0.0, 0.0, false, false, false, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
            };
        const WAVE3_STOPS: [[f32; 3]; 4] = [
            [0.18, 0.92, 0.76],
            [0.26, 0.68, 1.00],
            [0.88, 0.48, 0.86],
            [1.00, 0.78, 0.60],
        ];
        let p_05 = phase * 0.05;
        let p_04 = phase * 0.04;
        let p_16 = phase * 1.6;
        let p_14 = phase * 1.4;
        let (veil_ox, veil_oy) = if act4_on { periodic_offset(phase, d, 2, 1.25) } else { (0.0, 0.0) };

        const INV_034: f32 = 1.0 / 0.34;
        const R2_034: f32 = 0.34 * 0.34;
        const INV_030: f32 = 1.0 / 0.30;
        const INV_024: f32 = 1.0 / 0.24;
        const INV_016: f32 = 1.0 / 0.16;
        const INV_028: f32 = 1.0 / 0.28;

        let lut22 = pow01_22_lut();
        let lut24 = pow01_24_lut();
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        let half = _mm256_set1_ps(0.5);

        let eval_act0_8 = |base: usize, px: __m256, py: __m256| -> Rgb8 {
            let mut a = rgb8_splat([0.014, 0.014, 0.052]);
            let nx = _mm256_fmadd_ps(py, _mm256_set1_ps(0.8), _mm256_fmadd_ps(px, _mm256_set1_ps(2.6), _mm256_set1_ps(neb_ox)));
            let ny = _mm256_fmadd_ps(py, _mm256_set1_ps(2.4), _mm256_set1_ps(neb_oy));
            let wisp = smoothstep8(0.42, 0.82, fbm2_8(nx, ny));
            let wisp_t = smoothstep8(0.45, 0.85, _mm256_fmadd_ps(px, _mm256_set1_ps(0.6), _mm256_mul_ps(py, _mm256_set1_ps(0.4))));
            let wisp_col = rgb8_mix_const([0.16, 0.08, 0.42], [0.58, 0.18, 0.66], wisp_t);
            a = rgb8_add_scaled(a, wisp_col, _mm256_mul_ps(wisp, _mm256_set1_ps(0.62)));

            let sh = hash1_8(base, 0x1357_9BDF);
            let star_m = _mm256_cmp_ps::<_CMP_GT_OQ>(sh, _mm256_set1_ps(0.58));
            if _mm256_movemask_ps(star_m) != 0 {
                let k_cyc = _mm256_add_ps(_mm256_set1_ps(18.0), _mm256_floor_ps(_mm256_mul_ps(sh, _mm256_set1_ps(37.0))));
                let ang = _mm256_fmadd_ps(k_cyc, _mm256_set1_ps(tau_phase_over_d), _mm256_mul_ps(sh, _mm256_set1_ps(TAU)));
                let s = _mm256_fmadd_ps(half, sin8(ang), half);
                let s2 = _mm256_mul_ps(s, s);
                let tw = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(s2, s2), _mm256_set1_ps(0.95)), star_m);
                let m86 = _mm256_cmp_ps::<_CMP_GT_OQ>(sh, _mm256_set1_ps(0.86));
                let m72 = _mm256_cmp_ps::<_CMP_GT_OQ>(sh, _mm256_set1_ps(0.72));
                let sr = _mm256_blendv_ps(_mm256_blendv_ps(_mm256_set1_ps(0.95), _mm256_set1_ps(0.72), m72), one, m86);
                let sg = _mm256_blendv_ps(_mm256_blendv_ps(_mm256_set1_ps(0.94), _mm256_set1_ps(0.90), m72), _mm256_set1_ps(0.90), m86);
                let sb = _mm256_blendv_ps(one, _mm256_set1_ps(0.72), m86);
                a = rgb8_add_scaled(a, Rgb8 { r: sr, g: sg, b: sb }, tw);
            }
            a
        };

        let eval_act1_8 = |px: __m256, py: __m256| -> Rgb8 {
            let k24 = _mm256_set1_ps(2.4);
            let wx = fbm2_8(_mm256_fmadd_ps(px, k24, _mm256_set1_ps(p_055)), _mm256_fmadd_ps(py, k24, _mm256_set1_ps(-p_042)));
            let wy = fbm2_8(_mm256_fmadd_ps(px, k24, _mm256_set1_ps(7.1 - p_048)), _mm256_fmadd_ps(py, k24, _mm256_set1_ps(3.4 + p_052)));
            let k31 = _mm256_set1_ps(3.1);
            let k16 = _mm256_set1_ps(1.6);
            let cx = _mm256_fmadd_ps(_mm256_sub_ps(wx, half), k16, _mm256_fmadd_ps(px, k31, _mm256_set1_ps(p_030)));
            let cy = _mm256_fmadd_ps(_mm256_sub_ps(wy, half), k16, _mm256_fmadd_ps(py, k31, _mm256_set1_ps(-p_025)));
            let cloud = fbm2_8(cx, cy);
            let mut a = rgb8_scale(palette_sample_5(&NEB_STOPS, cloud), _mm256_set1_ps(nursery_scale));
            let r2_lim = _mm256_set1_ps(R2_034);
            let inv_r = _mm256_set1_ps(INV_034);
            for &(pcenter, pcol_scaled) in &protostars {
                let dx = _mm256_sub_ps(px, _mm256_set1_ps(pcenter[0]));
                let dy = _mm256_sub_ps(py, _mm256_set1_ps(pcenter[1]));
                let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                let m = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, r2_lim);
                if _mm256_movemask_ps(m) != 0 {
                    let u = _mm256_fnmadd_ps(_mm256_sqrt_ps(d2), inv_r, one);
                    let halo = _mm256_and_ps(pow01_lut8(lut24, u), m);
                    a = rgb8_add_const_scaled(a, pcol_scaled, halo);
                }
            }
            a
        };

        let eval_act2_8 = |r: __m256, theta: __m256, loc: __m256, fidxs: &[usize]| -> Rgb8 {
            let spiral = _mm256_fmadd_ps(
                half,
                sin8(_mm256_fmadd_ps(theta, _mm256_set1_ps(2.0), _mm256_fmadd_ps(r, _mm256_set1_ps(11.5), _mm256_set1_ps(vortex_spin_22)))),
                half,
            );
            let arm = _mm256_mul_ps(
                pow01_lut8(lut22, spiral),
                _mm256_fmadd_ps(smoothstep8(0.05, 0.58, r), _mm256_set1_ps(0.72), _mm256_set1_ps(0.28)),
            );
            let cp = _mm256_max_ps(_mm256_fnmadd_ps(r, _mm256_set1_ps(INV_030), one), zero);
            let core_pull = _mm256_mul_ps(_mm256_mul_ps(cp, cp), _mm256_set1_ps(core_pull_amp));
            let mut a = rgb8_splat([0.02, 0.015, 0.08]);
            let arm_col = rgb8_mix_const([0.36, 0.14, 0.88], [0.16, 0.86, 1.0], smoothstep8(0.15, 0.65, r));
            a = rgb8_add_scaled(a, arm_col, _mm256_mul_ps(arm, _mm256_set1_ps(0.82)));
            a = rgb8_add_const_scaled(a, [1.0, 0.82, 0.50], core_pull);

            let heads = load_fan_table8(fidxs, &act3_fan_heads, fan_count, |fi| {
                let dir = if fi.is_multiple_of(2) { 1.0 } else { -1.0 };
                wrap01(ring_phase * dir + fi as f32 * 0.31)
            });
            let d_ring = ring_dist8(loc, heads);
            let m = _mm256_cmp_ps::<_CMP_LT_OQ>(d_ring, _mm256_set1_ps(0.24));
            if _mm256_movemask_ps(m) != 0 {
                let arc = _mm256_and_ps(pow01_lut8(lut22, _mm256_fnmadd_ps(d_ring, _mm256_set1_ps(INV_024), one)), m);
                let arc_col = rgb8_mix_const([0.28, 0.92, 1.0], [1.0, 0.88, 0.64], arc);
                a = rgb8_add_scaled(a, arc_col, _mm256_mul_ps(arc, _mm256_set1_ps(0.78)));
            }
            a
        };

        let eval_act3_8 = |px: __m256, py: __m256, r: __m256, theta: __m256, loc: __m256, fidxs: &[usize]| -> Rgb8 {
            let mut a = rgb8_splat([0.018, 0.012, 0.048]);
            let s0 = _mm256_max_ps(_mm256_fnmadd_ps(r, _mm256_set1_ps(inv_sing_r), one), zero);
            a = rgb8_add_const_scaled(a, [1.0, 0.95, 0.82], _mm256_mul_ps(_mm256_mul_ps(s0, s0), _mm256_set1_ps(sing_amp)));

            if w1_active {
                let behind = _mm256_sub_ps(_mm256_set1_ps(r_wave1), r);
                let m = _mm256_and_ps(
                    _mm256_cmp_ps::<_CMP_GT_OQ>(behind, _mm256_set1_ps(-0.10)),
                    _mm256_cmp_ps::<_CMP_LT_OQ>(behind, _mm256_set1_ps(0.34)),
                );
                if _mm256_movemask_ps(m) != 0 {
                    let c0 = _mm256_max_ps(_mm256_fnmadd_ps(abs8(behind), _mm256_set1_ps(10.0), one), zero);
                    let crest = _mm256_and_ps(_mm256_mul_ps(c0, c0), m);
                    let ge0 = _mm256_cmp_ps::<_CMP_GE_OQ>(behind, zero);
                    let u = _mm256_max_ps(_mm256_fnmadd_ps(behind, _mm256_set1_ps(INV_034), one), zero);
                    let wake = _mm256_and_ps(_mm256_mul_ps(u, _mm256_sqrt_ps(u)), _mm256_and_ps(ge0, m));
                    let wake_col = rgb8_mix_const([0.98, 0.28, 0.58], [0.22, 0.92, 1.0], wake);
                    a = rgb8_add_scaled(a, wake_col, _mm256_mul_ps(wake, _mm256_set1_ps(0.95 * env1)));
                    a = rgb8_add_const_scaled(a, [1.0, 0.96, 0.84], _mm256_mul_ps(crest, _mm256_set1_ps(1.25 * env1)));
                }
            }
            if w2_active {
                let b0 = _mm256_max_ps(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(r, _mm256_set1_ps(r_wave2))), _mm256_set1_ps(INV_016), one), zero);
                let m = _mm256_cmp_ps::<_CMP_GT_OQ>(b0, zero);
                if _mm256_movemask_ps(m) != 0 {
                    let band = _mm256_mul_ps(b0, b0);
                    let ray = _mm256_fmadd_ps(_mm256_set1_ps(0.35), sin8(_mm256_fmadd_ps(theta, _mm256_set1_ps(7.0), _mm256_set1_ps(p_16))), _mm256_set1_ps(0.65));
                    let shell_col = rgb8_mix_const([0.52, 0.22, 1.0], [0.18, 0.96, 0.86], ray);
                    a = rgb8_add_scaled(a, shell_col, _mm256_mul_ps(band, _mm256_set1_ps(0.92 * env2)));
                    let fidx_f = load_fidx_f32_8(fidxs);
                    let gp = wrap01_8(_mm256_fmadd_ps(fidx_f, _mm256_set1_ps(0.4), _mm256_fmadd_ps(loc, _mm256_set1_ps(3.0), _mm256_set1_ps(-p_14))));
                    let g = _mm256_fnmadd_ps(abs8(_mm256_sub_ps(gp, half)), _mm256_set1_ps(2.0), one);
                    let g2 = _mm256_mul_ps(g, g);
                    let glint = _mm256_mul_ps(_mm256_mul_ps(_mm256_mul_ps(g2, g2), g), _mm256_mul_ps(band, _mm256_set1_ps(0.85 * env2)));
                    a = rgb8_add_const_scaled(a, [0.96, 0.92, 1.0], glint);
                }
            }
            if w3_active {
                let ring = _mm256_max_ps(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(r, _mm256_set1_ps(r_wave3_82))), _mm256_set1_ps(INV_028), one), zero);
                let m = _mm256_cmp_ps::<_CMP_GT_OQ>(ring, zero);
                if _mm256_movemask_ps(m) != 0 {
                    let k34 = _mm256_set1_ps(3.4);
                    let tex = fbm2_8(_mm256_fmadd_ps(px, k34, _mm256_set1_ps(p_05)), _mm256_fmadd_ps(py, k34, _mm256_set1_ps(-p_04)));
                    let neb_col = palette_sample_4(&WAVE3_STOPS, tex);
                    let amp = _mm256_mul_ps(ring, _mm256_mul_ps(_mm256_fmadd_ps(tex, _mm256_set1_ps(0.55), _mm256_set1_ps(0.45)), _mm256_set1_ps(0.85 * env3)));
                    a = rgb8_add_scaled(a, neb_col, amp);
                }
            }
            a
        };

        let eval_act4_8 = |base: usize, px: __m256, py: __m256| -> Rgb8 {
            let mut a = rgb8_splat([0.016, 0.020, 0.062]);
            let vx = _mm256_fnmadd_ps(py, half, _mm256_fmadd_ps(px, _mm256_set1_ps(2.5), _mm256_set1_ps(veil_ox)));
            let vy = _mm256_fmadd_ps(py, _mm256_set1_ps(2.5), _mm256_set1_ps(veil_oy));
            let curtain = smoothstep8(0.32, 0.82, fbm2_8(vx, vy));
            let veil_col = rgb8_mix_const([0.14, 0.78, 0.76], [0.46, 0.24, 0.82], smoothstep8(0.15, 0.85, py));
            a = rgb8_add_scaled(a, veil_col, _mm256_mul_ps(curtain, _mm256_set1_ps(0.68)));
            let sh = hash1_8(base, 0x1357_9BDF);
            let star_m = _mm256_cmp_ps::<_CMP_GT_OQ>(sh, _mm256_set1_ps(0.58));
            if _mm256_movemask_ps(star_m) != 0 {
                let k_cyc = _mm256_add_ps(_mm256_set1_ps(18.0), _mm256_floor_ps(_mm256_mul_ps(sh, _mm256_set1_ps(37.0))));
                let ang = _mm256_fmadd_ps(k_cyc, _mm256_set1_ps(tau_phase_over_d), _mm256_mul_ps(sh, _mm256_set1_ps(TAU)));
                let s = _mm256_fmadd_ps(half, sin8(ang), half);
                let s2 = _mm256_mul_ps(s, s);
                let tw = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(s2, s2), _mm256_set1_ps(0.88)), star_m);
                a = rgb8_add_const_scaled(a, [0.92, 0.97, 1.0], tw);
            }
            a
        };

        let chunks = (n / 8) * 8;
        let mut i = 0;
        match single {
            Some(0) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act0_8(i, px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(1) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act1_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(2) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let dx = _mm256_sub_ps(px, half);
                    let dy = _mm256_sub_ps(py, half);
                    let r = _mm256_sqrt_ps(_mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx)));
                    let th = atan2_8(dy, dx);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    finalize_store8(eval_act2_8(r, th, loc, &geom.fan_index[i..i + 8]), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(3) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let dx = _mm256_sub_ps(px, half);
                    let dy = _mm256_sub_ps(py, half);
                    let r = _mm256_sqrt_ps(_mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx)));
                    let th = if w2_active { atan2_8(dy, dx) } else { zero };
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    finalize_store8(eval_act3_8(px, py, r, th, loc, &geom.fan_index[i..i + 8]), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(4) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act4_8(i, px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            _ => {
                let w0 = _mm256_set1_ps(w[0]);
                let w1 = _mm256_set1_ps(w[1]);
                let w2 = _mm256_set1_ps(w[2]);
                let w3 = _mm256_set1_ps(w[3]);
                let w4 = _mm256_set1_ps(w[4]);
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let mut col = rgb8_zero();
                    if act0_on {
                        col = rgb8_add_scaled(col, eval_act0_8(i, px, py), w0);
                    }
                    if act1_on {
                        col = rgb8_add_scaled(col, eval_act1_8(px, py), w1);
                    }
                    if act2_on || act3_on {
                        let dx = _mm256_sub_ps(px, half);
                        let dy = _mm256_sub_ps(py, half);
                        let r = _mm256_sqrt_ps(_mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx)));
                        let th = if act2_on || w2_active { atan2_8(dy, dx) } else { zero };
                        let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                        if act2_on {
                            col = rgb8_add_scaled(col, eval_act2_8(r, th, loc, &geom.fan_index[i..i + 8]), w2);
                        }
                        if act3_on {
                            col = rgb8_add_scaled(col, eval_act3_8(px, py, r, th, loc, &geom.fan_index[i..i + 8]), w3);
                        }
                    }
                    if act4_on {
                        col = rgb8_add_scaled(col, eval_act4_8(i, px, py), w4);
                    }
                    finalize_store8(col, fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
        }

        // Scalar tail (0..7 LEDs)
        for (offset, dst) in out[chunks..n].iter_mut().enumerate() {
            let idx = chunks + offset;
            let pos = pos_rot.apply(geom.norm_pos[idx]);
            let loc = geom.local[idx];
            let fidx = geom.fan_index[idx];
            let mut col = [0.0f32; 3];
            if act0_on {
                let mut a = [0.014, 0.014, 0.052];
                let neb = fbm2(pos[0] * 2.6 + pos[1] * 0.8 + neb_ox, pos[1] * 2.4 + neb_oy);
                let wisp = smoothstep(0.42, 0.82, neb);
                let wisp_col = mix3([0.16, 0.08, 0.42], [0.58, 0.18, 0.66], smoothstep(0.45, 0.85, pos[0] * 0.6 + pos[1] * 0.4));
                a = add3(a, scale3(wisp_col, wisp * 0.62));
                let sh = hash1(idx, 0x1357_9BDF);
                if sh > 0.58 {
                    let k_cyc = 18 + ((sh * 37.0) as i32);
                    let s = 0.5 + 0.5 * fast_sin(tau_phase_over_d * (k_cyc as f32) + sh * TAU);
                    let s2 = s * s;
                    let star_tint = if sh > 0.86 { [1.0, 0.90, 0.72] } else if sh > 0.72 { [0.72, 0.90, 1.0] } else { [0.95, 0.94, 1.0] };
                    a = add3(a, scale3(star_tint, s2 * s2 * 0.95));
                }
                col = add3(col, scale3(a, w[0]));
            }
            if act1_on {
                let wx = fbm2(pos[0] * 2.4 + p_055, pos[1] * 2.4 - p_042);
                let wy = fbm2(pos[0] * 2.4 - p_048 + 7.1, pos[1] * 2.4 + p_052 + 3.4);
                let cloud = fbm2(pos[0] * 3.1 + (wx - 0.5) * 1.6 + p_030, pos[1] * 3.1 + (wy - 0.5) * 1.6 - p_025);
                let mut a = scale3(palette_sample(&NEB_STOPS, cloud), nursery_scale);
                for &(pcenter, pcol_scaled) in &protostars {
                    let dx = pos[0] - pcenter[0];
                    let dy = pos[1] - pcenter[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 < R2_034 {
                        a = add3(a, scale3(pcol_scaled, pow01_lut(lut24, 1.0 - d2.sqrt() * INV_034)));
                    }
                }
                col = add3(col, scale3(a, w[1]));
            }
            if act2_on || act3_on {
                let dx = pos[0] - 0.5;
                let dy = pos[1] - 0.5;
                let r = (dx * dx + dy * dy).sqrt();
                let th = if act2_on || w2_active { fast_atan2(dy, dx) } else { 0.0 };
                if act2_on {
                    let spiral = 0.5 + 0.5 * fast_sin(th * 2.0 + r * 11.5 + vortex_spin_22);
                    let arm = pow01_lut(lut22, spiral) * (0.28 + 0.72 * smoothstep(0.05, 0.58, r));
                    let cp = (1.0 - r * INV_030).max(0.0);
                    let mut a = [0.02, 0.015, 0.08];
                    a = add3(a, scale3(mix3([0.36, 0.14, 0.88], [0.16, 0.86, 1.0], smoothstep(0.15, 0.65, r)), arm * 0.82));
                    a = add3(a, scale3([1.0, 0.82, 0.50], cp * cp * core_pull_amp));
                    let head = if fidx < fan_count { act3_fan_heads[fidx] } else { let dir = if fidx.is_multiple_of(2) { 1.0 } else { -1.0 }; wrap01(ring_phase * dir + fidx as f32 * 0.31) };
                    let d_ring = ring_dist(loc, head);
                    if d_ring < 0.24 {
                        let arc = pow01_lut(lut22, 1.0 - d_ring * INV_024);
                        a = add3(a, scale3(mix3([0.28, 0.92, 1.0], [1.0, 0.88, 0.64], arc), arc * 0.78));
                    }
                    col = add3(col, scale3(a, w[2]));
                }
                if act3_on {
                    let mut a = [0.018, 0.012, 0.048];
                    let s0 = (1.0 - r * inv_sing_r).max(0.0);
                    if s0 > 0.0 {
                        a = add3(a, scale3([1.0, 0.95, 0.82], s0 * s0 * sing_amp));
                    }
                    if w1_active {
                        let behind = r_wave1 - r;
                        if behind > -0.10 && behind < 0.34 {
                            let c0 = (1.0 - behind.abs() * 10.0).max(0.0);
                            let wake = if behind >= 0.0 { let u = (1.0 - behind * INV_034).max(0.0); u * u.sqrt() } else { 0.0 };
                            a = add3(a, scale3(mix3([0.98, 0.28, 0.58], [0.22, 0.92, 1.0], wake), wake * 0.95 * env1));
                            a = add3(a, scale3([1.0, 0.96, 0.84], c0 * c0 * 1.25 * env1));
                        }
                    }
                    if w2_active {
                        let b0 = (1.0 - (r - r_wave2).abs() * INV_016).max(0.0);
                        if b0 > 0.0 {
                            let band = b0 * b0;
                            let ray = 0.65 + 0.35 * fast_sin(th * 7.0 + p_16);
                            a = add3(a, scale3(mix3([0.52, 0.22, 1.0], [0.18, 0.96, 0.86], ray), band * 0.92 * env2));
                            let gp = wrap01(loc * 3.0 - p_14 + fidx as f32 * 0.4);
                            let g = 1.0 - (gp - 0.5).abs() * 2.0;
                            let g2 = g * g;
                            a = add3(a, scale3([0.96, 0.92, 1.0], g2 * g2 * g * band * env2 * 0.85));
                        }
                    }
                    if w3_active {
                        let ring = (1.0 - (r - r_wave3_82).abs() * INV_028).max(0.0);
                        if ring > 0.0 {
                            let tex = fbm2(pos[0] * 3.4 + p_05, pos[1] * 3.4 - p_04);
                            a = add3(a, scale3(palette_sample(&WAVE3_STOPS, tex), ring * (0.45 + 0.55 * tex) * 0.85 * env3));
                        }
                    }
                    col = add3(col, scale3(a, w[3]));
                }
            }
            if act4_on {
                let mut a = [0.016, 0.020, 0.062];
                let veil = fbm2(pos[0] * 2.5 - pos[1] * 0.5 + veil_ox, pos[1] * 2.5 + veil_oy);
                a = add3(a, scale3(mix3([0.14, 0.78, 0.76], [0.46, 0.24, 0.82], smoothstep(0.15, 0.85, pos[1])), smoothstep(0.32, 0.82, veil) * 0.68));
                let sh = hash1(idx, 0x1357_9BDF);
                if sh > 0.58 {
                    let k_cyc = 18 + ((sh * 37.0) as i32);
                    let s = 0.5 + 0.5 * fast_sin(tau_phase_over_d * (k_cyc as f32) + sh * TAU);
                    let s2 = s * s;
                    a = add3(a, scale3([0.92, 0.97, 1.0], s2 * s2 * 0.88));
                }
                col = add3(col, scale3(a, w[4]));
            }
            *dst = fin.finalize(col);
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_abyssal_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        bright: f32,
        out: &mut Vec<[u8; 3]>,
    ) {
        let meta = &ABYSSAL_REEF_META;
        let d = meta.duration_s;
        let phase = t.rem_euclid(d as f64) as f32;
        let w = circular_act_weights(meta, phase, 12.0);
        let n = geom.len();
        prepare_out(out, n);

        let pos_rot = PosRot::new(params.angle);
        let fin = LedFinalizer::new(params.hue_shift, bright);
        let single = single_active_act(&w);

        let act0_on = w[0] > 0.001;
        let act1_on = w[1] > 0.001;
        let act2_on = w[2] > 0.001;
        let act3_on = w[3] > 0.001;
        let act4_on = w[4] > 0.001;

        let (la14, la11, la9, la17, la5) = if act0_on {
            (
                loop_angle(phase, d, 14),
                loop_angle(phase, d, 11),
                loop_angle(phase, d, 9),
                loop_angle(phase, d, 17),
                loop_angle(phase, d, 5),
            )
        } else {
            (0.0, 0.0, 0.0, 0.0, 0.0)
        };
        let (surf_y, top_amp, cur_ox, cur_oy) = if act1_on {
            let u1 = act_progress(&meta.acts[1], phase);
            (0.55 - 0.52 * smoothstep(0.0, 0.85, u1), (1.0 - 0.72 * u1) * 0.62, -phase * 0.12, phase * 0.03)
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };

        #[derive(Clone, Copy, Default)]
        struct JellyPre {
            pos: [f32; 2],
            outer_r_sq: f32,
            inv_outer_r: f32,
            rim_r: f32,
            sway_base: f32,
            bell_col: [f32; 3],
            tent_col: [f32; 3],
        }
        let mut jellies = [JellyPre::default(); 4];
        if act2_on {
            let raw = [
                ([0.26 + 0.22 * fast_sin(phase * 0.16 + 0.3), 0.38 + 0.24 * fast_cos(phase * 0.11 + 1.1)], 0.5 + 0.5 * fast_sin(phase * 1.15 + 0.2), [0.14, 0.96, 0.92], [0.44, 0.34, 1.00]),
                ([0.68 + 0.20 * fast_cos(phase * 0.14 + 2.2), 0.52 + 0.22 * fast_sin(phase * 0.13 + 0.7)], 0.5 + 0.5 * fast_sin(phase * 0.95 + 1.9), [0.32, 0.88, 1.00], [0.86, 0.34, 0.92]),
                ([0.48 + 0.28 * fast_sin(phase * 0.12 + 4.1), 0.64 + 0.20 * fast_cos(phase * 0.15 + 2.8)], 0.5 + 0.5 * fast_sin(phase * 1.32 + 3.5), [0.24, 1.00, 0.76], [0.18, 0.58, 1.00]),
                ([0.78 + 0.16 * fast_sin(phase * 0.18 + 5.0), 0.28 + 0.18 * fast_cos(phase * 0.12 + 4.2)], 0.5 + 0.5 * fast_sin(phase * 1.08 + 5.1), [0.54, 0.76, 1.00], [0.96, 0.42, 0.78]),
            ];
            for (dst, (pos, pulse, bell_col, tent_col)) in jellies.iter_mut().zip(raw) {
                let bell_r = 0.16 + 0.06 * pulse;
                let outer_r = bell_r * 1.4;
                let pulse_gain = 0.45 + 0.55 * pulse;
                *dst = JellyPre {
                    pos,
                    outer_r_sq: outer_r * outer_r,
                    inv_outer_r: 1.0 / outer_r,
                    rim_r: bell_r * 0.55,
                    sway_base: -phase * 2.6 + pos[0] * 10.0,
                    bell_col: scale3(bell_col, pulse_gain),
                    tent_col: scale3(tent_col, pulse_gain * 0.78),
                };
            }
        }
        let cilia_phase = phase * 4.5;

        let mut ripples = [([0.0f32; 2], 0.0f32, 0.0f32, 0.0f32, 0.0f32); 3];
        if act3_on {
            let raw = [
                ([0.28, 0.62], wrap01(phase * 0.22)),
                ([0.74, 0.42], wrap01(phase * 0.22 + 0.36)),
                ([0.50, 0.78], wrap01(phase * 0.22 + 0.71)),
            ];
            for (dst, (rc, rp)) in ripples.iter_mut().zip(raw) {
                let rad = rp * 0.88;
                let lo = (rad - 0.11).max(0.0);
                let hi = rad + 0.11;
                *dst = (rc, rad, 1.0 - rp, lo * lo, hi * hi);
            }
        }
        const TIDE_STOPS: [[f32; 3]; 4] = [
            [0.01, 0.05, 0.16],
            [0.06, 0.42, 0.88],
            [0.10, 0.94, 0.84],
            [0.54, 1.00, 0.86],
        ];
        let tide_ox = -phase * 0.22;
        let tide_oy = phase * 0.07;
        let tide_phase = phase * 1.15;

        let (swirl_ox, swirl_oy) = if act4_on { periodic_offset(phase, d, 3, 1.3) } else { (0.0, 0.0) };
        let mut bubbles = [[0.0f32; 2]; 5];
        if act4_on {
            let phase_over_d = phase / d;
            for (b, slot) in bubbles.iter_mut().enumerate() {
                let bf = b as f32;
                *slot = [
                    0.14 + bf * 0.18 + 0.04 * fast_sin(loop_angle(phase, d, 6 + b as i32) + bf),
                    1.0 - wrap01(phase_over_d * (10.0 + bf * 2.0) + bf * 0.23),
                ];
            }
        }

        const INV_045: f32 = 1.0 / 0.45;
        const INV_0075: f32 = 1.0 / 0.075;
        const INV_009: f32 = 1.0 / 0.09;
        const INV_034: f32 = 1.0 / 0.34;
        const INV_011: f32 = 1.0 / 0.11;
        const R2_BUB: f32 = 0.15 * 0.15;
        const INV_015: f32 = 1.0 / 0.15;

        let lut19 = pow01_19_lut();
        let lut24 = pow01_24_lut();
        let lut28 = pow01_28_lut();
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        let half = _mm256_set1_ps(0.5);

        let eval_act0_8 = |px: __m256, py: __m256| -> Rgb8 {
            let depth = clamp01_8(py);
            let mut a = rgb8_mix_const([0.06, 0.52, 0.68], [0.02, 0.14, 0.34], depth);
            let c1 = sin8(_mm256_fmadd_ps(py, _mm256_set1_ps(6.0), _mm256_fmadd_ps(px, _mm256_set1_ps(11.0), _mm256_set1_ps(la14))));
            let c2 = cos8(_mm256_fnmadd_ps(py, _mm256_set1_ps(9.5), _mm256_fmadd_ps(px, _mm256_set1_ps(8.5), _mm256_set1_ps(-la11))));
            let c3 = sin8(_mm256_fmadd_ps(py, _mm256_set1_ps(12.5), _mm256_fmadd_ps(px, _mm256_set1_ps(6.0), _mm256_set1_ps(la9))));
            let c4 = cos8(_mm256_fnmadd_ps(py, _mm256_set1_ps(4.5), _mm256_fmadd_ps(px, _mm256_set1_ps(13.0), _mm256_set1_ps(la17))));
            let sum = _mm256_add_ps(_mm256_add_ps(c1, c2), _mm256_add_ps(c3, c4));
            let caustic = pow01_lut8(lut28, _mm256_fmadd_ps(sum, _mm256_set1_ps(0.125), half));
            let surface_k = _mm256_min_ps(_mm256_max_ps(_mm256_fnmadd_ps(depth, _mm256_set1_ps(0.72), one), _mm256_set1_ps(0.18)), one);
            let beam_x = _mm256_fnmadd_ps(py, _mm256_set1_ps(0.28), px);
            let b0 = _mm256_fmadd_ps(half, sin8(_mm256_fmadd_ps(beam_x, _mm256_set1_ps(9.0), _mm256_set1_ps(la5))), half);
            let b2 = _mm256_mul_ps(b0, b0);
            let beam = _mm256_mul_ps(_mm256_mul_ps(b2, b2), _mm256_fnmadd_ps(depth, _mm256_set1_ps(0.65), one));
            a = rgb8_add_const_scaled(a, [0.36, 0.98, 0.94], _mm256_mul_ps(_mm256_mul_ps(caustic, surface_k), _mm256_set1_ps(0.95)));
            rgb8_add_const_scaled(a, [1.00, 0.94, 0.72], _mm256_mul_ps(beam, _mm256_set1_ps(0.48)))
        };

        let eval_act1_8 = |base: usize, px: __m256, py: __m256| -> Rgb8 {
            let tg = _mm256_max_ps(_mm256_fnmadd_ps(_mm256_max_ps(_mm256_sub_ps(py, _mm256_set1_ps(surf_y)), zero), _mm256_set1_ps(INV_045), one), zero);
            let top_glow = _mm256_mul_ps(_mm256_mul_ps(tg, tg), _mm256_set1_ps(top_amp));
            let current = fbm2_8(_mm256_fmadd_ps(px, _mm256_set1_ps(2.8), _mm256_set1_ps(cur_ox)), _mm256_fmadd_ps(py, _mm256_set1_ps(3.8), _mm256_set1_ps(cur_oy)));
            let mut a = rgb8_mix_const([0.015, 0.045, 0.16], [0.05, 0.34, 0.74], _mm256_mul_ps(current, _mm256_set1_ps(0.78)));
            a = rgb8_add_const_scaled(a, [0.24, 0.82, 0.96], top_glow);
            let ph = hash1_8(base, 0x2468_ACE1);
            let pm = _mm256_cmp_ps::<_CMP_GT_OQ>(ph, _mm256_set1_ps(0.55));
            if _mm256_movemask_ps(pm) != 0 {
                let rise = wrap01_8(_mm256_add_ps(_mm256_fmadd_ps(_mm256_fmadd_ps(ph, _mm256_set1_ps(0.12), _mm256_set1_ps(0.14)), _mm256_set1_ps(phase), py), ph));
                let m = _mm256_fnmadd_ps(abs8(_mm256_sub_ps(rise, half)), _mm256_set1_ps(2.0), one);
                let m2 = _mm256_mul_ps(m, m);
                let m4 = _mm256_mul_ps(m2, m2);
                let mote = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(m4, m4), _mm256_mul_ps(smoothstep8(0.55, 0.95, ph), _mm256_set1_ps(0.85))), pm);
                a = rgb8_add_const_scaled(a, [0.62, 0.98, 0.92], mote);
            }
            a
        };

        let eval_act2_8 = |px: __m256, py: __m256, loc: __m256| -> Rgb8 {
            let mut a = rgb8_splat([0.008, 0.022, 0.070]);
            let mut near_jelly = zero;
            for j in &jellies {
                let dx = _mm256_sub_ps(px, _mm256_set1_ps(j.pos[0]));
                let dy = _mm256_sub_ps(py, _mm256_set1_ps(j.pos[1]));
                let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                let bm = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, _mm256_set1_ps(j.outer_r_sq));
                if _mm256_movemask_ps(bm) != 0 {
                    let dist = _mm256_sqrt_ps(d2);
                    let umbrella = _mm256_and_ps(pow01_lut8(lut19, _mm256_fnmadd_ps(dist, _mm256_set1_ps(j.inv_outer_r), one)), bm);
                    let r0 = _mm256_max_ps(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(dist, _mm256_set1_ps(j.rim_r))), _mm256_set1_ps(INV_0075), one), zero);
                    let glow = _mm256_and_ps(_mm256_fmadd_ps(_mm256_mul_ps(r0, r0), _mm256_set1_ps(0.65), _mm256_mul_ps(umbrella, _mm256_set1_ps(0.70))), bm);
                    a = rgb8_add_const_scaled(a, j.bell_col, glow);
                    near_jelly = _mm256_max_ps(near_jelly, umbrella);
                }
                let tm = _mm256_and_ps(
                    _mm256_and_ps(_mm256_cmp_ps::<_CMP_GT_OQ>(dy, zero), _mm256_cmp_ps::<_CMP_LT_OQ>(dy, _mm256_set1_ps(0.34))),
                    _mm256_cmp_ps::<_CMP_LT_OQ>(abs8(dx), _mm256_set1_ps(0.125)),
                );
                if _mm256_movemask_ps(tm) != 0 {
                    let sway = _mm256_mul_ps(sin8(_mm256_fmadd_ps(dy, _mm256_set1_ps(16.0), _mm256_set1_ps(j.sway_base))), _mm256_set1_ps(0.035));
                    let tx = abs8(_mm256_sub_ps(dx, sway));
                    let m2 = _mm256_and_ps(tm, _mm256_cmp_ps::<_CMP_LT_OQ>(tx, _mm256_set1_ps(0.09)));
                    let u = _mm256_fnmadd_ps(tx, _mm256_set1_ps(INV_009), one);
                    let tk = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(u, u), _mm256_fnmadd_ps(dy, _mm256_set1_ps(INV_034), one)), m2);
                    a = rgb8_add_const_scaled(a, j.tent_col, tk);
                }
            }
            let cm = _mm256_cmp_ps::<_CMP_GT_OQ>(near_jelly, _mm256_set1_ps(0.08));
            if _mm256_movemask_ps(cm) != 0 {
                let c = _mm256_fmadd_ps(half, sin8(_mm256_fmadd_ps(loc, _mm256_set1_ps(TAU * 4.0), _mm256_set1_ps(-cilia_phase))), half);
                let cilia = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(_mm256_mul_ps(c, c), c), _mm256_mul_ps(near_jelly, _mm256_set1_ps(0.65))), cm);
                a = rgb8_add_const_scaled(a, [0.55, 1.0, 0.94], cilia);
            }
            a
        };

        let eval_act3_8 = |px: __m256, py: __m256| -> Rgb8 {
            let tide_wave = fbm2_8(_mm256_fmadd_ps(px, _mm256_set1_ps(3.0), _mm256_set1_ps(tide_ox)), _mm256_fmadd_ps(py, _mm256_set1_ps(2.6), _mm256_set1_ps(tide_oy)));
            let cr = _mm256_fmadd_ps(half, sin8(_mm256_fmadd_ps(tide_wave, _mm256_set1_ps(3.2), _mm256_fmadd_ps(px, _mm256_set1_ps(6.5), _mm256_set1_ps(-tide_phase)))), half);
            let crest = _mm256_mul_ps(cr, cr);
            let mut a = palette_sample_4(&TIDE_STOPS, _mm256_fmadd_ps(crest, _mm256_set1_ps(0.75), _mm256_mul_ps(tide_wave, _mm256_set1_ps(0.25))));
            for &(rc, rad, fade, lo_sq, hi_sq) in &ripples {
                let dx = _mm256_sub_ps(px, _mm256_set1_ps(rc[0]));
                let dy = _mm256_sub_ps(py, _mm256_set1_ps(rc[1]));
                let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                let m = _mm256_and_ps(_mm256_cmp_ps::<_CMP_GT_OQ>(d2, _mm256_set1_ps(lo_sq)), _mm256_cmp_ps::<_CMP_LT_OQ>(d2, _mm256_set1_ps(hi_sq)));
                if _mm256_movemask_ps(m) != 0 {
                    let u = _mm256_max_ps(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(_mm256_sqrt_ps(d2), _mm256_set1_ps(rad))), _mm256_set1_ps(INV_011), one), zero);
                    let ring = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(u, u), _mm256_set1_ps(fade)), m);
                    let rcol = rgb8_mix_const([0.48, 0.24, 1.0], [0.24, 1.0, 0.90], ring);
                    a = rgb8_add_scaled(a, rcol, _mm256_mul_ps(ring, _mm256_set1_ps(0.95)));
                }
            }
            a
        };

        let eval_act4_8 = |px: __m256, py: __m256| -> Rgb8 {
            let depth = clamp01_8(py);
            let k28 = _mm256_set1_ps(2.8);
            let up_swirl = fbm2_8(_mm256_fmadd_ps(px, k28, _mm256_set1_ps(swirl_ox)), _mm256_fmadd_ps(py, k28, _mm256_set1_ps(swirl_oy)));
            let mut a = rgb8_mix_const([0.05, 0.42, 0.64], [0.02, 0.12, 0.30], depth);
            a = rgb8_add_const_scaled(a, [0.16, 0.76, 0.86], _mm256_mul_ps(_mm256_mul_ps(up_swirl, _mm256_fnmadd_ps(depth, _mm256_set1_ps(0.55), one)), _mm256_set1_ps(0.58)));
            let r2_bub = _mm256_set1_ps(R2_BUB);
            let inv_b = _mm256_set1_ps(INV_015);
            for &[bx, by] in &bubbles {
                let dx = _mm256_sub_ps(px, _mm256_set1_ps(bx));
                let dy = _mm256_sub_ps(py, _mm256_set1_ps(by));
                let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                let m = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, r2_bub);
                if _mm256_movemask_ps(m) != 0 {
                    let bub = _mm256_and_ps(pow01_lut8(lut24, _mm256_fnmadd_ps(_mm256_sqrt_ps(d2), inv_b, one)), m);
                    a = rgb8_add_const_scaled(a, [0.74, 0.98, 1.0], _mm256_mul_ps(bub, _mm256_set1_ps(0.75)));
                }
            }
            a
        };

        let chunks = (n / 8) * 8;
        let mut i = 0;
        match single {
            Some(0) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act0_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(1) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act1_8(i, px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(2) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    finalize_store8(eval_act2_8(px, py, loc), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(3) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act3_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(4) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act4_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            _ => {
                let w0 = _mm256_set1_ps(w[0]);
                let w1 = _mm256_set1_ps(w[1]);
                let w2 = _mm256_set1_ps(w[2]);
                let w3 = _mm256_set1_ps(w[3]);
                let w4 = _mm256_set1_ps(w[4]);
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let mut col = rgb8_zero();
                    if act0_on { col = rgb8_add_scaled(col, eval_act0_8(px, py), w0); }
                    if act1_on { col = rgb8_add_scaled(col, eval_act1_8(i, px, py), w1); }
                    if act2_on {
                        let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                        col = rgb8_add_scaled(col, eval_act2_8(px, py, loc), w2);
                    }
                    if act3_on { col = rgb8_add_scaled(col, eval_act3_8(px, py), w3); }
                    if act4_on { col = rgb8_add_scaled(col, eval_act4_8(px, py), w4); }
                    finalize_store8(col, fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
        }

        // Scalar tail (0..7 LEDs)
        for (offset, dst) in out[chunks..n].iter_mut().enumerate() {
            let idx = chunks + offset;
            let pos = pos_rot.apply(geom.norm_pos[idx]);
            let loc = geom.local[idx];
            let mut col = [0.0f32; 3];
            if act0_on {
                let depth = pos[1].clamp(0.0, 1.0);
                let c1 = fast_sin(pos[0] * 11.0 + pos[1] * 6.0 + la14);
                let c2 = fast_cos(pos[0] * 8.5 - pos[1] * 9.5 - la11);
                let c3 = fast_sin(pos[0] * 6.0 + pos[1] * 12.5 + la9);
                let c4 = fast_cos(pos[0] * 13.0 - pos[1] * 4.5 + la17);
                let caustic = pow01_lut(lut28, (c1 + c2 + c3 + c4) * 0.125 + 0.5);
                let surface_k = (1.0 - depth * 0.72).clamp(0.18, 1.0);
                let b0 = 0.5 + 0.5 * fast_sin((pos[0] - pos[1] * 0.28) * 9.0 + la5);
                let b2 = b0 * b0;
                let mut a = mix3([0.06, 0.52, 0.68], [0.02, 0.14, 0.34], depth);
                a = add3(a, scale3([0.36, 0.98, 0.94], caustic * surface_k * 0.95));
                a = add3(a, scale3([1.00, 0.94, 0.72], b2 * b2 * (1.0 - depth * 0.65) * 0.48));
                col = add3(col, scale3(a, w[0]));
            }
            if act1_on {
                let tg = (1.0 - (pos[1] - surf_y).max(0.0) * INV_045).max(0.0);
                let current = fbm2(pos[0] * 2.8 + cur_ox, pos[1] * 3.8 + cur_oy);
                let mut a = mix3([0.015, 0.045, 0.16], [0.05, 0.34, 0.74], current * 0.78);
                a = add3(a, scale3([0.24, 0.82, 0.96], tg * tg * top_amp));
                let ph = hash1(idx, 0x2468_ACE1);
                if ph > 0.55 {
                    let rise = wrap01(pos[1] + phase * (0.14 + ph * 0.12) + ph);
                    let m = 1.0 - (rise - 0.5).abs() * 2.0;
                    let m2 = m * m;
                    let m4 = m2 * m2;
                    a = add3(a, scale3([0.62, 0.98, 0.92], m4 * m4 * smoothstep(0.55, 0.95, ph) * 0.85));
                }
                col = add3(col, scale3(a, w[1]));
            }
            if act2_on {
                let mut a = [0.008, 0.022, 0.070];
                let mut near_jelly = 0.0f32;
                for j in &jellies {
                    let dx = pos[0] - j.pos[0];
                    let dy = pos[1] - j.pos[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 < j.outer_r_sq {
                        let dist = d2.sqrt();
                        let umbrella = pow01_lut(lut19, 1.0 - dist * j.inv_outer_r);
                        let r0 = (1.0 - (dist - j.rim_r).abs() * INV_0075).max(0.0);
                        a = add3(a, scale3(j.bell_col, umbrella * 0.70 + r0 * r0 * 0.65));
                        near_jelly = near_jelly.max(umbrella);
                    }
                    if dy > 0.0 && dy < 0.34 && dx.abs() < 0.125 {
                        let tx = (dx - fast_sin(dy * 16.0 + j.sway_base) * 0.035).abs();
                        if tx < 0.09 {
                            let u = 1.0 - tx * INV_009;
                            a = add3(a, scale3(j.tent_col, u * u * (1.0 - dy * INV_034)));
                        }
                    }
                }
                if near_jelly > 0.08 {
                    let c = 0.5 + 0.5 * fast_sin(loc * (TAU * 4.0) - cilia_phase);
                    a = add3(a, scale3([0.55, 1.0, 0.94], c * c * c * near_jelly * 0.65));
                }
                col = add3(col, scale3(a, w[2]));
            }
            if act3_on {
                let tide_wave = fbm2(pos[0] * 3.0 + tide_ox, pos[1] * 2.6 + tide_oy);
                let cr = 0.5 + 0.5 * fast_sin(pos[0] * 6.5 - tide_phase + tide_wave * 3.2);
                let mut a = palette_sample(&TIDE_STOPS, cr * cr * 0.75 + tide_wave * 0.25);
                for &(rc, rad, fade, lo_sq, hi_sq) in &ripples {
                    let dx = pos[0] - rc[0];
                    let dy = pos[1] - rc[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 > lo_sq && d2 < hi_sq {
                        let u = (1.0 - (d2.sqrt() - rad).abs() * INV_011).max(0.0);
                        if u > 0.0 {
                            let ring = u * u * fade;
                            a = add3(a, scale3(mix3([0.48, 0.24, 1.0], [0.24, 1.0, 0.90], ring), ring * 0.95));
                        }
                    }
                }
                col = add3(col, scale3(a, w[3]));
            }
            if act4_on {
                let depth = pos[1].clamp(0.0, 1.0);
                let up_swirl = fbm2(pos[0] * 2.8 + swirl_ox, pos[1] * 2.8 + swirl_oy);
                let mut a = mix3([0.05, 0.42, 0.64], [0.02, 0.12, 0.30], depth);
                a = add3(a, scale3([0.16, 0.76, 0.86], up_swirl * (1.0 - depth * 0.55) * 0.58));
                for &[bx, by] in &bubbles {
                    let dx = pos[0] - bx;
                    let dy = pos[1] - by;
                    let d2 = dx * dx + dy * dy;
                    if d2 < R2_BUB {
                        a = add3(a, scale3([0.74, 0.98, 1.0], pow01_lut(lut24, 1.0 - d2.sqrt() * INV_015) * 0.75));
                    }
                }
                col = add3(col, scale3(a, w[4]));
            }
            *dst = fin.finalize(col);
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_tempest_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        bright: f32,
        out: &mut Vec<[u8; 3]>,
    ) {
        let meta = &TEMPEST_NOCTURNE_META;
        let d = meta.duration_s;
        let phase = t.rem_euclid(d as f64) as f32;
        let w = circular_act_weights(meta, phase, 12.0);
        let n = geom.len();
        prepare_out(out, n);

        let pos_rot = PosRot::new(params.angle);
        let fin = LedFinalizer::new(params.hue_shift, bright);
        let tau_phase_over_d = TAU * (phase / d);
        let single = single_active_act(&w);

        let act0_on = w[0] > 0.001;
        let act1_on = w[1] > 0.001;
        let act2_on = w[2] > 0.001;
        let act3_on = w[3] > 0.001;
        let act4_on = w[4] > 0.001;

        let (dusk_ox, dusk_oy) = if act0_on { periodic_offset(phase, d, 3, 1.25) } else { (0.0, 0.0) };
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
        let fan_count = geom.fan_rings.len().clamp(1, 32);
        let mut fan_murmur = [0.0f32; 32];
        let squall_ox = -phase * 0.22;
        let squall_oy = phase * 0.04;
        let hub_phase_base = phase * 0.58;
        if act1_on {
            for (fidx, slot) in fan_murmur.iter_mut().take(fan_count).enumerate() {
                let hub_phase = wrap01(hub_phase_base + fidx as f32 * 0.37);
                let m1 = (hub_phase - 0.18) * (1.0 / 0.065);
                let m2 = (hub_phase - 0.28) * (1.0 / 0.045);
                *slot = fast_exp_neg(m1 * m1) + fast_exp_neg(m2 * m2) * 0.65;
            }
        }

        #[derive(Clone, Copy, Default)]
        struct ActiveBolt {
            x_top: f32,
            drift: f32,
            seed: f32,
            seed_17: f32,
            bk_125: f32,
            gk_078: f32,
            gk_ambient: [f32; 3],
            fork_slope: f32,
            has_ripple: bool,
            imp_x: f32,
            wave_r: f32,
            rip_lo_sq: f32,
            rip_hi_sq: f32,
            rip_amp: f32,
        }
        let mut active_bolts = [ActiveBolt::default(); 7];
        let mut active_bolt_count = 0usize;
        if act2_on {
            for (bi, spec) in TEMPEST_BOLTS.iter().enumerate() {
                let dt = phase - spec.t_start;
                if (0.0..=2.6).contains(&dt) {
                    let (bk, gk) = bolt_envelope(dt);
                    let has_ripple = dt > 0.14;
                    let (wave_r, rip_lo_sq, rip_hi_sq, rip_amp) = if has_ripple {
                        let wr = (dt - 0.14) * 0.68;
                        let lo = (wr - 0.10).max(0.0);
                        let hi = wr + 0.10;
                        (wr, lo * lo, hi * hi, fast_exp_neg((dt - 0.14) * 1.35) * 0.85)
                    } else {
                        (0.0, 0.0, 0.0, 0.0)
                    };
                    active_bolts[active_bolt_count] = ActiveBolt {
                        x_top: spec.x_top,
                        drift: spec.drift,
                        seed: spec.seed,
                        seed_17: spec.seed * 1.7,
                        bk_125: bk * 1.25,
                        gk_078: gk * 0.78,
                        gk_ambient: scale3([0.22, 0.44, 0.85], gk * 0.18),
                        fork_slope: if bi.is_multiple_of(2) { 0.34 } else { -0.34 },
                        has_ripple,
                        imp_x: spec.x_top + spec.drift * 0.55,
                        wave_r,
                        rip_lo_sq,
                        rip_hi_sq,
                        rip_amp,
                    };
                    active_bolt_count += 1;
                }
            }
        }
        let storm_ox = -phase * 0.32;
        let storm_oy = phase * 0.06;
        let (beam_amp, drop_amp, cb_ox, cb_oy, cb_phase) = if act3_on {
            let u3 = act_progress(&meta.acts[3], phase);
            let parting = smoothstep(0.0, 0.9, u3);
            ((0.35 + 0.65 * parting) * 0.68, (1.0 - 0.65 * parting) * 0.65, -phase * 0.10, phase * 0.03, phase * 0.25)
        } else {
            (0.0, 0.0, 0.0, 0.0, 0.0)
        };
        let drop_phase = phase * 0.62;
        let (dawn_ox, dawn_oy) = if act4_on { periodic_offset(phase, d, 2, 1.2) } else { (0.0, 0.0) };
        const DAWN_STOPS: [[f32; 3]; 4] = [
            [0.035, 0.042, 0.14],
            [0.14, 0.12, 0.34],
            [0.58, 0.26, 0.48],
            [0.98, 0.56, 0.32],
        ];
        const INV_0065: f32 = 1.0 / 0.065;
        const INV_026: f32 = 1.0 / 0.26;
        const INV_0055: f32 = 1.0 / 0.055;
        const INV_062: f32 = 1.0 / 0.62;

        let lut24 = pow01_24_lut();
        let bolts_slice = &active_bolts[..active_bolt_count];
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        let half = _mm256_set1_ps(0.5);

        let eval_act0_8 = |px: __m256, py: __m256| -> Rgb8 {
            let y = clamp01_8(py);
            let dusk = palette_sample_4(&DUSK_STOPS, y);
            let cloud = fbm2_8(_mm256_fmadd_ps(px, _mm256_set1_ps(2.4), _mm256_set1_ps(dusk_ox)), _mm256_fmadd_ps(py, _mm256_set1_ps(2.8), _mm256_set1_ps(dusk_oy)));
            let warm_edge = _mm256_mul_ps(smoothstep8(0.46, 0.84, cloud), _mm256_fmadd_ps(y, _mm256_set1_ps(0.70), _mm256_set1_ps(0.30)));
            rgb8_add_const_scaled(rgb8_scale(dusk, _mm256_set1_ps(0.78)), [1.00, 0.76, 0.40], _mm256_mul_ps(warm_edge, _mm256_set1_ps(0.48)))
        };

        let eval_act1_8 = |px: __m256, py: __m256, fidxs: &[usize]| -> Rgb8 {
            let cloud = fbm2_8(_mm256_fmadd_ps(px, _mm256_set1_ps(3.1), _mm256_set1_ps(squall_ox)), _mm256_fmadd_ps(py, _mm256_set1_ps(2.4), _mm256_set1_ps(squall_oy)));
            let a = palette_sample_4(&SQUALL_STOPS, cloud);
            let murmurs = load_fan_table8(fidxs, &fan_murmur, fan_count, |fi| {
                let hp = wrap01(hub_phase_base + fi as f32 * 0.37);
                let m1 = (hp - 0.18) * (1.0 / 0.065);
                let m2 = (hp - 0.28) * (1.0 / 0.045);
                fast_exp_neg(m1 * m1) + fast_exp_neg(m2 * m2) * 0.65
            });
            rgb8_add_const_scaled(a, [0.66, 0.64, 0.98], _mm256_mul_ps(_mm256_mul_ps(murmurs, cloud), _mm256_set1_ps(0.42)))
        };

        let eval_act2_8 = |px: __m256, py: __m256| -> Rgb8 {
            let cloud = fbm2_8(_mm256_fmadd_ps(px, _mm256_set1_ps(3.2), _mm256_set1_ps(storm_ox)), _mm256_fmadd_ps(py, _mm256_set1_ps(2.6), _mm256_set1_ps(storm_oy)));
            let mut a = rgb8_mix_const([0.012, 0.018, 0.058], [0.06, 0.11, 0.24], cloud);
            let slant_x = _mm256_fnmadd_ps(py, _mm256_set1_ps(4.5), _mm256_mul_ps(px, _mm256_set1_ps(14.0)));
            let lane_f = _mm256_floor_ps(slant_x);
            let lane_u = _mm256_sub_ps(slant_x, lane_f);
            let lane_i = _mm256_cvttps_epi32(lane_f);
            let lane_h = mix_hash8(_mm256_xor_si256(
                _mm256_mullo_epi32(lane_i, _mm256_set1_epi32(374_761_393_u32 as i32)),
                _mm256_set1_epi32(17_u32.wrapping_mul(668_265_263) as i32),
            ));
            let drop_y = wrap01_8(_mm256_fmadd_ps(lane_h, _mm256_set1_ps(3.0), _mm256_fnmadd_ps(_mm256_fmadd_ps(lane_h, _mm256_set1_ps(0.55), _mm256_set1_ps(0.95)), _mm256_set1_ps(phase), py)));
            let su = _mm256_max_ps(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(lane_u, half)), _mm256_set1_ps(2.0), one), zero);
            let streak = _mm256_mul_ps(_mm256_mul_ps(_mm256_mul_ps(su, su), su), smoothstep8(0.65, 0.98, drop_y));
            a = rgb8_add_const_scaled(a, [0.46, 0.78, 0.98], _mm256_mul_ps(streak, _mm256_set1_ps(0.42)));

            for bolt in bolts_slice {
                let jag = _mm256_fmadd_ps(
                    cos8(_mm256_fmadd_ps(py, _mm256_set1_ps(31.0), _mm256_set1_ps(-bolt.seed_17))),
                    _mm256_set1_ps(0.022),
                    _mm256_mul_ps(sin8(_mm256_fmadd_ps(py, _mm256_set1_ps(15.0), _mm256_set1_ps(bolt.seed))), _mm256_set1_ps(0.045)),
                );
                let main_x = _mm256_add_ps(_mm256_fmadd_ps(py, _mm256_set1_ps(bolt.drift), _mm256_set1_ps(bolt.x_top)), jag);
                let d_main = abs8(_mm256_sub_ps(px, main_x));
                let cm = _mm256_cmp_ps::<_CMP_LT_OQ>(d_main, _mm256_set1_ps(0.065));
                let core = if _mm256_movemask_ps(cm) != 0 {
                    _mm256_and_ps(pow01_lut8(lut24, _mm256_fnmadd_ps(d_main, _mm256_set1_ps(INV_0065), one)), cm)
                } else {
                    zero
                };
                let hm = _mm256_cmp_ps::<_CMP_LT_OQ>(d_main, _mm256_set1_ps(0.26));
                let h = _mm256_fnmadd_ps(d_main, _mm256_set1_ps(INV_026), one);
                let halo = _mm256_and_ps(_mm256_mul_ps(h, h), hm);
                let ym = _mm256_cmp_ps::<_CMP_GT_OQ>(py, _mm256_set1_ps(0.38));
                let fork_k = if _mm256_movemask_ps(ym) != 0 {
                    let fork_x = _mm256_fmadd_ps(_mm256_sub_ps(py, _mm256_set1_ps(0.38)), _mm256_set1_ps(bolt.fork_slope), main_x);
                    let d_fork = abs8(_mm256_sub_ps(px, fork_x));
                    let fm = _mm256_and_ps(ym, _mm256_cmp_ps::<_CMP_LT_OQ>(d_fork, _mm256_set1_ps(0.055)));
                    let fk = _mm256_fnmadd_ps(d_fork, _mm256_set1_ps(INV_0055), one);
                    _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(fk, fk), _mm256_set1_ps(0.78)), fm)
                } else {
                    zero
                };
                a = rgb8_add_const_scaled(a, [0.96, 0.97, 1.00], _mm256_mul_ps(_mm256_add_ps(core, fork_k), _mm256_set1_ps(bolt.bk_125)));
                a = rgb8_add_const_scaled(a, [0.52, 0.62, 1.00], _mm256_mul_ps(halo, _mm256_set1_ps(bolt.gk_078)));
                a = Rgb8 {
                    r: _mm256_add_ps(a.r, _mm256_set1_ps(bolt.gk_ambient[0])),
                    g: _mm256_add_ps(a.g, _mm256_set1_ps(bolt.gk_ambient[1])),
                    b: _mm256_add_ps(a.b, _mm256_set1_ps(bolt.gk_ambient[2])),
                };
                if bolt.has_ripple {
                    let dx = _mm256_sub_ps(px, _mm256_set1_ps(bolt.imp_x));
                    let dy = _mm256_sub_ps(py, _mm256_set1_ps(0.55));
                    let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                    let rm = _mm256_and_ps(_mm256_cmp_ps::<_CMP_GT_OQ>(d2, _mm256_set1_ps(bolt.rip_lo_sq)), _mm256_cmp_ps::<_CMP_LT_OQ>(d2, _mm256_set1_ps(bolt.rip_hi_sq)));
                    if _mm256_movemask_ps(rm) != 0 {
                        let u = _mm256_max_ps(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(_mm256_sqrt_ps(d2), _mm256_set1_ps(bolt.wave_r))), _mm256_set1_ps(10.0), one), zero);
                        a = rgb8_add_const_scaled(a, [0.24, 0.64, 1.0], _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(u, u), _mm256_set1_ps(bolt.rip_amp)), rm));
                    }
                }
            }
            a
        };

        let eval_act3_8 = |base: usize, px: __m256, py: __m256| -> Rgb8 {
            let k24 = _mm256_set1_ps(2.4);
            let cloud = fbm2_8(_mm256_fmadd_ps(px, k24, _mm256_set1_ps(cb_ox)), _mm256_fmadd_ps(py, k24, _mm256_set1_ps(cb_oy)));
            let s = sin8(_mm256_fmadd_ps(px, _mm256_set1_ps(4.5), _mm256_set1_ps(-cb_phase)));
            let moon_beam = _mm256_mul_ps(
                clamp01_8(_mm256_fnmadd_ps(py, _mm256_set1_ps(0.75), one)),
                _mm256_mul_ps(_mm256_fmadd_ps(_mm256_mul_ps(s, s), _mm256_set1_ps(0.55), _mm256_set1_ps(0.45)), _mm256_set1_ps(beam_amp)),
            );
            let mut a = rgb8_mix_const([0.025, 0.045, 0.12], [0.12, 0.36, 0.48], _mm256_mul_ps(cloud, _mm256_set1_ps(0.82)));
            a = rgb8_add_const_scaled(a, [0.74, 0.88, 1.00], moon_beam);
            let dh = hash1_8(base, 0x7711_3399);
            let dm = _mm256_cmp_ps::<_CMP_GT_OQ>(dh, _mm256_set1_ps(0.74));
            if _mm256_movemask_ps(dm) != 0 {
                let drop = wrap01_8(_mm256_fmadd_ps(dh, _mm256_set1_ps(5.0), _mm256_sub_ps(py, _mm256_set1_ps(drop_phase))));
                let glint = _mm256_and_ps(_mm256_mul_ps(smoothstep8(0.84, 0.99, drop), _mm256_set1_ps(drop_amp)), dm);
                a = rgb8_add_const_scaled(a, [0.82, 0.94, 1.0], glint);
            }
            a
        };

        let eval_act4_8 = |base: usize, px: __m256, py: __m256| -> Rgb8 {
            let y = clamp01_8(py);
            let horizon = palette_sample_4(&DAWN_STOPS, y);
            let k22 = _mm256_set1_ps(2.2);
            let drift = fbm2_8(_mm256_fmadd_ps(px, k22, _mm256_set1_ps(dawn_ox)), _mm256_fmadd_ps(py, k22, _mm256_set1_ps(dawn_oy)));
            let mut a = rgb8_scale(horizon, _mm256_fmadd_ps(drift, _mm256_set1_ps(0.22), _mm256_set1_ps(0.72)));
            let ym = _mm256_cmp_ps::<_CMP_LT_OQ>(y, _mm256_set1_ps(0.62));
            if _mm256_movemask_ps(ym) != 0 {
                let sh = hash1_8(base, 0x99AA_BBCC);
                let sm = _mm256_and_ps(ym, _mm256_cmp_ps::<_CMP_GT_OQ>(sh, _mm256_set1_ps(0.66)));
                if _mm256_movemask_ps(sm) != 0 {
                    let k_cyc = _mm256_add_ps(_mm256_set1_ps(16.0), _mm256_floor_ps(_mm256_mul_ps(sh, _mm256_set1_ps(30.0))));
                    let s = _mm256_fmadd_ps(half, sin8(_mm256_fmadd_ps(k_cyc, _mm256_set1_ps(tau_phase_over_d), _mm256_mul_ps(sh, _mm256_set1_ps(TAU)))), half);
                    let s2 = _mm256_mul_ps(s, s);
                    let tw = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(s2, s2), _mm256_mul_ps(_mm256_fnmadd_ps(y, _mm256_set1_ps(INV_062), one), _mm256_set1_ps(0.85))), sm);
                    a = rgb8_add_const_scaled(a, [0.92, 0.95, 1.0], tw);
                }
            }
            a
        };

        let chunks = (n / 8) * 8;
        let mut i = 0;
        match single {
            Some(0) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act0_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(1) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act1_8(px, py, &geom.fan_index[i..i + 8]), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(2) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act2_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(3) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act3_8(i, px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(4) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act4_8(i, px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            _ => {
                let w0 = _mm256_set1_ps(w[0]);
                let w1 = _mm256_set1_ps(w[1]);
                let w2 = _mm256_set1_ps(w[2]);
                let w3 = _mm256_set1_ps(w[3]);
                let w4 = _mm256_set1_ps(w[4]);
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let mut col = rgb8_zero();
                    if act0_on { col = rgb8_add_scaled(col, eval_act0_8(px, py), w0); }
                    if act1_on { col = rgb8_add_scaled(col, eval_act1_8(px, py, &geom.fan_index[i..i + 8]), w1); }
                    if act2_on { col = rgb8_add_scaled(col, eval_act2_8(px, py), w2); }
                    if act3_on { col = rgb8_add_scaled(col, eval_act3_8(i, px, py), w3); }
                    if act4_on { col = rgb8_add_scaled(col, eval_act4_8(i, px, py), w4); }
                    finalize_store8(col, fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
        }

        // Scalar tail (0..7 LEDs)
        for (offset, dst) in out[chunks..n].iter_mut().enumerate() {
            let idx = chunks + offset;
            let pos = pos_rot.apply(geom.norm_pos[idx]);
            let fidx = geom.fan_index[idx];
            let mut col = [0.0f32; 3];
            if act0_on {
                let y = pos[1].clamp(0.0, 1.0);
                let cloud = fbm2(pos[0] * 2.4 + dusk_ox, pos[1] * 2.8 + dusk_oy);
                let warm_edge = smoothstep(0.46, 0.84, cloud) * (0.30 + 0.70 * y);
                let a = add3(scale3(palette_sample(&DUSK_STOPS, y), 0.78), scale3([1.00, 0.76, 0.40], warm_edge * 0.48));
                col = add3(col, scale3(a, w[0]));
            }
            if act1_on {
                let cloud = fbm2(pos[0] * 3.1 + squall_ox, pos[1] * 2.4 + squall_oy);
                let murmur = if fidx < fan_count { fan_murmur[fidx] } else { let hp = wrap01(hub_phase_base + fidx as f32 * 0.37); let m1 = (hp - 0.18) * (1.0 / 0.065); let m2 = (hp - 0.28) * (1.0 / 0.045); fast_exp_neg(m1 * m1) + fast_exp_neg(m2 * m2) * 0.65 };
                col = add3(col, scale3(add3(palette_sample(&SQUALL_STOPS, cloud), scale3([0.66, 0.64, 0.98], murmur * 0.42 * cloud)), w[1]));
            }
            if act2_on {
                let cloud = fbm2(pos[0] * 3.2 + storm_ox, pos[1] * 2.6 + storm_oy);
                let mut a = mix3([0.012, 0.018, 0.058], [0.06, 0.11, 0.24], cloud);
                let slant_x = pos[0] * 14.0 - pos[1] * 4.5;
                let lane = floor_i32(slant_x);
                let lane_u = slant_x - lane as f32;
                let lane_h = hash2(lane, 17);
                let drop_y = wrap01(pos[1] - phase * (0.95 + lane_h * 0.55) + lane_h * 3.0);
                let su = (1.0 - (lane_u - 0.5).abs() * 2.0).max(0.0);
                a = add3(a, scale3([0.46, 0.78, 0.98], su * su * su * smoothstep(0.65, 0.98, drop_y) * 0.42));
                for bolt in bolts_slice {
                    let y = pos[1];
                    let jag = fast_sin(y * 15.0 + bolt.seed) * 0.045 + fast_cos(y * 31.0 - bolt.seed_17) * 0.022;
                    let main_x = bolt.x_top + bolt.drift * y + jag;
                    let d_main = (pos[0] - main_x).abs();
                    let core = if d_main < 0.065 { pow01_lut(lut24, 1.0 - d_main * INV_0065) } else { 0.0 };
                    let halo = if d_main < 0.26 { let h = 1.0 - d_main * INV_026; h * h } else { 0.0 };
                    let fork_k = if y > 0.38 {
                        let d_fork = (pos[0] - (main_x + (y - 0.38) * bolt.fork_slope)).abs();
                        if d_fork < 0.055 { let f = 1.0 - d_fork * INV_0055; f * f * 0.78 } else { 0.0 }
                    } else { 0.0 };
                    a = add3(a, scale3([0.96, 0.97, 1.00], (core + fork_k) * bolt.bk_125));
                    a = add3(a, scale3([0.52, 0.62, 1.00], halo * bolt.gk_078));
                    a = add3(a, bolt.gk_ambient);
                    if bolt.has_ripple {
                        let dx = pos[0] - bolt.imp_x;
                        let dy = y - 0.55;
                        let d2 = dx * dx + dy * dy;
                        if d2 > bolt.rip_lo_sq && d2 < bolt.rip_hi_sq {
                            let u = (1.0 - (d2.sqrt() - bolt.wave_r).abs() * 10.0).max(0.0);
                            if u > 0.0 { a = add3(a, scale3([0.24, 0.64, 1.0], u * u * bolt.rip_amp)); }
                        }
                    }
                }
                col = add3(col, scale3(a, w[2]));
            }
            if act3_on {
                let cloud = fbm2(pos[0] * 2.4 + cb_ox, pos[1] * 2.4 + cb_oy);
                let s = fast_sin(pos[0] * 4.5 - cb_phase);
                let moon_beam = (1.0 - pos[1] * 0.75).clamp(0.0, 1.0) * (0.45 + 0.55 * s * s) * beam_amp;
                let mut a = add3(mix3([0.025, 0.045, 0.12], [0.12, 0.36, 0.48], cloud * 0.82), scale3([0.74, 0.88, 1.00], moon_beam));
                let dh = hash1(idx, 0x7711_3399);
                if dh > 0.74 {
                    let drop = wrap01(pos[1] - drop_phase + dh * 5.0);
                    a = add3(a, scale3([0.82, 0.94, 1.0], smoothstep(0.84, 0.99, drop) * drop_amp));
                }
                col = add3(col, scale3(a, w[3]));
            }
            if act4_on {
                let y = pos[1].clamp(0.0, 1.0);
                let drift = fbm2(pos[0] * 2.2 + dawn_ox, pos[1] * 2.2 + dawn_oy);
                let mut a = scale3(palette_sample(&DAWN_STOPS, y), 0.72 + 0.22 * drift);
                if y < 0.62 {
                    let sh = hash1(idx, 0x99AA_BBCC);
                    if sh > 0.66 {
                        let k_cyc = 16 + ((sh * 30.0) as i32);
                        let s = 0.5 + 0.5 * fast_sin(tau_phase_over_d * (k_cyc as f32) + sh * TAU);
                        let s2 = s * s;
                        a = add3(a, scale3([0.92, 0.95, 1.0], s2 * s2 * (1.0 - y * INV_062) * 0.85));
                    }
                }
                col = add3(col, scale3(a, w[4]));
            }
            *dst = fin.finalize(col);
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_solar_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        bright: f32,
        out: &mut Vec<[u8; 3]>,
    ) {
        let meta = &SOLAR_GENESIS_META;
        let d = meta.duration_s;
        let phase = t.rem_euclid(d as f64) as f32;
        let w = circular_act_weights(meta, phase, 12.0);
        let n = geom.len();
        prepare_out(out, n);

        let pos_rot = PosRot::new(params.angle);
        let fin = LedFinalizer::new(params.hue_shift, bright);
        let single = single_active_act(&w);

        let act0_on = w[0] > 0.001;
        let act1_on = w[1] > 0.001;
        let act2_on = w[2] > 0.001;
        let act3_on = w[3] > 0.001;
        let act4_on = w[4] > 0.001;

        let (emb_ox, emb_oy, la8, phase_over_d) = if act0_on {
            let (ox, oy) = periodic_offset(phase, d, 3, 1.35);
            (ox, oy, loop_angle(phase, d, 8), phase / d)
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };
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
        let fan_count = geom.fan_rings.len().clamp(1, 32);
        let mut act1_fan_heads = [0.0f32; 32];
        let mut act2_fan_heads = [0.0f32; 32];
        let p_045 = phase * 0.45;
        let p_036 = phase * 0.36;
        let p_046 = phase * 0.46;
        let p_018 = phase * 0.18;
        let p_014 = phase * 0.14;
        let p_022 = phase * 0.22;
        let p_14 = phase * 1.4;
        let p_21 = phase * 2.1;
        let p_072 = phase * 0.72;
        if act1_on {
            for (fidx, slot) in act1_fan_heads.iter_mut().take(fan_count).enumerate() {
                *slot = wrap01(p_046 + fidx as f32 * 0.27);
            }
        }
        if act2_on {
            for (fidx, slot) in act2_fan_heads.iter_mut().take(fan_count).enumerate() {
                *slot = wrap01(p_072 + fidx as f32 * 0.33);
            }
        }
        let (moon_x, moon_y, moon_r, sun_amp, outer_corona_amp, rim_amp, diamond_burst_amp, diamond_pos) =
            if act3_on {
                let u3 = act_progress(&meta.acts[3], phase);
                let eased_x = 0.08 + 0.84 * (0.55 * u3 + 0.45 * smootherstep(0.0, 1.0, u3));
                let u_mid = (1.0 - ((u3 - 0.50) * (1.0 / 0.26)).abs()).clamp(0.0, 1.0);
                let moon_x = eased_x + (0.50 - eased_x) * u_mid * u_mid * 0.55;
                let sin_u3 = fast_sin(u3 * PI);
                let moon_y = 0.48 - 0.06 * sin_u3;
                let moon_r = 0.24 + 0.05 * sin_u3;
                let d_arg = (u3 - 0.62) * (1.0 / 0.075);
                let diamond_burst = fast_exp_neg(d_arg * d_arg);
                let diamond_pos = [moon_x + moon_r * 0.94, moon_y - moon_r * 0.22];
                let totality = (1.0 - ((u3 - 0.50) * (1.0 / 0.34)).abs()).clamp(0.0, 1.0);
                (
                    moon_x,
                    moon_y,
                    moon_r,
                    0.28 + 0.58 * (1.0 - totality),
                    0.72 * (0.4 + 0.6 * totality),
                    0.32 * totality,
                    if diamond_burst > 0.01 { diamond_burst * 1.45 } else { 0.0 },
                    diamond_pos,
                )
            } else {
                (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, [0.0, 0.0])
            };
        let p_07 = phase * 0.7;
        let p_11 = phase * 1.1;
        let p_12 = phase * 1.2;
        let (forge_ox, forge_oy) = if act4_on { periodic_offset(phase, d, 2, 1.25) } else { (0.0, 0.0) };
        const BRONZE_STOPS: [[f32; 3]; 3] = [
            [0.34, 0.05, 0.06],
            [0.78, 0.24, 0.12],
            [0.96, 0.56, 0.22],
        ];
        const INV_028: f32 = 1.0 / 0.28;
        const INV_012: f32 = 1.0 / 0.12;
        const INV_022: f32 = 1.0 / 0.22;
        const INV_085: f32 = 1.0 / 0.85;
        const INV_011: f32 = 1.0 / 0.11;
        const INV_036: f32 = 1.0 / 0.36;
        const R2_DIA: f32 = 0.34 * 0.34;
        const INV_034: f32 = 1.0 / 0.34;

        let lut18 = pow01_18_lut();
        let lut22 = pow01_22_lut();
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        let half = _mm256_set1_ps(0.5);

        let eval_act0_8 = |base: usize, px: __m256, py: __m256| -> Rgb8 {
            let k34 = _mm256_set1_ps(3.4);
            let vein = fbm2_8(_mm256_fmadd_ps(px, k34, _mm256_set1_ps(emb_ox)), _mm256_fmadd_ps(py, k34, _mm256_set1_ps(emb_oy)));
            let crack = smoothstep8(0.46, 0.82, vein);
            let breath = _mm256_fmadd_ps(sin8(_mm256_fmadd_ps(px, _mm256_set1_ps(2.0), _mm256_set1_ps(la8))), _mm256_set1_ps(0.28), _mm256_set1_ps(0.72));
            let mut a = rgb8_splat([0.042, 0.007, 0.004]);
            let magma = rgb8_mix_const([0.62, 0.08, 0.02], [1.00, 0.42, 0.06], crack);
            a = rgb8_add_scaled(a, magma, _mm256_mul_ps(_mm256_mul_ps(crack, breath), _mm256_set1_ps(0.88)));
            let sh = hash1_8(base, 0xFACE_B00C);
            let sm = _mm256_cmp_ps::<_CMP_GT_OQ>(sh, _mm256_set1_ps(0.66));
            if _mm256_movemask_ps(sm) != 0 {
                let cycles = _mm256_add_ps(_mm256_set1_ps(10.0), _mm256_floor_ps(_mm256_mul_ps(sh, _mm256_set1_ps(12.0))));
                let rise = wrap01_8(_mm256_add_ps(_mm256_fmadd_ps(cycles, _mm256_set1_ps(phase_over_d), py), sh));
                let u = _mm256_fnmadd_ps(abs8(_mm256_sub_ps(rise, half)), _mm256_set1_ps(2.0), one);
                let u2 = _mm256_mul_ps(u, u);
                let spark = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(_mm256_mul_ps(u2, u2), u2), _mm256_set1_ps(0.92)), sm);
                a = rgb8_add_const_scaled(a, [1.00, 0.78, 0.28], spark);
            }
            a
        };

        let eval_act1_8 = |px: __m256, py: __m256, loc: __m256, fidxs: &[usize]| -> Rgb8 {
            let sway = _mm256_mul_ps(sin8(_mm256_fmadd_ps(py, _mm256_set1_ps(4.0), _mm256_set1_ps(-p_045))), _mm256_set1_ps(0.35));
            let conv = fbm2_8(_mm256_fmadd_ps(px, _mm256_set1_ps(3.2), sway), _mm256_fmadd_ps(py, _mm256_set1_ps(3.0), _mm256_set1_ps(p_036)));
            let mut a = palette_sample_4(&FLAME_STOPS, clamp01_8(_mm256_fmadd_ps(_mm256_sub_ps(one, py), _mm256_set1_ps(0.26), _mm256_mul_ps(conv, _mm256_set1_ps(0.78)))));
            let heads = load_fan_table8(fidxs, &act1_fan_heads, fan_count, |fi| wrap01(p_046 + fi as f32 * 0.27));
            let tu = _mm256_max_ps(_mm256_fnmadd_ps(ring_dist8(loc, heads), _mm256_set1_ps(INV_028), one), zero);
            a = rgb8_add_const_scaled(a, [1.00, 0.82, 0.34], _mm256_mul_ps(_mm256_mul_ps(tu, tu), _mm256_set1_ps(0.55)));
            a
        };

        let eval_act2_8 = |px: __m256, py: __m256, loc: __m256, fidxs: &[usize]| -> Rgb8 {
            let k42 = _mm256_set1_ps(4.2);
            let wx = fbm2_8(_mm256_fmadd_ps(px, k42, _mm256_set1_ps(p_018)), _mm256_fmadd_ps(py, k42, _mm256_set1_ps(-p_014)));
            let w_off = _mm256_mul_ps(_mm256_sub_ps(wx, half), _mm256_set1_ps(1.4));
            let k48 = _mm256_set1_ps(4.8);
            let gran = fbm2_8(_mm256_fmadd_ps(px, k48, w_off), _mm256_add_ps(_mm256_fmadd_ps(py, k48, _mm256_set1_ps(-p_022)), w_off));
            let mut a = palette_sample_4(&CORONA_STOPS, gran);
            let arch_y = _mm256_fmadd_ps(
                sin8(_mm256_fmadd_ps(px, _mm256_set1_ps(6.0), _mm256_set1_ps(-p_14))),
                _mm256_set1_ps(0.08),
                _mm256_fnmadd_ps(sin8(_mm256_mul_ps(px, _mm256_set1_ps(PI))), _mm256_set1_ps(0.26), _mm256_set1_ps(0.52)),
            );
            let d_arch = abs8(_mm256_sub_ps(py, arch_y));
            let am = _mm256_cmp_ps::<_CMP_LT_OQ>(d_arch, _mm256_set1_ps(0.12));
            if _mm256_movemask_ps(am) != 0 {
                let ak = _mm256_fnmadd_ps(d_arch, _mm256_set1_ps(INV_012), one);
                let surge = _mm256_fmadd_ps(sin8(_mm256_fmadd_ps(px, _mm256_set1_ps(5.0), _mm256_set1_ps(-p_21))), _mm256_set1_ps(0.45), _mm256_set1_ps(0.55));
                a = rgb8_add_const_scaled(a, [1.00, 0.90, 0.58], _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(_mm256_mul_ps(ak, ak), surge), _mm256_set1_ps(0.85)), am));
            }
            let heads = load_fan_table8(fidxs, &act2_fan_heads, fan_count, |fi| wrap01(p_072 + fi as f32 * 0.33));
            let vu = _mm256_max_ps(_mm256_fnmadd_ps(ring_dist8(loc, heads), _mm256_set1_ps(INV_022), one), zero);
            rgb8_add_const_scaled(a, [1.00, 0.96, 0.78], _mm256_mul_ps(_mm256_mul_ps(vu, vu), _mm256_set1_ps(0.62)))
        };

        let eval_act3_8 = |px: __m256, py: __m256, loc: __m256| -> Rgb8 {
            let dx = _mm256_sub_ps(px, _mm256_set1_ps(moon_x));
            let dy = _mm256_sub_ps(py, _mm256_set1_ps(moon_y));
            let dist = _mm256_sqrt_ps(_mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx)));
            let om = _mm256_cmp_ps::<_CMP_LT_OQ>(dist, _mm256_set1_ps(0.85));
            let outer_sun = _mm256_and_ps(_mm256_mul_ps(pow01_lut8(lut18, _mm256_fnmadd_ps(dist, _mm256_set1_ps(INV_085), one)), _mm256_set1_ps(sun_amp)), om);
            let mut a = rgb8_mix_const([0.014, 0.010, 0.028], [0.92, 0.44, 0.10], outer_sun);
            let umbra = _mm256_sub_ps(one, smoothstep8(moon_r * 0.82, moon_r * 1.02, dist));
            a = rgb8_mix_to_const(a, [0.006, 0.005, 0.014], umbra);
            let d_rim = abs8(_mm256_sub_ps(dist, _mm256_set1_ps(moon_r)));
            let rm = _mm256_cmp_ps::<_CMP_LT_OQ>(d_rim, _mm256_set1_ps(0.11));
            if _mm256_movemask_ps(rm) != 0 {
                let band = _mm256_and_ps(_mm256_mul_ps(pow01_lut8(lut18, _mm256_fnmadd_ps(d_rim, _mm256_set1_ps(INV_011), one)), _mm256_set1_ps(1.12)), rm);
                a = rgb8_add_const_scaled(a, [1.00, 0.92, 0.72], band);
            }
            let cm = _mm256_and_ps(
                _mm256_cmp_ps::<_CMP_GT_OQ>(dist, _mm256_set1_ps(moon_r * 0.92)),
                _mm256_cmp_ps::<_CMP_LT_OQ>(dist, _mm256_set1_ps(moon_r + 0.36)),
            );
            if _mm256_movemask_ps(cm) != 0 {
                let ang = atan2_8(dy, dx);
                let st0 = _mm256_fmadd_ps(half, sin8(_mm256_fmadd_ps(ang, _mm256_set1_ps(6.0), _mm256_set1_ps(p_07))), half);
                let streamer = _mm256_mul_ps(
                    _mm256_mul_ps(st0, st0),
                    _mm256_fmadd_ps(cos8(_mm256_fmadd_ps(ang, _mm256_set1_ps(11.0), _mm256_set1_ps(-p_11))), _mm256_set1_ps(0.4), _mm256_set1_ps(0.6)),
                );
                let fall = _mm256_sub_ps(one, clamp01_8(_mm256_mul_ps(_mm256_sub_ps(dist, _mm256_set1_ps(moon_r)), _mm256_set1_ps(INV_036))));
                let outer_corona = _mm256_and_ps(
                    _mm256_mul_ps(_mm256_mul_ps(smoothstep8(moon_r * 0.92, moon_r * 1.04, dist), _mm256_mul_ps(fall, fall)), _mm256_mul_ps(streamer, _mm256_set1_ps(outer_corona_amp))),
                    cm,
                );
                a = rgb8_add_const_scaled(a, [0.62, 0.82, 1.00], outer_corona);
            }
            if diamond_burst_amp > 0.0 {
                let ddx = _mm256_sub_ps(px, _mm256_set1_ps(diamond_pos[0]));
                let ddy = _mm256_sub_ps(py, _mm256_set1_ps(diamond_pos[1]));
                let d2 = _mm256_fmadd_ps(ddy, ddy, _mm256_mul_ps(ddx, ddx));
                let dm = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, _mm256_set1_ps(R2_DIA));
                if _mm256_movemask_ps(dm) != 0 {
                    let flare = _mm256_and_ps(_mm256_mul_ps(pow01_lut8(lut22, _mm256_fnmadd_ps(_mm256_sqrt_ps(d2), _mm256_set1_ps(INV_034), one)), _mm256_set1_ps(diamond_burst_amp)), dm);
                    a = rgb8_add_const_scaled(a, [1.00, 0.97, 0.88], flare);
                }
            }
            if rim_amp > 0.0 {
                let rs = _mm256_fmadd_ps(half, sin8(_mm256_fmadd_ps(loc, _mm256_set1_ps(TAU * 2.0), _mm256_set1_ps(p_12))), half);
                let rs2 = _mm256_mul_ps(rs, rs);
                let rim_arc = _mm256_mul_ps(_mm256_mul_ps(rs2, rs2), _mm256_mul_ps(_mm256_fnmadd_ps(umbra, _mm256_set1_ps(0.7), one), _mm256_set1_ps(rim_amp)));
                a = rgb8_add_const_scaled(a, [0.96, 0.86, 0.66], rim_arc);
            }
            a
        };

        let eval_act4_8 = |px: __m256, py: __m256| -> Rgb8 {
            let k3 = _mm256_set1_ps(3.0);
            let vein = fbm2_8(_mm256_fmadd_ps(px, k3, _mm256_set1_ps(forge_ox)), _mm256_fmadd_ps(py, k3, _mm256_set1_ps(forge_oy)));
            let bronze = palette_sample_3(&BRONZE_STOPS, smoothstep8(0.30, 0.82, vein));
            rgb8_add_scaled(rgb8_splat([0.048, 0.010, 0.010]), bronze, _mm256_set1_ps(0.72))
        };

        let chunks = (n / 8) * 8;
        let mut i = 0;
        match single {
            Some(0) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act0_8(i, px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(1) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    finalize_store8(eval_act1_8(px, py, loc, &geom.fan_index[i..i + 8]), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(2) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    finalize_store8(eval_act2_8(px, py, loc, &geom.fan_index[i..i + 8]), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(3) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    finalize_store8(eval_act3_8(px, py, loc), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            Some(4) => {
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    finalize_store8(eval_act4_8(px, py), fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
            _ => {
                let w0 = _mm256_set1_ps(w[0]);
                let w1 = _mm256_set1_ps(w[1]);
                let w2 = _mm256_set1_ps(w[2]);
                let w3 = _mm256_set1_ps(w[3]);
                let w4 = _mm256_set1_ps(w[4]);
                while i < chunks {
                    let (rx, ry) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let (px, py) = apply_pos_rot8(pos_rot, rx, ry);
                    let mut col = rgb8_zero();
                    if act0_on { col = rgb8_add_scaled(col, eval_act0_8(i, px, py), w0); }
                    if act1_on || act2_on || act3_on {
                        let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                        if act1_on { col = rgb8_add_scaled(col, eval_act1_8(px, py, loc, &geom.fan_index[i..i + 8]), w1); }
                        if act2_on { col = rgb8_add_scaled(col, eval_act2_8(px, py, loc, &geom.fan_index[i..i + 8]), w2); }
                        if act3_on { col = rgb8_add_scaled(col, eval_act3_8(px, py, loc), w3); }
                    }
                    if act4_on { col = rgb8_add_scaled(col, eval_act4_8(px, py), w4); }
                    finalize_store8(col, fin, &mut out[i..i + 8]);
                    i += 8;
                }
            }
        }

        // Scalar tail (0..7 LEDs)
        for (offset, dst) in out[chunks..n].iter_mut().enumerate() {
            let idx = chunks + offset;
            let pos = pos_rot.apply(geom.norm_pos[idx]);
            let loc = geom.local[idx];
            let fidx = geom.fan_index[idx];
            let mut col = [0.0f32; 3];
            if act0_on {
                let vein = fbm2(pos[0] * 3.4 + emb_ox, pos[1] * 3.4 + emb_oy);
                let crack = smoothstep(0.46, 0.82, vein);
                let breath = 0.72 + 0.28 * fast_sin(la8 + pos[0] * 2.0);
                let mut a = add3([0.042, 0.007, 0.004], scale3(mix3([0.62, 0.08, 0.02], [1.00, 0.42, 0.06], crack), crack * breath * 0.88));
                let sh = hash1(idx, 0xFACE_B00C);
                if sh > 0.66 {
                    let cycles = 10 + ((sh * 12.0) as i32);
                    let rise = wrap01(pos[1] + phase_over_d * cycles as f32 + sh);
                    let u = 1.0 - (rise - 0.5).abs() * 2.0;
                    let u2 = u * u;
                    a = add3(a, scale3([1.00, 0.78, 0.28], u2 * u2 * u2 * 0.92));
                }
                col = add3(col, scale3(a, w[0]));
            }
            if act1_on {
                let conv = fbm2(pos[0] * 3.2 + fast_sin(pos[1] * 4.0 - p_045) * 0.35, pos[1] * 3.0 + p_036);
                let mut a = palette_sample(&FLAME_STOPS, (conv * 0.78 + (1.0 - pos[1]) * 0.26).clamp(0.0, 1.0));
                let head = if fidx < fan_count { act1_fan_heads[fidx] } else { wrap01(p_046 + fidx as f32 * 0.27) };
                let tu = (1.0 - ring_dist(loc, head) * INV_028).max(0.0);
                if tu > 0.0 { a = add3(a, scale3([1.00, 0.82, 0.34], tu * tu * 0.55)); }
                col = add3(col, scale3(a, w[1]));
            }
            if act2_on {
                let wx = fbm2(pos[0] * 4.2 + p_018, pos[1] * 4.2 - p_014);
                let w_off = (wx - 0.5) * 1.4;
                let gran = fbm2(pos[0] * 4.8 + w_off, pos[1] * 4.8 - p_022 + w_off);
                let mut a = palette_sample(&CORONA_STOPS, gran);
                let arch_y = 0.52 - 0.26 * fast_sin(pos[0] * PI) + 0.08 * fast_sin(pos[0] * 6.0 - p_14);
                let d_arch = (pos[1] - arch_y).abs();
                if d_arch < 0.12 {
                    let ak = 1.0 - d_arch * INV_012;
                    let surge = 0.55 + 0.45 * fast_sin(pos[0] * 5.0 - p_21);
                    a = add3(a, scale3([1.00, 0.90, 0.58], ak * ak * surge * 0.85));
                }
                let v_head = if fidx < fan_count { act2_fan_heads[fidx] } else { wrap01(p_072 + fidx as f32 * 0.33) };
                let vu = (1.0 - ring_dist(loc, v_head) * INV_022).max(0.0);
                if vu > 0.0 { a = add3(a, scale3([1.00, 0.96, 0.78], vu * vu * 0.62)); }
                col = add3(col, scale3(a, w[2]));
            }
            if act3_on {
                let dx = pos[0] - moon_x;
                let dy = pos[1] - moon_y;
                let dist = (dx * dx + dy * dy).sqrt();
                let outer_sun = if dist < 0.85 { pow01_lut(lut18, 1.0 - dist * INV_085) * sun_amp } else { 0.0 };
                let mut a = mix3([0.014, 0.010, 0.028], [0.92, 0.44, 0.10], outer_sun);
                let umbra = 1.0 - smoothstep(moon_r * 0.82, moon_r * 1.02, dist);
                a = mix3(a, [0.006, 0.005, 0.014], umbra);
                let d_rim = (dist - moon_r).abs();
                if d_rim < 0.11 { a = add3(a, scale3([1.00, 0.92, 0.72], pow01_lut(lut18, 1.0 - d_rim * INV_011) * 1.12)); }
                if dist > moon_r * 0.92 && dist < moon_r + 0.36 {
                    let ang = fast_atan2(dy, dx);
                    let st0 = 0.5 + 0.5 * fast_sin(ang * 6.0 + p_07);
                    let streamer = st0 * st0 * (0.6 + 0.4 * fast_cos(ang * 11.0 - p_11));
                    let fall = 1.0 - ((dist - moon_r) * INV_036).clamp(0.0, 1.0);
                    a = add3(a, scale3([0.62, 0.82, 1.00], smoothstep(moon_r * 0.92, moon_r * 1.04, dist) * fall * fall * streamer * outer_corona_amp));
                }
                if diamond_burst_amp > 0.0 {
                    let ddx = pos[0] - diamond_pos[0];
                    let ddy = pos[1] - diamond_pos[1];
                    let d2 = ddx * ddx + ddy * ddy;
                    if d2 < R2_DIA { a = add3(a, scale3([1.00, 0.97, 0.88], pow01_lut(lut22, 1.0 - d2.sqrt() * INV_034) * diamond_burst_amp)); }
                }
                if rim_amp > 0.0 {
                    let rs = 0.5 + 0.5 * fast_sin(loc * (TAU * 2.0) + p_12);
                    let rs2 = rs * rs;
                    a = add3(a, scale3([0.96, 0.86, 0.66], rs2 * rs2 * (1.0 - umbra * 0.7) * rim_amp));
                }
                col = add3(col, scale3(a, w[3]));
            }
            if act4_on {
                let vein = fbm2(pos[0] * 3.0 + forge_ox, pos[1] * 3.0 + forge_oy);
                let bronze = palette_sample(&BRONZE_STOPS, smoothstep(0.30, 0.82, vein));
                col = add3(col, scale3(add3([0.048, 0.010, 0.010], scale3(bronze, 0.72)), w[4]));
            }
            *dst = fin.finalize(col);
        }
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
    fn fast_math_approximations_match_libm_accurately() {
        for i in -5000..=5000 {
            let x = i as f32 * 0.037;
            let tol = if x.abs() <= TAU { 5e-6 } else { 2e-5 };
            let ds = (fast_sin(x) - x.sin()).abs();
            let dc = (fast_cos(x) - x.cos()).abs();
            assert!(ds < tol, "fast_sin({x}) err={ds}");
            assert!(dc < tol, "fast_cos({x}) err={dc}");
        }
        for i in 0..=2000 {
            let x = i as f32 * 0.01;
            let de = (fast_exp_neg(x) - (-x).exp()).abs();
            assert!(de < 2e-4, "fast_exp_neg({x}) err={de}");
        }
        for i in 0..360 {
            let a = (i as f32).to_radians() - PI;
            let (y, x) = a.sin_cos();
            let mut da = (fast_atan2(y, x) - y.atan2(x)).abs();
            if da > PI {
                da = TAU - da;
            }
            assert!(da < 2e-4, "fast_atan2 err={da} at angle {a}");
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_journeys_match_scalar_within_one_lsb() {
        if !has_avx2_fma() {
            return;
        }
        let zones = sample_case_zones();
        let geoms: Vec<ZoneGeometry> = zones.iter().map(ZoneGeometry::from_layout).collect();
        let params = SceneParams {
            angle: 35,
            hue_shift: 18,
            ..SceneParams::default()
        };
        let mut s_out = Vec::new();
        let mut v_out = Vec::new();
        for eff in ALL_JOURNEYS {
            let meta = eff.journey_meta().unwrap();
            // Sample all 5 act midpoints plus crossfade boundaries
            let mut times: Vec<f64> = meta.acts.iter().map(|a| 0.5 * (a.start_s + a.end_s) as f64).collect();
            for act in meta.acts {
                times.push(act.end_s as f64);
            }
            for &t in &times {
                for g in &geoms {
                    assert!(render_journey_into_scalar(eff, &params, g, t, 0.85, &mut s_out));
                    assert!(unsafe { avx2::render_journey_into_avx2(eff, &params, g, t, 0.85, &mut v_out) });
                    assert_eq!(s_out.len(), v_out.len());
                    for (idx, (&a, &b)) in s_out.iter().zip(v_out.iter()).enumerate() {
                        for ch in 0..3 {
                            let diff = (a[ch] as i16 - b[ch] as i16).unsigned_abs();
                            assert!(
                                diff <= 1,
                                "{eff:?} t={t} led={idx} ch={ch}: scalar={a:?} vs avx2={b:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}
