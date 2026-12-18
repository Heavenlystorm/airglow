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

#[inline]
fn to_u8(c: [f32; 3]) -> [u8; 3] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

/// Filmic highlight rolloff: linear below `0.85`, gently compressing excess energy
/// with a subtle incandescent core bleed so intense highlights never look flatly clipped.
#[inline]
fn filmic_tone(c: [f32; 3]) -> [f32; 3] {
    let r = c[0].max(0.0);
    let g = c[1].max(0.0);
    let b = c[2].max(0.0);
    let peak = r.max(g).max(b);
    if peak <= 0.85 {
        return [r, g, b];
    }
    let excess = (peak - 0.85).max(0.0);
    let bleed = (excess * 0.24).min(0.45);
    let comp = |v: f32| {
        let boosted = v + bleed;
        if boosted <= 0.85 {
            boosted
        } else {
            let over = boosted - 0.85;
            0.85 + 0.15 * (1.0 - (-over * 2.6).exp())
        }
    };
    [
        comp(r).clamp(0.0, 1.0),
        comp(g).clamp(0.0, 1.0),
        comp(b).clamp(0.0, 1.0),
    ]
}

/// Rodrigues rotation around the `(1, 1, 1)` luminance axis (preserves saturation & luma).
#[inline]
fn rotate_hue(c: [f32; 3], deg: u16) -> [f32; 3] {
    let d = deg % 360;
    if d == 0 {
        return c;
    }
    let rad = (d as f32).to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let k = (1.0 - cos_a) / 3.0;
    let s = sin_a / 3.0_f32.sqrt();
    let m00 = cos_a + k;
    let m01 = k - s;
    let m02 = k + s;
    [
        (c[0] * m00 + c[1] * m01 + c[2] * m02).clamp(0.0, 1.0),
        (c[0] * m02 + c[1] * m00 + c[2] * m01).clamp(0.0, 1.0),
        (c[0] * m01 + c[1] * m02 + c[2] * m00).clamp(0.0, 1.0),
    ]
}

#[inline]
fn rotate_pos(pos: [f32; 2], angle_deg: u16) -> [f32; 2] {
    let d = angle_deg % 360;
    if d == 0 {
        return pos;
    }
    let rad = (d as f32).to_radians();
    let (c, s) = (rad.cos(), rad.sin());
    let dx = pos[0] - 0.5;
    let dy = pos[1] - 0.5;
    [0.5 + dx * c - dy * s, 0.5 + dx * s + dy * c]
}

#[inline]
fn hash2(ix: i32, iy: i32) -> f32 {
    let n = (ix.wrapping_mul(374_761_393))
        .wrapping_add(iy.wrapping_mul(668_265_263))
        ^ (ix.wrapping_mul(1_274_126_177));
    let m = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    let u = (m ^ (m >> 16)) as u32;
    (u & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn hash1(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x045D_9F3B) ^ salt;
    x = ((x >> 16) ^ x).wrapping_mul(0x045D_9F3B);
    x = (x >> 16) ^ x;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

/// Smooth 2D value noise in `0.0..=1.0`.
#[inline]
fn noise2(x: f32, y: f32) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = x - ix as f32;
    let fy = y - iy as f32;
    let ux = fx * fx * (3.0 - 2.0 * fx);
    let uy = fy * fy * (3.0 - 2.0 * fy);
    let a = hash2(ix, iy);
    let b = hash2(ix + 1, iy);
    let c = hash2(ix, iy + 1);
    let d = hash2(ix + 1, iy + 1);
    let ab = a + (b - a) * ux;
    let cd = c + (d - c) * ux;
    ab + (cd - ab) * uy
}

/// Lightweight 3-octave FBM in `0.0..=1.0`.
#[inline]
fn fbm2(x: f32, y: f32) -> f32 {
    let n1 = noise2(x, y);
    let n2 = noise2(x * 2.03 + 17.3, y * 2.03 - 9.1);
    let n3 = noise2(x * 4.07 - 5.4, y * 4.07 + 23.8);
    (n1 * 0.56 + n2 * 0.30 + n3 * 0.14).clamp(0.0, 1.0)
}

/// Periodic angle with exact integer `cycles` over `duration` so `phase = duration -> 0` is C∞ seamless.
#[inline]
fn loop_angle(phase: f32, duration: f32, cycles: i32) -> f32 {
    TAU * (cycles as f32) * (phase / duration)
}

/// Circularly periodic FBM offset driven along a closed circle of radius `r`.
#[inline]
fn periodic_fbm(x: f32, y: f32, phase: f32, duration: f32, cycles: i32, radius: f32) -> f32 {
    let ang = loop_angle(phase, duration, cycles);
    fbm2(x + radius * ang.cos(), y + radius * ang.sin())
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
        for v in &mut w {
            *v /= sum;
        }
    } else {
        w[0] = 1.0;
    }
    w
}

/// Normalized local progress `0.0..=1.0` across an act (clamped cleanly for non-wrapping inner acts).
#[inline]
fn act_progress(act: &JourneyAct, phase: f32) -> f32 {
    let span = (act.end_s - act.start_s).max(1e-4);
    ((phase - act.start_s) / span).clamp(0.0, 1.0)
}

/// Circular distance on `[0, 1)` around a fan ring.
#[inline]
fn ring_dist(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(1.0);
    d.min(1.0 - d)
}

/// Evaluates a multi-stop colour gradient smoothly.
fn palette_sample(stops: &[[f32; 3]], u: f32) -> [f32; 3] {
    let n = stops.len();
    if n == 0 {
        return [0.0, 0.0, 0.0];
    }
    if n == 1 {
        return stops[0];
    }
    let x = u.clamp(0.0, 1.0) * (n - 1) as f32;
    let idx = (x.floor() as usize).min(n - 2);
    mix3(stops[idx], stops[idx + 1], x - idx as f32)
}

/// Final per-LED pipeline: filmic highlight rolloff, optional hue shift, brightness scale, and u8 quantization.
#[inline]
fn finalize_led(col: [f32; 3], hue_shift: u16, bright: f32) -> [u8; 3] {
    let toned = filmic_tone(col);
    let shifted = rotate_hue(toned, hue_shift);
    to_u8(scale3(shifted, bright))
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
    let meta = &CELESTIAL_ODYSSEY_META;
    let d = meta.duration_s;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    out.clear();
    out.reserve(n);

    // Precompute Act II protostars
    let u1 = act_progress(&meta.acts[1], phase);
    let protostars = [
        (
            [
                0.28 + 0.16 * (phase * 0.13 + 0.4).sin(),
                0.34 + 0.18 * (phase * 0.11 + 1.2).cos(),
            ],
            [1.00, 0.80, 0.56],
            0.55 + 0.45 * (phase * 0.72 + 0.3).sin().powi(2),
        ),
        (
            [
                0.70 + 0.15 * (phase * 0.15 + 2.5).cos(),
                0.56 + 0.19 * (phase * 0.09 + 0.8).sin(),
            ],
            [0.98, 0.46, 0.82],
            0.50 + 0.50 * (phase * 0.58 + 2.1).sin().powi(2),
        ),
        (
            [
                0.48 + 0.20 * (phase * 0.10 + 4.1).sin(),
                0.68 + 0.14 * (phase * 0.14 + 3.0).cos(),
            ],
            [0.42, 0.88, 1.00],
            0.48 + 0.52 * (phase * 0.84 + 4.0).sin().powi(2),
        ),
    ];
    let nursery_ignite = 0.55 + 0.45 * smoothstep(0.0, 0.65, u1);

    // Precompute Act III accretion parameters
    let u2 = act_progress(&meta.acts[2], phase);
    let vortex_spin = phase * (0.65 + 0.75 * u2);
    let ring_rate = 0.28 + 0.62 * smoothstep(0.0, 1.0, u2);

    // Precompute Act IV supernova timeline
    let u3 = act_progress(&meta.acts[3], phase);
    let collapse = smoothstep(0.0, 0.18, u3) * (1.0 - smoothstep(0.18, 0.27, u3));
    let w1_u = ((u3 - 0.17) / 0.50).clamp(0.0, 1.0);
    let w2_u = ((u3 - 0.34) / 0.48).clamp(0.0, 1.0);
    let w3_u = ((u3 - 0.50) / 0.50).clamp(0.0, 1.0);
    let r_wave1 = w1_u * 1.05;
    let r_wave2 = w2_u * 1.08;
    let r_wave3 = w3_u * 1.12;
    let core_flash = (1.0 - smoothstep(0.16, 0.38, u3)) * smoothstep(0.10, 0.20, u3);

    for i in 0..n {
        let pos = rotate_pos(geom.norm_pos[i], params.angle);
        let loc = geom.local[i];
        let fidx = geom.fan_index[i];
        let mut col = [0.0f32; 3];

        // Act I: Deep Space Cradle (fully C∞ periodic across wrap!)
        if w[0] > 0.001 {
            let mut a = [0.014, 0.014, 0.052];
            let neb = periodic_fbm(pos[0] * 2.6 + pos[1] * 0.8, pos[1] * 2.4, phase, d, 3, 1.35);
            let wisp = smoothstep(0.42, 0.82, neb);
            let wisp_col = mix3([0.16, 0.08, 0.42], [0.58, 0.18, 0.66], smoothstep(0.45, 0.85, pos[0] * 0.6 + pos[1] * 0.4));
            a = add3(a, scale3(wisp_col, wisp * 0.62));

            let sh = hash1(i, 0x1357_9BDF);
            if sh > 0.58 {
                let k_cyc = 18 + ((sh * 37.0) as i32);
                let ang = loop_angle(phase, d, k_cyc) + sh * TAU;
                let tw = (0.5 + 0.5 * ang.sin()).powi(4);
                let star_tint = if sh > 0.86 {
                    [1.0, 0.90, 0.72]
                } else if sh > 0.72 {
                    [0.72, 0.90, 1.0]
                } else {
                    [0.95, 0.94, 1.0]
                };
                a = add3(a, scale3(star_tint, tw * 0.95));
            }
            col = add3(col, scale3(a, w[0]));
        }

        // Act II: Stellar Nursery
        if w[1] > 0.001 {
            let wx = fbm2(pos[0] * 2.4 + phase * 0.055, pos[1] * 2.4 - phase * 0.042);
            let wy = fbm2(pos[0] * 2.4 - phase * 0.048 + 7.1, pos[1] * 2.4 + phase * 0.052 + 3.4);
            let cloud = fbm2(
                pos[0] * 3.1 + (wx - 0.5) * 1.6 + phase * 0.03,
                pos[1] * 3.1 + (wy - 0.5) * 1.6 - phase * 0.025,
            );
            let neb_stops = [
                [0.03, 0.02, 0.10],
                [0.08, 0.24, 0.68],
                [0.64, 0.18, 0.78],
                [0.98, 0.44, 0.66],
                [1.00, 0.80, 0.52],
            ];
            let mut a = scale3(palette_sample(&neb_stops, cloud), 0.88 * nursery_ignite);
            for &(pcenter, pcol, ppulse) in &protostars {
                let dx = pos[0] - pcenter[0];
                let dy = pos[1] - pcenter[1];
                let dist = (dx * dx + dy * dy).sqrt();
                let halo = (1.0 - dist / 0.34).clamp(0.0, 1.0).powf(2.4) * ppulse;
                a = add3(a, scale3(pcol, halo * 0.92));
            }
            col = add3(col, scale3(a, w[1]));
        }

        // Act III: Accretion Vortex
        if w[2] > 0.001 {
            let dx = pos[0] - 0.5;
            let dy = pos[1] - 0.5;
            let r = (dx * dx + dy * dy).sqrt();
            let theta = dy.atan2(dx);
            let spiral = 0.5 + 0.5 * (theta * 2.0 + r * 11.5 + vortex_spin * 2.2).sin();
            let arm = spiral.powf(2.2) * (0.28 + 0.72 * smoothstep(0.05, 0.58, r));
            let core_pull = (1.0 - r / 0.30).clamp(0.0, 1.0).powi(2) * (0.45 + 0.55 * u2);

            let mut a = [0.02, 0.015, 0.08];
            let arm_col = mix3([0.36, 0.14, 0.88], [0.16, 0.86, 1.0], smoothstep(0.15, 0.65, r));
            a = add3(a, scale3(arm_col, arm * 0.82));
            a = add3(a, scale3([1.0, 0.82, 0.50], core_pull * 0.90));

            // Orbital plasma arcs racing around each fan ring
            let dir = if fidx.is_multiple_of(2) { 1.0 } else { -1.0 };
            let head = (phase * ring_rate * dir + fidx as f32 * 0.31).rem_euclid(1.0);
            let d_ring = ring_dist(loc, head);
            let arc = (1.0 - d_ring / 0.24).clamp(0.0, 1.0).powf(2.2);
            let arc_col = mix3([0.28, 0.92, 1.0], [1.0, 0.88, 0.64], arc);
            a = add3(a, scale3(arc_col, arc * 0.78));
            col = add3(col, scale3(a, w[2]));
        }

        // Act IV: Supernova Bloom
        if w[3] > 0.001 {
            let dx = pos[0] - 0.5;
            let dy = pos[1] - 0.5;
            let r = (dx * dx + dy * dy).sqrt();
            let theta = dy.atan2(dx);
            let mut a = [0.018, 0.012, 0.048];

            // Singularity compression before eruption
            let sing_r = 0.26 - 0.14 * collapse;
            let sing = (1.0 - r / sing_r.max(0.06)).clamp(0.0, 1.0).powf(2.0) * (collapse + core_flash * 1.4);
            a = add3(a, scale3([1.0, 0.95, 0.82], sing * 1.35));

            // Wave 1: blazing white-gold -> electric cyan -> coral-magenta wake
            if w1_u > 0.001 && w1_u < 0.999 {
                let env1 = (1.0 - w1_u).powf(0.65);
                let behind = r_wave1 - r;
                if behind > -0.10 && behind < 0.34 {
                    let crest = (1.0 - (behind / 0.10).abs()).clamp(0.0, 1.0).powi(2);
                    let wake = if behind >= 0.0 {
                        (1.0 - behind / 0.34).clamp(0.0, 1.0).powf(1.5)
                    } else {
                        0.0
                    };
                    let wake_col = mix3([0.98, 0.28, 0.58], [0.22, 0.92, 1.0], wake);
                    a = add3(a, scale3(wake_col, wake * 0.95 * env1));
                    a = add3(a, scale3([1.0, 0.96, 0.84], crest * 1.25 * env1));
                }
            }

            // Wave 2: ultraviolet & turquoise ionizing shell + fan-ring shrapnel glints
            if w2_u > 0.001 && w2_u < 0.999 {
                let env2 = (1.0 - w2_u).powf(0.7);
                let band = (1.0 - ((r - r_wave2).abs() / 0.16)).clamp(0.0, 1.0).powi(2);
                let ray = 0.65 + 0.35 * (theta * 7.0 + phase * 1.6).sin();
                let shell_col = mix3([0.52, 0.22, 1.0], [0.18, 0.96, 0.86], ray);
                a = add3(a, scale3(shell_col, band * 0.92 * env2));

                let glint_p = (loc * 3.0 - phase * 1.4 + fidx as f32 * 0.4).rem_euclid(1.0);
                let glint = (1.0 - (glint_p - 0.5).abs() * 2.0).powi(5) * band * env2;
                a = add3(a, scale3([0.96, 0.92, 1.0], glint * 0.85));
            }

            // Wave 3: gossamer planetary nebula expansion
            if w3_u > 0.001 {
                let env3 = smoothstep(0.0, 0.22, w3_u) * (1.0 - 0.35 * w3_u);
                let ring = (1.0 - ((r - r_wave3 * 0.82).abs() / 0.28)).clamp(0.0, 1.0);
                let tex = fbm2(pos[0] * 3.4 + phase * 0.05, pos[1] * 3.4 - phase * 0.04);
                let neb_col = palette_sample(
                    &[
                        [0.18, 0.92, 0.76],
                        [0.26, 0.68, 1.00],
                        [0.88, 0.48, 0.86],
                        [1.00, 0.78, 0.60],
                    ],
                    tex,
                );
                a = add3(a, scale3(neb_col, ring * (0.45 + 0.55 * tex) * 0.85 * env3));
            }
            col = add3(col, scale3(a, w[3]));
        }

        // Act V: Starlight Afterglow (fully C∞ periodic across wrap!)
        if w[4] > 0.001 {
            let mut a = [0.016, 0.020, 0.062];
            let veil = periodic_fbm(pos[0] * 2.5 - pos[1] * 0.5, pos[1] * 2.5, phase, d, 2, 1.25);
            let curtain = smoothstep(0.32, 0.82, veil);
            let veil_col = mix3([0.14, 0.78, 0.76], [0.46, 0.24, 0.82], smoothstep(0.15, 0.85, pos[1]));
            a = add3(a, scale3(veil_col, curtain * 0.68));

            let sh = hash1(i, 0x1357_9BDF);
            if sh > 0.58 {
                let k_cyc = 18 + ((sh * 37.0) as i32);
                let ang = loop_angle(phase, d, k_cyc) + sh * TAU;
                let tw = (0.5 + 0.5 * ang.sin()).powi(4);
                a = add3(a, scale3([0.92, 0.97, 1.0], tw * 0.88));
            }
            col = add3(col, scale3(a, w[4]));
        }

        out.push(finalize_led(col, params.hue_shift, bright));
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
    out.clear();
    out.reserve(n);

    let u1 = act_progress(&meta.acts[1], phase);

    // Precompute Act III 4 bioluminescent jellyfish
    let jellies = [
        (
            [
                0.26 + 0.22 * (phase * 0.16 + 0.3).sin(),
                0.38 + 0.24 * (phase * 0.11 + 1.1).cos(),
            ],
            0.5 + 0.5 * (phase * 1.15 + 0.2).sin(),
            [0.14, 0.96, 0.92],
            [0.44, 0.34, 1.00],
        ),
        (
            [
                0.68 + 0.20 * (phase * 0.14 + 2.2).cos(),
                0.52 + 0.22 * (phase * 0.13 + 0.7).sin(),
            ],
            0.5 + 0.5 * (phase * 0.95 + 1.9).sin(),
            [0.32, 0.88, 1.00],
            [0.86, 0.34, 0.92],
        ),
        (
            [
                0.48 + 0.28 * (phase * 0.12 + 4.1).sin(),
                0.64 + 0.20 * (phase * 0.15 + 2.8).cos(),
            ],
            0.5 + 0.5 * (phase * 1.32 + 3.5).sin(),
            [0.24, 1.00, 0.76],
            [0.18, 0.58, 1.00],
        ),
        (
            [
                0.78 + 0.16 * (phase * 0.18 + 5.0).sin(),
                0.28 + 0.18 * (phase * 0.12 + 4.2).cos(),
            ],
            0.5 + 0.5 * (phase * 1.08 + 5.1).sin(),
            [0.54, 0.76, 1.00],
            [0.96, 0.42, 0.78],
        ),
    ];

    // Precompute Act IV bio-ripple centers
    let ripples = [
        ([0.28, 0.62], (phase * 0.22).rem_euclid(1.0)),
        ([0.74, 0.42], (phase * 0.22 + 0.36).rem_euclid(1.0)),
        ([0.50, 0.78], (phase * 0.22 + 0.71).rem_euclid(1.0)),
    ];

    for i in 0..n {
        let pos = rotate_pos(geom.norm_pos[i], params.angle);
        let loc = geom.local[i];
        let mut col = [0.0f32; 3];

        // Act I: Sunlit Shallows (fully C∞ periodic!)
        if w[0] > 0.001 {
            let depth = pos[1].clamp(0.0, 1.0);
            let water = mix3([0.06, 0.52, 0.68], [0.02, 0.14, 0.34], depth);
            let c1 = (pos[0] * 11.0 + pos[1] * 6.0 + loop_angle(phase, d, 14)).sin();
            let c2 = (pos[0] * 8.5 - pos[1] * 9.5 - loop_angle(phase, d, 11)).cos();
            let c3 = (pos[0] * 6.0 + pos[1] * 12.5 + loop_angle(phase, d, 9)).sin();
            let c4 = (pos[0] * 13.0 - pos[1] * 4.5 + loop_angle(phase, d, 17)).cos();
            let caustic = ((c1 + c2 + c3 + c4) * 0.25 * 0.5 + 0.5).powf(2.8);
            let surface_k = (1.0 - depth * 0.72).clamp(0.18, 1.0);

            // Swaying diagonal sunbeams
            let beam_x = pos[0] - pos[1] * 0.28;
            let beam = (0.5 + 0.5 * (beam_x * 9.0 + loop_angle(phase, d, 5)).sin()).powi(4)
                * (1.0 - depth * 0.65);

            let mut a = water;
            a = add3(a, scale3([0.36, 0.98, 0.94], caustic * surface_k * 0.95));
            a = add3(a, scale3([1.00, 0.94, 0.72], beam * 0.48));
            col = add3(col, scale3(a, w[0]));
        }

        // Act II: Pelagic Descent
        if w[1] > 0.001 {
            let surf_y = 0.55 - 0.52 * smoothstep(0.0, 0.85, u1);
            let top_glow = (1.0 - ((pos[1] - surf_y).max(0.0) / 0.45)).clamp(0.0, 1.0).powi(2)
                * (1.0 - 0.72 * u1);
            let current = fbm2(pos[0] * 2.8 - phase * 0.12, pos[1] * 3.8 + phase * 0.03);
            let mut a = mix3([0.015, 0.045, 0.16], [0.05, 0.34, 0.74], current * 0.78);
            a = add3(a, scale3([0.24, 0.82, 0.96], top_glow * 0.62));

            // Rising silvery-mint plankton motes
            let ph = hash1(i, 0x2468_ACE1);
            let rise = (pos[1] + phase * (0.14 + ph * 0.12) + ph).rem_euclid(1.0);
            let mote = (1.0 - (rise - 0.5).abs() * 2.0).powi(8) * smoothstep(0.55, 0.95, ph);
            a = add3(a, scale3([0.62, 0.98, 0.92], mote * 0.85));
            col = add3(col, scale3(a, w[1]));
        }

        // Act III: Bioluminescent Drift (midnight abyss + pulsing jellyfish)
        if w[2] > 0.001 {
            let mut a = [0.008, 0.022, 0.070];
            let mut near_jelly = 0.0f32;
            for &(jpos, pulse, bell_col, tent_col) in &jellies {
                let dx = pos[0] - jpos[0];
                let dy = pos[1] - jpos[1];
                let bell_r = 0.16 + 0.06 * pulse;
                let dist = (dx * dx + dy * dy).sqrt();
                if dist < bell_r * 1.4 {
                    let umbrella = (1.0 - dist / (bell_r * 1.4)).clamp(0.0, 1.0).powf(1.9);
                    let rim = (1.0 - ((dist - bell_r * 0.55).abs() / 0.075)).clamp(0.0, 1.0).powi(2);
                    let glow = (umbrella * 0.70 + rim * 0.65) * (0.45 + 0.55 * pulse);
                    a = add3(a, scale3(bell_col, glow));
                    near_jelly = near_jelly.max(umbrella);
                }
                // Trailing tentacles drifting below (+y) the bell
                if dy > 0.0 && dy < 0.34 {
                    let sway = (dy * 16.0 - phase * 2.6 + jpos[0] * 10.0).sin() * 0.035;
                    let tx = (dx - sway).abs();
                    if tx < 0.09 {
                        let tk = (1.0 - tx / 0.09).powi(2) * (1.0 - dy / 0.34) * (0.45 + 0.55 * pulse);
                        a = add3(a, scale3(tent_col, tk * 0.78));
                    }
                }
            }
            // Comb-jelly ciliary iridescence along fan rings when a jellyfish passes nearby
            if near_jelly > 0.08 {
                let cilia = (0.5 + 0.5 * (loc * TAU * 4.0 - phase * 4.5).sin()).powi(3);
                a = add3(a, scale3([0.55, 1.0, 0.94], cilia * near_jelly * 0.65));
            }
            col = add3(col, scale3(a, w[2]));
        }

        // Act IV: Abyssal Bloom (sweeping dinoflagellate tides & bio-ripples)
        if w[3] > 0.001 {
            let tide_wave = fbm2(pos[0] * 3.0 - phase * 0.22, pos[1] * 2.6 + phase * 0.07);
            let crest = (0.5 + 0.5 * (pos[0] * 6.5 - phase * 1.15 + tide_wave * 3.2).sin()).powf(2.0);
            let tide_col = palette_sample(
                &[
                    [0.01, 0.05, 0.16],
                    [0.06, 0.42, 0.88],
                    [0.10, 0.94, 0.84],
                    [0.54, 1.00, 0.86],
                ],
                crest * 0.75 + tide_wave * 0.25,
            );
            let mut a = tide_col;
            for &(rc, rp) in &ripples {
                let dx = pos[0] - rc[0];
                let dy = pos[1] - rc[1];
                let dist = (dx * dx + dy * dy).sqrt();
                let rad = rp * 0.88;
                let ring = (1.0 - ((dist - rad).abs() / 0.11)).clamp(0.0, 1.0).powi(2) * (1.0 - rp);
                let rcol = mix3([0.48, 0.24, 1.0], [0.24, 1.0, 0.90], ring);
                a = add3(a, scale3(rcol, ring * 0.95));
            }
            col = add3(col, scale3(a, w[3]));
        }

        // Act V: Rising Current (fully C∞ periodic!)
        if w[4] > 0.001 {
            let depth = pos[1].clamp(0.0, 1.0);
            let up_swirl = periodic_fbm(pos[0] * 2.8, pos[1] * 2.8, phase, d, 3, 1.3);
            let mut a = mix3([0.05, 0.42, 0.64], [0.02, 0.12, 0.30], depth);
            a = add3(a, scale3([0.16, 0.76, 0.86], up_swirl * (1.0 - depth * 0.55) * 0.58));

            // Periodic rising pearl-aqua bubble streams
            for b in 0..5 {
                let bf = b as f32;
                let bx = 0.14 + bf * 0.18 + 0.04 * (loop_angle(phase, d, 6 + b) + bf).sin();
                let by = 1.0 - ((phase / d) * (10.0 + bf * 2.0) + bf * 0.23).rem_euclid(1.0);
                let dist = ((pos[0] - bx).powi(2) + (pos[1] - by).powi(2)).sqrt();
                let bub = (1.0 - dist / 0.15).clamp(0.0, 1.0).powf(2.4);
                a = add3(a, scale3([0.74, 0.98, 1.0], bub * 0.75));
            }
            col = add3(col, scale3(a, w[4]));
        }

        out.push(finalize_led(col, params.hue_shift, bright));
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
    let meta = &TEMPEST_NOCTURNE_META;
    let d = meta.duration_s;
    let phase = t.rem_euclid(d as f64) as f32;
    let w = circular_act_weights(meta, phase, 12.0);
    let n = geom.len();
    out.clear();
    out.reserve(n);

    // Precompute active lightning bolts for Act III
    let mut active_bolts: [Option<(usize, f32, f32, f32)>; 7] = [None; 7];
    let mut active_bolt_count = 0usize;
    if w[2] > 0.001 {
        for (bi, spec) in TEMPEST_BOLTS.iter().enumerate() {
            let dt = phase - spec.t_start;
            if (0.0..=2.6).contains(&dt) {
                let (bk, gk) = bolt_envelope(dt);
                active_bolts[active_bolt_count] = Some((bi, dt, bk, gk));
                active_bolt_count += 1;
            }
        }
    }

    let u3 = act_progress(&meta.acts[3], phase);

    for i in 0..n {
        let pos = rotate_pos(geom.norm_pos[i], params.angle);
        let fidx = geom.fan_index[i];
        let mut col = [0.0f32; 3];

        // Act I: Golden Dusk (fully C∞ periodic!)
        if w[0] > 0.001 {
            let y = pos[1].clamp(0.0, 1.0);
            let dusk = palette_sample(
                &[
                    [0.10, 0.09, 0.28], // twilight indigo top
                    [0.42, 0.22, 0.52], // dusky lavender
                    [0.92, 0.36, 0.44], // rose horizon
                    [1.00, 0.62, 0.24], // molten amber-apricot bottom
                ],
                y,
            );
            let cloud = periodic_fbm(pos[0] * 2.4, pos[1] * 2.8, phase, d, 3, 1.25);
            let warm_edge = smoothstep(0.46, 0.84, cloud) * (0.30 + 0.70 * y);
            let mut a = scale3(dusk, 0.78);
            a = add3(a, scale3([1.00, 0.76, 0.40], warm_edge * 0.48));
            col = add3(col, scale3(a, w[0]));
        }

        // Act II: Gathering Squall
        if w[1] > 0.001 {
            let cloud = fbm2(pos[0] * 3.1 - phase * 0.22, pos[1] * 2.4 + phase * 0.04);
            let squall = palette_sample(
                &[
                    [0.025, 0.032, 0.085],
                    [0.08, 0.14, 0.28],
                    [0.18, 0.22, 0.42],
                    [0.24, 0.40, 0.54],
                ],
                cloud,
            );
            let mut a = squall;

            // Distant heat-lightning murmurs staggered across fan hubs
            let hub_phase = (phase * 0.58 + fidx as f32 * 0.37).rem_euclid(1.0);
            let murmur = (-((hub_phase - 0.18) / 0.065).powi(2)).exp()
                + (-((hub_phase - 0.28) / 0.045).powi(2)).exp() * 0.65;
            a = add3(a, scale3([0.66, 0.64, 0.98], murmur * 0.42 * cloud));
            col = add3(col, scale3(a, w[1]));
        }

        // Act III: Electric Tempest (slanted rain + forked multi-stroke lightning + thunder ripples)
        if w[2] > 0.001 {
            let cloud = fbm2(pos[0] * 3.2 - phase * 0.32, pos[1] * 2.6 + phase * 0.06);
            let mut a = mix3([0.012, 0.018, 0.058], [0.06, 0.11, 0.24], cloud);

            // Slanted silver-cyan rain streaks
            let slant_x = pos[0] * 14.0 - pos[1] * 4.5;
            let lane = slant_x.floor() as i32;
            let lane_u = slant_x.rem_euclid(1.0);
            let lane_h = hash2(lane, 17);
            let drop_y = (pos[1] - phase * (0.95 + lane_h * 0.55) + lane_h * 3.0).rem_euclid(1.0);
            let streak = (1.0 - (lane_u - 0.5).abs() * 2.0).clamp(0.0, 1.0).powi(3)
                * smoothstep(0.65, 0.98, drop_y);
            a = add3(a, scale3([0.46, 0.78, 0.98], streak * 0.42));

            // Multi-stroke forked lightning & thunder shock-ripples
            for slot in active_bolts.iter().take(active_bolt_count) {
                if let Some((bi, dt, bk, gk)) = *slot {
                    let spec = &TEMPEST_BOLTS[bi];
                    let y = pos[1];
                    let jag = (y * 15.0 + spec.seed).sin() * 0.045
                        + (y * 31.0 - spec.seed * 1.7).cos() * 0.022;
                    let main_x = spec.x_top + spec.drift * y + jag;
                    let d_main = (pos[0] - main_x).abs();
                    let core = (1.0 - d_main / 0.065).clamp(0.0, 1.0).powf(2.4);
                    let halo = (1.0 - d_main / 0.26).clamp(0.0, 1.0).powi(2);

                    // Fork branch splitting off below y = 0.38
                    let fork_k = if y > 0.38 {
                        let fork_x = main_x + (y - 0.38) * (if bi.is_multiple_of(2) { 0.34 } else { -0.34 });
                        let d_fork = (pos[0] - fork_x).abs();
                        (1.0 - d_fork / 0.055).clamp(0.0, 1.0).powi(2) * 0.78
                    } else {
                        0.0
                    };

                    a = add3(a, scale3([0.96, 0.97, 1.00], (core + fork_k) * bk * 1.25));
                    a = add3(a, scale3([0.52, 0.62, 1.00], halo * gk * 0.78));
                    a = add3(a, scale3([0.22, 0.44, 0.85], gk * 0.18));

                    // Expanding circular thunder shock-ripple after peak strike
                    if dt > 0.14 {
                        let imp_x = spec.x_top + spec.drift * 0.55;
                        let r = ((pos[0] - imp_x).powi(2) + (pos[1] - 0.55).powi(2)).sqrt();
                        let wave_r = (dt - 0.14) * 0.68;
                        let rip = (1.0 - ((r - wave_r).abs() / 0.10)).clamp(0.0, 1.0).powi(2)
                            * (-(dt - 0.14) * 1.35).exp();
                        a = add3(a, scale3([0.24, 0.64, 1.0], rip * 0.85));
                    }
                }
            }
            col = add3(col, scale3(a, w[2]));
        }

        // Act IV: Silver Cloudbreak
        if w[3] > 0.001 {
            let parting = smoothstep(0.0, 0.9, u3);
            let cloud = fbm2(pos[0] * 2.4 - phase * 0.10, pos[1] * 2.4 + phase * 0.03);
            let moon_beam = (1.0 - pos[1] * 0.75).clamp(0.0, 1.0)
                * (0.45 + 0.55 * (pos[0] * 4.5 - phase * 0.25).sin().powi(2))
                * (0.35 + 0.65 * parting);
            let mut a = mix3([0.025, 0.045, 0.12], [0.12, 0.36, 0.48], cloud * 0.82);
            a = add3(a, scale3([0.74, 0.88, 1.00], moon_beam * 0.68));

            // Scattered receding silver droplets
            let dh = hash1(i, 0x7711_3399);
            if dh > 0.74 {
                let drop = (pos[1] - phase * 0.62 + dh * 5.0).rem_euclid(1.0);
                let glint = smoothstep(0.84, 0.99, drop) * (1.0 - 0.65 * parting);
                a = add3(a, scale3([0.82, 0.94, 1.0], glint * 0.65));
            }
            col = add3(col, scale3(a, w[3]));
        }

        // Act V: Dawn Horizon (fully C∞ periodic!)
        if w[4] > 0.001 {
            let y = pos[1].clamp(0.0, 1.0);
            let horizon = palette_sample(
                &[
                    [0.035, 0.042, 0.14], // starlit indigo zenith
                    [0.14, 0.12, 0.34],   // twilight violet
                    [0.58, 0.26, 0.48],   // rose-violet mid
                    [0.98, 0.56, 0.32],   // glowing peach-amber horizon
                ],
                y,
            );
            let drift = periodic_fbm(pos[0] * 2.2, pos[1] * 2.2, phase, d, 2, 1.2);
            let mut a = scale3(horizon, 0.72 + 0.22 * drift);

            let sh = hash1(i, 0x99AA_BBCC);
            if sh > 0.66 && y < 0.62 {
                let k_cyc = 16 + ((sh * 30.0) as i32);
                let tw = (0.5 + 0.5 * (loop_angle(phase, d, k_cyc) + sh * TAU).sin()).powi(4);
                a = add3(a, scale3([0.92, 0.95, 1.0], tw * (1.0 - y / 0.62) * 0.85));
            }
            col = add3(col, scale3(a, w[4]));
        }

        out.push(finalize_led(col, params.hue_shift, bright));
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
    out.clear();
    out.reserve(n);

    // Precompute Act IV Total Eclipse lunar trajectory + diamond-ring flash
    let u3 = act_progress(&meta.acts[3], phase);
    // Smoothly linger near center (0.50, 0.48) during totality
    let eased_x = 0.08 + 0.84 * (0.55 * u3 + 0.45 * smootherstep(0.0, 1.0, u3));
    let moon_x = eased_x + (0.50 - eased_x) * (1.0 - ((u3 - 0.50) / 0.26).abs()).clamp(0.0, 1.0).powi(2) * 0.55;
    let moon_y = 0.48 - 0.06 * (u3 * PI).sin();
    let moon_r = 0.24 + 0.05 * (u3 * PI).sin();
    let diamond_burst = (-((u3 - 0.62) / 0.075).powi(2)).exp();
    let diamond_pos = [moon_x + moon_r * 0.94, moon_y - moon_r * 0.22];

    for i in 0..n {
        let pos = rotate_pos(geom.norm_pos[i], params.angle);
        let loc = geom.local[i];
        let fidx = geom.fan_index[i];
        let mut col = [0.0f32; 3];

        // Act I: Obsidian Embers (fully C∞ periodic!)
        if w[0] > 0.001 {
            let vein = periodic_fbm(pos[0] * 3.4, pos[1] * 3.4, phase, d, 3, 1.35);
            let crack = smoothstep(0.46, 0.82, vein);
            let breath = 0.72 + 0.28 * (loop_angle(phase, d, 8) + pos[0] * 2.0).sin();
            let mut a = [0.042, 0.007, 0.004];
            let magma = mix3([0.62, 0.08, 0.02], [1.00, 0.42, 0.06], crack);
            a = add3(a, scale3(magma, crack * breath * 0.88));

            // Periodic rising golden sparks
            let sh = hash1(i, 0xFACE_B00C);
            if sh > 0.66 {
                let cycles = 10 + ((sh * 12.0) as i32);
                let rise = (pos[1] + (phase / d) * cycles as f32 + sh).rem_euclid(1.0);
                let spark = (1.0 - (rise - 0.5).abs() * 2.0).powi(6);
                a = add3(a, scale3([1.00, 0.78, 0.28], spark * 0.92));
            }
            col = add3(col, scale3(a, w[0]));
        }

        // Act II: Kiln Ignition
        if w[1] > 0.001 {
            let conv = fbm2(pos[0] * 3.2 + (pos[1] * 4.0 - phase * 0.45).sin() * 0.35, pos[1] * 3.0 + phase * 0.36);
            let flame = palette_sample(
                &[
                    [0.12, 0.015, 0.008],
                    [0.68, 0.08, 0.03],
                    [0.98, 0.36, 0.04],
                    [1.00, 0.74, 0.16],
                ],
                (conv * 0.78 + (1.0 - pos[1]) * 0.26).clamp(0.0, 1.0),
            );
            let mut a = flame;

            // Spiraling flame tongues along fan rings
            let head = (phase * 0.46 + fidx as f32 * 0.27).rem_euclid(1.0);
            let tongue = (1.0 - ring_dist(loc, head) / 0.28).clamp(0.0, 1.0).powf(2.0);
            a = add3(a, scale3([1.00, 0.82, 0.34], tongue * 0.55));
            col = add3(col, scale3(a, w[1]));
        }

        // Act III: Coronal Prominence
        if w[2] > 0.001 {
            let wx = fbm2(pos[0] * 4.2 + phase * 0.18, pos[1] * 4.2 - phase * 0.14);
            let gran = fbm2(
                pos[0] * 4.8 + (wx - 0.5) * 1.4,
                pos[1] * 4.8 - phase * 0.22 + (wx - 0.5) * 1.4,
            );
            let mut a = palette_sample(
                &[
                    [0.26, 0.02, 0.01],
                    [0.88, 0.18, 0.03],
                    [1.00, 0.58, 0.08],
                    [1.00, 0.94, 0.62],
                ],
                gran,
            );

            // Sweeping curved magnetic prominence arch across the rig
            let arch_y = 0.52 - 0.26 * ((pos[0] * PI).sin()) + 0.08 * (pos[0] * 6.0 - phase * 1.4).sin();
            let d_arch = (pos[1] - arch_y).abs();
            let arch_k = (1.0 - d_arch / 0.12).clamp(0.0, 1.0).powi(2);
            let surge = 0.55 + 0.45 * (pos[0] * 5.0 - phase * 2.1).sin();
            a = add3(a, scale3([1.00, 0.90, 0.58], arch_k * surge * 0.85));

            // Synchronized fiery plasma vortices on fan rings
            let v_head = (phase * 0.72 + fidx as f32 * 0.33).rem_euclid(1.0);
            let vortex = (1.0 - ring_dist(loc, v_head) / 0.22).clamp(0.0, 1.0).powi(2);
            a = add3(a, scale3([1.00, 0.96, 0.78], vortex * 0.62));
            col = add3(col, scale3(a, w[2]));
        }

        // Act IV: Total Eclipse (dark lunar umbra + blazing corona + diamond ring!)
        if w[3] > 0.001 {
            let dx = pos[0] - moon_x;
            let dy = pos[1] - moon_y;
            let dist = (dx * dx + dy * dy).sqrt();
            let ang = dy.atan2(dx);

            // Outer solar glow dimmed heavily during totality
            let totality = (1.0 - ((u3 - 0.50) / 0.34).abs()).clamp(0.0, 1.0);
            let outer_sun = (1.0 - dist / 0.85).clamp(0.0, 1.0).powf(1.8) * (0.28 + 0.58 * (1.0 - totality));
            let mut a = mix3(
                [0.014, 0.010, 0.028],
                [0.92, 0.44, 0.10],
                outer_sun,
            );

            // Ghostly radial coronal streamers
            let streamer = (0.5 + 0.5 * (ang * 6.0 + phase * 0.7).sin()).powi(2)
                * (0.6 + 0.4 * (ang * 11.0 - phase * 1.1).cos());
            let corona_band = (1.0 - ((dist - moon_r).abs() / 0.11)).clamp(0.0, 1.0).powf(1.8);
            let outer_corona = smoothstep(moon_r * 0.92, moon_r * 1.04, dist)
                * (1.0 - ((dist - moon_r) / 0.36).clamp(0.0, 1.0)).powi(2)
                * streamer;

            // Stark near-black lunar umbra inside moon_r
            let umbra = 1.0 - smoothstep(moon_r * 0.82, moon_r * 1.02, dist);
            a = mix3(a, [0.006, 0.005, 0.014], umbra);

            // Razor-sharp pearl-white / champagne-gold / coronal-blue rim
            a = add3(a, scale3([1.00, 0.92, 0.72], corona_band * 1.12));
            a = add3(a, scale3([0.62, 0.82, 1.00], outer_corona * 0.72 * (0.4 + 0.6 * totality)));

            // Diamond ring burst on eastern limb
            if diamond_burst > 0.01 {
                let d_dia = ((pos[0] - diamond_pos[0]).powi(2) + (pos[1] - diamond_pos[1]).powi(2)).sqrt();
                let flare = (1.0 - d_dia / 0.34).clamp(0.0, 1.0).powf(2.2) * diamond_burst;
                a = add3(a, scale3([1.00, 0.97, 0.88], flare * 1.45));
            }

            // Subtle shimmering corona whisper around fan rims
            let rim_arc = (0.5 + 0.5 * (loc * TAU * 2.0 + phase * 1.2).sin()).powi(4) * (1.0 - umbra * 0.7);
            a = add3(a, scale3([0.96, 0.86, 0.66], rim_arc * 0.32 * totality));
            col = add3(col, scale3(a, w[3]));
        }

        // Act V: Cooling Forge (fully C∞ periodic!)
        if w[4] > 0.001 {
            let vein = periodic_fbm(pos[0] * 3.0, pos[1] * 3.0, phase, d, 2, 1.25);
            let glow = smoothstep(0.30, 0.82, vein);
            let mut a = [0.048, 0.010, 0.010];
            let bronze = palette_sample(
                &[
                    [0.34, 0.05, 0.06], // deep claret
                    [0.78, 0.24, 0.12], // copper-rose
                    [0.96, 0.56, 0.22], // liquid bronze
                ],
                glow,
            );
            a = add3(a, scale3(bronze, 0.72));
            col = add3(col, scale3(a, w[4]));
        }

        out.push(finalize_led(col, params.hue_shift, bright));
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
