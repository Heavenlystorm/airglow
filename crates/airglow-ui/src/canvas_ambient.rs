//! Cached dithered atmospheric backdrop (`build_backdrop_handle`), lightweight animated bokeh
//! & sparse grid overlay (`BackdropMotesCanvas`), crisp anti-aliased geometric vector UI icons
//! (`UiIcon` + `icon_canvas`), ambient bioluminescent Firefly particles, and 24-band luminous
//! audio spectrum visualizer.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;
use std::time::Instant;

use airglow_core::config::{DesignId, DesignPalette};
use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::Tree;
use iced::advanced::{Renderer as _, Widget, renderer};
use iced::mouse;
use iced::widget::canvas::{
    self, Fill, Frame, Geometry, Gradient, LineCap, LineJoin, Path, Stroke, gradient, path::Arc,
};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

use crate::theme::{rgb, rgba};

pub(crate) const BACKDROP_W: u32 = 320;
pub(crate) const BACKDROP_H: u32 = 180;

/// Bayer 4×4 ordered dither biases scaled to `u8.8` fixed point (`(b + 0.5) / 16 * 256`),
/// baking the `+0.5` rounding offset in so sRGB quantization needs zero `.round()` libcalls.
const BAYER_DITHER_U16: [[u16; 4]; 4] = [
    [8, 136, 40, 168],
    [200, 72, 232, 104],
    [56, 184, 24, 152],
    [248, 120, 216, 88],
];

fn srgb_to_linear_ch(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_ch(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// 8192-step `u8.8` fixed-point `linear_to_srgb(c) * 255 * 256` LUT (16 KB, L1-resident;
/// worst-case error <= 0.20 LSB near black, <= 0.065 LSB above 0.00313).
fn linear_to_srgb_u16_lut() -> &'static [u16; 8193] {
    static LUT: OnceLock<[u16; 8193]> = OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0u16; 8193];
        for (i, slot) in t.iter_mut().enumerate() {
            let c = i as f32 / 8192.0;
            *slot = (linear_to_srgb_ch(c) * (255.0 * 256.0)).round() as u16;
        }
        t
    })
}

#[inline(always)]
fn fmadd(a: f32, b: f32, c: f32) -> f32 {
    a * b + c
}

/// Branchless, `.round()`-free linear-to-sRGB conversion with Bayer ordered dithering.
/// `lut[idx] <= 65280` and `dither_u16 <= 248`, so `sum <= 65528 <= u16::MAX` and `>> 8 <= 255`.
/// Uses NaN-suppressing `.max(0.0).min(8192.0)` rather than `.clamp()` so LLVM proves
/// the float is non-NaN and in `[0, 8192]` without saturating-cast NaN guards.
#[allow(clippy::manual_clamp)]
#[inline(always)]
fn linear_to_srgb_dithered_u8(lin: f32, dither_u16: u16, lut: &[u16; 8193]) -> u8 {
    let idx = (lin * 8192.0 + 0.5).max(0.0).min(8192.0) as usize;
    ((lut[idx.min(8192)] + dither_u16) >> 8) as u8
}

struct AuroraTables {
    top: [f32; 3],
    bot: [f32; 3],
    col2: [f32; 3],
    col3: [f32; 3],
    ex: [[f32; BACKDROP_W as usize]; 4],
    ey: [[f32; BACKDROP_H as usize]; 4],
}

fn aurora_tables() -> &'static AuroraTables {
    static TABLES: OnceLock<AuroraTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        const W: usize = BACKDROP_W as usize;
        const H: usize = BACKDROP_H as usize;
        let aspect = W as f32 / H as f32;
        let inv_w = 1.0 / (W.saturating_sub(1).max(1) as f32);
        let inv_h = 1.0 / (H.saturating_sub(1).max(1) as f32);
        let field_geom: [(f32, f32, f32, f32); 4] = [
            // Keep the live colour around the top edge, away from instrument labels.
            (0.50, -0.02, 0.26, 0.048),
            (0.80, -0.08, 0.24, 0.026),
            (0.32, 1.16, 0.26, 0.006),
            (0.93, 1.00, 0.38, 0.012),
        ];
        let mut ex = [[0.0f32; W]; 4];
        let mut ey = [[0.0f32; H]; 4];
        for (f_idx, &(cx, cy, sigma, a)) in field_geom.iter().enumerate() {
            let neg_inv_2s2 = -1.0 / (2.0 * sigma * sigma);
            for (x, slot) in ex[f_idx].iter_mut().enumerate() {
                let dx = (x as f32 * inv_w - cx) * aspect;
                *slot = (dx * dx * neg_inv_2s2).exp();
            }
            for (y, slot) in ey[f_idx].iter_mut().enumerate() {
                let dy = y as f32 * inv_h - cy;
                *slot = a * (dy * dy * neg_inv_2s2).exp();
            }
        }
        AuroraTables {
            top: hex_to_linear(0x0c0e13),
            bot: hex_to_linear(0x08090c),
            col2: hex_to_linear(0x1fc8b0),
            col3: hex_to_linear(0x3b2a9e),
            ex,
            ey,
        }
    })
}

/// Precomputed per-row tight X spans and contiguous exact `(bell^2, sqrt(f))` profiles for the
/// 3 shared backdrop nebulae (`(0.83, 0.14, r=0.92)`, `(0.15, 0.87, r=0.88)`, `(0.48, -0.06, r=0.70)`).
/// Streaming contiguous `f32` slices eliminates all per-pixel `sqrt()` calls and random LUT gathers,
/// allowing LLVM to auto-vectorize every nebula pass with exact IEEE float precision.
struct NebulaGeometryTables {
    /// `[0.0, 1.0, ..., BACKDROP_W - 1]` for loop-carried-dep-free SIMD gradient evaluation.
    x_f32: [f32; BACKDROP_W as usize],
    /// `(x0, x1_excl, data_offset)` per `(nebula, row)`.
    spans: [[(u16, u16, u32); BACKDROP_H as usize]; 3],
    bell2: Vec<f32>,
    f_sqrt: Vec<f32>,
}

fn nebula_geometry_tables() -> &'static NebulaGeometryTables {
    static TABLES: OnceLock<NebulaGeometryTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        const W: usize = BACKDROP_W as usize;
        const H: usize = BACKDROP_H as usize;
        let aspect = W as f32 / H as f32;
        let inv_w = 1.0 / (W.saturating_sub(1).max(1) as f32);
        let inv_h = 1.0 / (H.saturating_sub(1).max(1) as f32);
        let specs: [(f32, f32, f32); 3] = [
            (0.83, 0.14, 0.92),
            (0.15, 0.87, 0.88),
            (0.48, -0.06, 0.70),
        ];
        let mut x_f32 = [0.0f32; W];
        for (x, slot) in x_f32.iter_mut().enumerate() {
            *slot = x as f32;
        }
        let mut spans = [[(0u16, 0u16, 0u32); H]; 3];
        let mut bell2 = Vec::with_capacity(68_000);
        let mut f_sqrt = Vec::with_capacity(68_000);
        for (n_idx, &(cx, cy, radius)) in specs.iter().enumerate() {
            let r2 = radius * radius;
            let inv_r = 1.0 / radius;
            let mut dx_sq = [0.0f32; W];
            for (x, slot) in dx_sq.iter_mut().enumerate() {
                let dx = (x as f32 * inv_w - cx) * aspect;
                *slot = dx * dx;
            }
            for (y, span_slot) in spans[n_idx].iter_mut().enumerate() {
                let dy = y as f32 * inv_h - cy;
                let dy2 = dy * dy;
                if dy2 >= r2 {
                    continue;
                }
                let mut lo = W;
                let mut hi = 0usize;
                for (x, &dx2) in dx_sq.iter().enumerate() {
                    if dx2 + dy2 < r2 {
                        if lo == W {
                            lo = x;
                        }
                        hi = x + 1;
                    }
                }
                if lo < hi {
                    let offset = bell2.len() as u32;
                    *span_slot = (lo as u16, hi as u16, offset);
                    for &dx2 in &dx_sq[lo..hi] {
                        let f = ((dx2 + dy2).sqrt() * inv_r).min(1.0);
                        let bell = 0.5 * (1.0 + (f * PI).cos());
                        bell2.push(bell * bell);
                        f_sqrt.push(f.sqrt());
                    }
                }
            }
        }
        NebulaGeometryTables {
            x_f32,
            spans,
            bell2,
            f_sqrt,
        }
    })
}

/// Packs one 320-pixel scanline of linear RGB SOA buffers into Bayer-dithered RGBA8 bytes
/// using SIMD-vectorizable `f32 -> u32` LUT index conversion followed by 4-pixel unrolled packing.
#[allow(clippy::manual_clamp)]
#[inline(always)]
fn pack_scanline_srgb_bayer(
    row: &mut [u8],
    row_r: &[f32; BACKDROP_W as usize],
    row_g: &[f32; BACKDROP_W as usize],
    row_b: &[f32; BACKDROP_W as usize],
    y: usize,
    srgb_lut: &[u16; 8193],
) {
    const W: usize = BACKDROP_W as usize;
    let mut idx_r = [0u32; W];
    let mut idx_g = [0u32; W];
    let mut idx_b = [0u32; W];
    for (dst, &v) in idx_r.iter_mut().zip(row_r.iter()) {
        *dst = fmadd(v, 8192.0, 0.5).max(0.0).min(8192.0) as u32;
    }
    for (dst, &v) in idx_g.iter_mut().zip(row_g.iter()) {
        *dst = fmadd(v, 8192.0, 0.5).max(0.0).min(8192.0) as u32;
    }
    for (dst, &v) in idx_b.iter_mut().zip(row_b.iter()) {
        *dst = fmadd(v, 8192.0, 0.5).max(0.0).min(8192.0) as u32;
    }

    let [d0, d1, d2, d3] = BAYER_DITHER_U16[y & 3];
    for (px16, ((ir, ig), ib)) in row
        .as_chunks_mut::<16>()
        .0
        .iter_mut()
        .zip(
            idx_r
                .as_chunks::<4>()
                .0
                .iter()
                .zip(idx_g.as_chunks::<4>().0.iter())
                .zip(idx_b.as_chunks::<4>().0.iter()),
        )
    {
        px16[0] = ((srgb_lut[(ir[0] as usize).min(8192)] + d0) >> 8) as u8;
        px16[1] = ((srgb_lut[(ig[0] as usize).min(8192)] + d0) >> 8) as u8;
        px16[2] = ((srgb_lut[(ib[0] as usize).min(8192)] + d0) >> 8) as u8;
        px16[3] = 255;

        px16[4] = ((srgb_lut[(ir[1] as usize).min(8192)] + d1) >> 8) as u8;
        px16[5] = ((srgb_lut[(ig[1] as usize).min(8192)] + d1) >> 8) as u8;
        px16[6] = ((srgb_lut[(ib[1] as usize).min(8192)] + d1) >> 8) as u8;
        px16[7] = 255;

        px16[8] = ((srgb_lut[(ir[2] as usize).min(8192)] + d2) >> 8) as u8;
        px16[9] = ((srgb_lut[(ig[2] as usize).min(8192)] + d2) >> 8) as u8;
        px16[10] = ((srgb_lut[(ib[2] as usize).min(8192)] + d2) >> 8) as u8;
        px16[11] = 255;

        px16[12] = ((srgb_lut[(ir[3] as usize).min(8192)] + d3) >> 8) as u8;
        px16[13] = ((srgb_lut[(ig[3] as usize).min(8192)] + d3) >> 8) as u8;
        px16[14] = ((srgb_lut[(ib[3] as usize).min(8192)] + d3) >> 8) as u8;
        px16[15] = 255;
    }
}

fn color_to_linear(c: Color) -> [f32; 3] {
    [
        srgb_to_linear_ch(c.r),
        srgb_to_linear_ch(c.g),
        srgb_to_linear_ch(c.b),
    ]
}

fn hex_to_linear(hex: u32) -> [f32; 3] {
    let r = ((hex >> 16) & 0xff) as f32 / 255.0;
    let g = ((hex >> 8) & 0xff) as f32 / 255.0;
    let b = (hex & 0xff) as f32 / 255.0;
    [
        srgb_to_linear_ch(r),
        srgb_to_linear_ch(g),
        srgb_to_linear_ch(b),
    ]
}

fn mix_lin(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn is_firefly_palette(p: DesignPalette) -> bool {
    p.ground == 0x221d30 || p.radius_panel >= 15.0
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
        let hi = mix_color(base, Color::WHITE, 0.28);
        (base, hi)
    } else {
        (rgb(p.brass), rgb(p.brass_hi))
    }
}

fn fill_bokeh_halo(
    frame: &mut Frame,
    center: Point,
    max_r: f32,
    color: Color,
    peak_alpha: f32,
    steps: usize,
) {
    if max_r <= 0.4 || peak_alpha <= 0.002 {
        return;
    }
    let n = steps.max(2);
    for i in (0..n).rev() {
        let f = (i + 1) as f32 / n as f32;
        let r = max_r * f;
        let falloff = (1.26 - f * 0.88).max(0.12);
        let a = ((peak_alpha / n as f32) * falloff * 1.42).clamp(0.0, 0.68);
        frame.fill(&Path::circle(center, r), Color { a, ..color });
    }
}

// ---------------------------------------------------------------------------
// 1. Cached Dithered Backdrop (`build_backdrop_handle`) & Motes (`BackdropMotesCanvas`)
// ---------------------------------------------------------------------------

struct NebulaColor {
    inner: [f32; 3],
    delta: [f32; 3],
    alpha: f32,
}

fn hue_shift(c: Color, degrees: f32) -> Color {
    let (r, g, b) = (c.r, c.g, c.b);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-5 {
        return c;
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let mut h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    h = (h + degrees / 360.0).rem_euclid(1.0);
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p2 = 2.0 * l - q;
    let ch = |mut t: f32| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p2 + (q - p2) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p2 + (q - p2) * (2.0 / 3.0 - t) * 6.0
        } else {
            p2
        }
    };
    Color::from_rgb(ch(h + 1.0 / 3.0), ch(h), ch(h - 1.0 / 3.0))
}

/// Aurora's backdrop: a near-black sky with large, soft colour fields. The main field takes
/// the live accent (the colour your rig is showing), a second one an analogous hue, plus a
/// cool glacier glow and a deep indigo floor. Frosted panels sit on top, so this is what the
/// "glass" appears to blur.
#[inline(always)]
fn fill_aurora_rgba(
    pixels: &mut [u8],
    tbl: &AuroraTables,
    cols: &[[f32; 3]; 4],
    srgb_lut: &[u16; 8193],
) {
    const W: usize = BACKDROP_W as usize;
    const H: usize = BACKDROP_H as usize;
    let inv_h = 1.0 / (H.saturating_sub(1).max(1) as f32);
    let ex0 = &tbl.ex[0];
    let ex1 = &tbl.ex[1];
    let ex2 = &tbl.ex[2];
    let ex3 = &tbl.ex[3];

    // Stack SOA scanline buffers (~3.8 KB, 100% L1-resident) let LLVM auto-vectorize the
    // Gaussian blend + soft-shoulder pass cleanly before 4-pixel unrolled sRGB packing.
    let mut row_r = [0.0f32; W];
    let mut row_g = [0.0f32; W];
    let mut row_b = [0.0f32; W];

    for (y, row) in pixels.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
        let v = y as f32 * inv_h;
        let base_y = mix_lin(tbl.top, tbl.bot, v);
        let br = base_y[0];
        let bg = base_y[1];
        let bb = base_y[2];

        let wy0 = tbl.ey[0][y];
        let wy1 = tbl.ey[1][y];
        let wy2 = tbl.ey[2][y];
        let wy3 = tbl.ey[3][y];

        let (c0r, c0g, c0b) = (cols[0][0] * wy0, cols[0][1] * wy0, cols[0][2] * wy0);
        let (c1r, c1g, c1b) = (cols[1][0] * wy1, cols[1][1] * wy1, cols[1][2] * wy1);
        let (c2r, c2g, c2b) = (cols[2][0] * wy2, cols[2][1] * wy2, cols[2][2] * wy2);
        let (c3r, c3g, c3b) = (cols[3][0] * wy3, cols[3][1] * wy3, cols[3][2] * wy3);

        for (((rr, gg), bb_out), (((&wx0, &wx1), &wx2), &wx3)) in row_r
            .iter_mut()
            .zip(row_g.iter_mut())
            .zip(row_b.iter_mut())
            .zip(ex0.iter().zip(ex1.iter()).zip(ex2.iter()).zip(ex3.iter()))
        {
            let r = fmadd(
                c3r,
                wx3,
                fmadd(c2r, wx2, fmadd(c1r, wx1, fmadd(c0r, wx0, br))),
            );
            let g = fmadd(
                c3g,
                wx3,
                fmadd(c2g, wx2, fmadd(c1g, wx1, fmadd(c0g, wx0, bg))),
            );
            let b = fmadd(
                c3b,
                wx3,
                fmadd(c2b, wx2, fmadd(c1b, wx1, fmadd(c0b, wx0, bb))),
            );
            *rr = r / fmadd(r, 0.6, 1.0);
            *gg = g / fmadd(g, 0.6, 1.0);
            *bb_out = b / fmadd(b, 0.6, 1.0);
        }

        pack_scanline_srgb_bayer(row, &row_r, &row_g, &row_b, y, srgb_lut);
    }
}

#[inline(always)]
fn has_avx2_fma() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        static DETECTED: OnceLock<bool> = OnceLock::new();
        *DETECTED.get_or_init(|| {
            std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
        })
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod backdrop_avx2 {
    use super::*;
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    /// Exact AVX2+FMA linear-to-sRGB polynomial using `t = c^(1/8)` (3× `vsqrtps`, max error
    /// `0.000657 LSB` across `[0.0031308, 1.0]`, zero 16 KB LUT gathers).
    #[inline]
    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn lin_to_srgb_255_avx2(lin: __m256, dither: __m256) -> __m256i {
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        // Variable first, constant bound second: x86 VMINPS/VMAXPS returns operand 2 on NaN,
        // suppressing NaNs cleanly to 0 instead of propagating NaN -> 0x8000_0000 in cvttps_epi32.
        let c = _mm256_max_ps(_mm256_min_ps(lin, one), zero);

        let thresh = _mm256_set1_ps(0.003_130_8);
        let lo = _mm256_mul_ps(c, _mm256_set1_ps(12.92));

        let t = _mm256_sqrt_ps(_mm256_sqrt_ps(_mm256_sqrt_ps(c)));
        let mut hi = _mm256_set1_ps(0.186_282_6);
        hi = _mm256_fmadd_ps(hi, t, _mm256_set1_ps(1.095_138_1));
        hi = _mm256_fmadd_ps(hi, t, _mm256_set1_ps(-0.297_124_03));
        hi = _mm256_fmadd_ps(hi, t, _mm256_set1_ps(0.080_579_93));
        hi = _mm256_fmadd_ps(hi, t, _mm256_set1_ps(-0.064_874_39));

        let mask = _mm256_cmp_ps(c, thresh, _CMP_LE_OQ);
        let srgb = _mm256_blendv_ps(hi, lo, mask);
        let scaled = _mm256_fmadd_ps(srgb, _mm256_set1_ps(255.0), dither);
        let clamped = _mm256_max_ps(_mm256_min_ps(scaled, _mm256_set1_ps(255.0)), zero);
        _mm256_cvttps_epi32(clamped)
    }

    #[inline]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn pack_rgba8_avx2(
        r: __m256,
        g: __m256,
        b: __m256,
        dither: __m256,
        alpha_bits: __m256i,
        dst: *mut u8,
    ) {
        unsafe {
            let ir = lin_to_srgb_255_avx2(r, dither);
            let ig = lin_to_srgb_255_avx2(g, dither);
            let ib = lin_to_srgb_255_avx2(b, dither);
            let rgba = _mm256_or_si256(
                _mm256_or_si256(ir, _mm256_slli_epi32(ig, 8)),
                _mm256_or_si256(_mm256_slli_epi32(ib, 16), alpha_bits),
            );
            _mm256_storeu_si256(dst as *mut __m256i, rgba);
        }
    }

    #[inline]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn row_dither_vec(y: usize) -> __m256 {
        let [d0, d1, d2, d3] = BAYER_DITHER_U16[y & 3];
        const INV_256: f32 = 1.0 / 256.0;
        let f0 = d0 as f32 * INV_256;
        let f1 = d1 as f32 * INV_256;
        let f2 = d2 as f32 * INV_256;
        let f3 = d3 as f32 * INV_256;
        _mm256_setr_ps(f0, f1, f2, f3, f0, f1, f2, f3)
    }

    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn fill_aurora_rgba_avx2(
        pixels: &mut [std::mem::MaybeUninit<u8>],
        tbl: &AuroraTables,
        cols: &[[f32; 3]; 4],
    ) {
        const W: usize = BACKDROP_W as usize;
        const H: usize = BACKDROP_H as usize;
        let inv_h = 1.0 / (H.saturating_sub(1).max(1) as f32);
        let ex0 = tbl.ex[0].as_ptr();
        let ex1 = tbl.ex[1].as_ptr();
        let ex2 = tbl.ex[2].as_ptr();
        let ex3 = tbl.ex[3].as_ptr();
        let k06 = _mm256_set1_ps(0.6);
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let alpha_bits = _mm256_set1_epi32(0xFF00_0000u32 as i32);

        for (y, row) in pixels.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
            let v = y as f32 * inv_h;
            let base_y = mix_lin(tbl.top, tbl.bot, v);
            let vbr = _mm256_set1_ps(base_y[0]);
            let vbg = _mm256_set1_ps(base_y[1]);
            let vbb = _mm256_set1_ps(base_y[2]);

            let wy0 = tbl.ey[0][y];
            let wy1 = tbl.ey[1][y];
            let wy2 = tbl.ey[2][y];
            let wy3 = tbl.ey[3][y];

            let c0r = _mm256_set1_ps(cols[0][0] * wy0);
            let c0g = _mm256_set1_ps(cols[0][1] * wy0);
            let c0b = _mm256_set1_ps(cols[0][2] * wy0);
            let c1r = _mm256_set1_ps(cols[1][0] * wy1);
            let c1g = _mm256_set1_ps(cols[1][1] * wy1);
            let c1b = _mm256_set1_ps(cols[1][2] * wy1);
            let c2r = _mm256_set1_ps(cols[2][0] * wy2);
            let c2g = _mm256_set1_ps(cols[2][1] * wy2);
            let c2b = _mm256_set1_ps(cols[2][2] * wy2);
            let c3r = _mm256_set1_ps(cols[3][0] * wy3);
            let c3g = _mm256_set1_ps(cols[3][1] * wy3);
            let c3b = _mm256_set1_ps(cols[3][2] * wy3);
            let dither = unsafe { row_dither_vec(y) };

            let mut x = 0usize;
            while x < W {
                unsafe {
                    let wx0 = _mm256_loadu_ps(ex0.add(x));
                    let wx1 = _mm256_loadu_ps(ex1.add(x));
                    let wx2 = _mm256_loadu_ps(ex2.add(x));
                    let wx3 = _mm256_loadu_ps(ex3.add(x));

                    let r = _mm256_fmadd_ps(
                        c3r,
                        wx3,
                        _mm256_fmadd_ps(c2r, wx2, _mm256_fmadd_ps(c1r, wx1, _mm256_fmadd_ps(c0r, wx0, vbr))),
                    );
                    let g = _mm256_fmadd_ps(
                        c3g,
                        wx3,
                        _mm256_fmadd_ps(c2g, wx2, _mm256_fmadd_ps(c1g, wx1, _mm256_fmadd_ps(c0g, wx0, vbg))),
                    );
                    let b = _mm256_fmadd_ps(
                        c3b,
                        wx3,
                        _mm256_fmadd_ps(c2b, wx2, _mm256_fmadd_ps(c1b, wx1, _mm256_fmadd_ps(c0b, wx0, vbb))),
                    );

                    // Fast soft shoulder `c / (1 + 0.6*c)` via rcp + 1 Newton-Raphson step (~23-bit exact).
                    let dr = _mm256_fmadd_ps(r, k06, one);
                    let ir = _mm256_rcp_ps(dr);
                    let nr_r = _mm256_mul_ps(ir, _mm256_fnmadd_ps(dr, ir, two));
                    let rr = _mm256_mul_ps(r, nr_r);

                    let dg = _mm256_fmadd_ps(g, k06, one);
                    let ig = _mm256_rcp_ps(dg);
                    let nr_g = _mm256_mul_ps(ig, _mm256_fnmadd_ps(dg, ig, two));
                    let gg = _mm256_mul_ps(g, nr_g);

                    let db = _mm256_fmadd_ps(b, k06, one);
                    let ib = _mm256_rcp_ps(db);
                    let nr_b = _mm256_mul_ps(ib, _mm256_fnmadd_ps(db, ib, two));
                    let bb = _mm256_mul_ps(b, nr_b);

                    pack_rgba8_avx2(
                        rr,
                        gg,
                        bb,
                        dither,
                        alpha_bits,
                        row.as_mut_ptr().cast::<u8>().add(x * 4),
                    );
                }
                x += 8;
            }
        }
    }

    #[target_feature(enable = "avx2,fma")]
    pub(super) unsafe fn fill_nebula_backdrop_avx2(
        pixels: &mut [std::mem::MaybeUninit<u8>],
        g_top: [f32; 3],
        g_mid: [f32; 3],
        g_bot: [f32; 3],
        nebulae: &[NebulaColor; 3],
        neb_geo: &NebulaGeometryTables,
    ) {
        const W: usize = BACKDROP_W as usize;
        const H: usize = BACKDROP_H as usize;
        let inv_w = 1.0 / (W.saturating_sub(1).max(1) as f32);
        let inv_h = 1.0 / (H.saturating_sub(1).max(1) as f32);
        const INV_052: f32 = 1.0 / 0.52;
        const INV_048: f32 = 1.0 / 0.48;
        let du_052 = 0.28 * inv_w * INV_052;
        let du_048 = 0.28 * inv_w * INV_048;
        let dg0 = [g_mid[0] - g_top[0], g_mid[1] - g_top[1], g_mid[2] - g_top[2]];
        let dg1 = [g_bot[0] - g_mid[0], g_bot[1] - g_mid[1], g_bot[2] - g_mid[2]];
        let step_r0 = dg0[0] * du_052;
        let step_g0 = dg0[1] * du_052;
        let step_b0 = dg0[2] * du_052;
        let step_r1 = dg1[0] * du_048;
        let step_g1 = dg1[1] * du_048;
        let step_b1 = dg1[2] * du_048;
        let alpha_bits = _mm256_set1_epi32(0xFF00_0000u32 as i32);

        let mut row_r = [0.0f32; W];
        let mut row_g = [0.0f32; W];
        let mut row_b = [0.0f32; W];

        for (y, row) in pixels.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
            let v = y as f32 * inv_h;
            let v_term = 0.72 * v;
            let x_split = if v_term > 0.52 {
                0usize
            } else if v_term + 0.28 <= 0.52 {
                W
            } else {
                let mut xs = (((0.52 - v_term) / (0.28 * inv_w)).floor() as usize + 1).min(W);
                while xs > 0 && 0.28 * ((xs - 1) as f32 * inv_w) + v_term > 0.52 {
                    xs -= 1;
                }
                while xs < W && 0.28 * (xs as f32 * inv_w) + v_term <= 0.52 {
                    xs += 1;
                }
                xs
            };

            if x_split > 0 {
                let t0 = v_term * INV_052;
                let r0 = fmadd(dg0[0], t0, g_top[0]);
                let g0 = fmadd(dg0[1], t0, g_top[1]);
                let b0 = fmadd(dg0[2], t0, g_top[2]);
                let vr0 = _mm256_set1_ps(r0);
                let vg0 = _mm256_set1_ps(g0);
                let vb0 = _mm256_set1_ps(b0);
                let vsr = _mm256_set1_ps(step_r0);
                let vsg = _mm256_set1_ps(step_g0);
                let vsb = _mm256_set1_ps(step_b0);
                let mut x = 0usize;
                while x + 8 <= x_split {
                    unsafe {
                        let xf = _mm256_loadu_ps(neb_geo.x_f32.as_ptr().add(x));
                        _mm256_storeu_ps(row_r.as_mut_ptr().add(x), _mm256_fmadd_ps(vsr, xf, vr0));
                        _mm256_storeu_ps(row_g.as_mut_ptr().add(x), _mm256_fmadd_ps(vsg, xf, vg0));
                        _mm256_storeu_ps(row_b.as_mut_ptr().add(x), _mm256_fmadd_ps(vsb, xf, vb0));
                    }
                    x += 8;
                }
                while x < x_split {
                    let xf = neb_geo.x_f32[x];
                    row_r[x] = fmadd(step_r0, xf, r0);
                    row_g[x] = fmadd(step_g0, xf, g0);
                    row_b[x] = fmadd(step_b0, xf, b0);
                    x += 1;
                }
            }
            if x_split < W {
                let t1 = (0.28 * (x_split as f32 * inv_w) + v_term - 0.52) * INV_048;
                let r1 = fmadd(dg1[0], t1, g_mid[0]);
                let g1 = fmadd(dg1[1], t1, g_mid[1]);
                let b1 = fmadd(dg1[2], t1, g_mid[2]);
                let vr1 = _mm256_set1_ps(r1);
                let vg1 = _mm256_set1_ps(g1);
                let vb1 = _mm256_set1_ps(b1);
                let vsr = _mm256_set1_ps(step_r1);
                let vsg = _mm256_set1_ps(step_g1);
                let vsb = _mm256_set1_ps(step_b1);
                let span_len = W - x_split;
                let mut k = 0usize;
                while k + 8 <= span_len {
                    let x = x_split + k;
                    unsafe {
                        let xf = _mm256_loadu_ps(neb_geo.x_f32.as_ptr().add(k));
                        _mm256_storeu_ps(row_r.as_mut_ptr().add(x), _mm256_fmadd_ps(vsr, xf, vr1));
                        _mm256_storeu_ps(row_g.as_mut_ptr().add(x), _mm256_fmadd_ps(vsg, xf, vg1));
                        _mm256_storeu_ps(row_b.as_mut_ptr().add(x), _mm256_fmadd_ps(vsb, xf, vb1));
                    }
                    k += 8;
                }
                while k < span_len {
                    let x = x_split + k;
                    let xf = neb_geo.x_f32[k];
                    row_r[x] = fmadd(step_r1, xf, r1);
                    row_g[x] = fmadd(step_g1, xf, g1);
                    row_b[x] = fmadd(step_b1, xf, b1);
                    k += 1;
                }
            }

            for (n_idx, spec) in nebulae.iter().enumerate() {
                if spec.alpha <= 0.0005 {
                    continue;
                }
                let (x0_u16, x1_u16, offset) = neb_geo.spans[n_idx][y];
                let x0 = x0_u16 as usize;
                let x1 = x1_u16 as usize;
                if x0 >= x1 {
                    continue;
                }
                let len = x1 - x0;
                let off = offset as usize;
                let alpha = spec.alpha.min(0.85);
                let valpha = _mm256_set1_ps(alpha);
                let vin0 = _mm256_set1_ps(spec.inner[0]);
                let vin1 = _mm256_set1_ps(spec.inner[1]);
                let vin2 = _mm256_set1_ps(spec.inner[2]);
                let vd0 = _mm256_set1_ps(spec.delta[0]);
                let vd1 = _mm256_set1_ps(spec.delta[1]);
                let vd2 = _mm256_set1_ps(spec.delta[2]);
                let b2_ptr = neb_geo.bell2.as_ptr().wrapping_add(off);
                let fs_ptr = neb_geo.f_sqrt.as_ptr().wrapping_add(off);
                let mut k = 0usize;
                while k + 8 <= len {
                    let x = x0 + k;
                    unsafe {
                        let w = _mm256_mul_ps(_mm256_loadu_ps(b2_ptr.add(k)), valpha);
                        let fs = _mm256_loadu_ps(fs_ptr.add(k));
                        let rr = _mm256_loadu_ps(row_r.as_ptr().add(x));
                        let gg = _mm256_loadu_ps(row_g.as_ptr().add(x));
                        let bb = _mm256_loadu_ps(row_b.as_ptr().add(x));
                        let cr = _mm256_fmadd_ps(vd0, fs, vin0);
                        let cg = _mm256_fmadd_ps(vd1, fs, vin1);
                        let cb = _mm256_fmadd_ps(vd2, fs, vin2);
                        _mm256_storeu_ps(
                            row_r.as_mut_ptr().add(x),
                            _mm256_fmadd_ps(_mm256_sub_ps(cr, rr), w, rr),
                        );
                        _mm256_storeu_ps(
                            row_g.as_mut_ptr().add(x),
                            _mm256_fmadd_ps(_mm256_sub_ps(cg, gg), w, gg),
                        );
                        _mm256_storeu_ps(
                            row_b.as_mut_ptr().add(x),
                            _mm256_fmadd_ps(_mm256_sub_ps(cb, bb), w, bb),
                        );
                    }
                    k += 8;
                }
                while k < len {
                    let x = x0 + k;
                    let w = neb_geo.bell2[off + k] * alpha;
                    let fs = neb_geo.f_sqrt[off + k];
                    let cr = fmadd(spec.delta[0], fs, spec.inner[0]);
                    let cg = fmadd(spec.delta[1], fs, spec.inner[1]);
                    let cb = fmadd(spec.delta[2], fs, spec.inner[2]);
                    row_r[x] = fmadd(cr - row_r[x], w, row_r[x]);
                    row_g[x] = fmadd(cg - row_g[x], w, row_g[x]);
                    row_b[x] = fmadd(cb - row_b[x], w, row_b[x]);
                    k += 1;
                }
            }

            let dither = unsafe { row_dither_vec(y) };
            let mut x = 0usize;
            while x < W {
                unsafe {
                    let vr = _mm256_loadu_ps(row_r.as_ptr().add(x));
                    let vg = _mm256_loadu_ps(row_g.as_ptr().add(x));
                    let vb = _mm256_loadu_ps(row_b.as_ptr().add(x));
                    pack_rgba8_avx2(
                        vr,
                        vg,
                        vb,
                        dither,
                        alpha_bits,
                        row.as_mut_ptr().cast::<u8>().add(x * 4),
                    );
                }
                x += 8;
            }
        }
    }
}

fn build_aurora_rgba(accent: Color) -> Vec<u8> {
    const W: usize = BACKDROP_W as usize;
    const H: usize = BACKDROP_H as usize;
    let total = W * H * 4;
    let tbl = aurora_tables();
    let cols: [[f32; 3]; 4] = [
        color_to_linear(accent),
        color_to_linear(hue_shift(accent, -52.0)),
        tbl.col2,
        tbl.col3,
    ];
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if has_avx2_fma() {
        let mut pixels = Vec::<u8>::with_capacity(total);
        // SAFETY: `fill_aurora_rgba_avx2` initializes every byte of `[0..total]` before `set_len`.
        unsafe {
            backdrop_avx2::fill_aurora_rgba_avx2(
                &mut pixels.spare_capacity_mut()[..total],
                tbl,
                &cols,
            );
            pixels.set_len(total);
        }
        return pixels;
    }
    let mut pixels = vec![0u8; total];
    let srgb_lut = linear_to_srgb_u16_lut();
    fill_aurora_rgba(&mut pixels, tbl, &cols, srgb_lut);
    pixels
}

#[inline(always)]
fn fill_nebula_backdrop(
    pixels: &mut [u8],
    g_top: [f32; 3],
    g_mid: [f32; 3],
    g_bot: [f32; 3],
    nebulae: &[NebulaColor; 3],
    neb_geo: &NebulaGeometryTables,
    srgb_lut: &[u16; 8193],
) {
    const W: usize = BACKDROP_W as usize;
    const H: usize = BACKDROP_H as usize;
    let inv_w = 1.0 / (W.saturating_sub(1).max(1) as f32);
    let inv_h = 1.0 / (H.saturating_sub(1).max(1) as f32);
    const INV_052: f32 = 1.0 / 0.52;
    const INV_048: f32 = 1.0 / 0.48;
    let du_052 = 0.28 * inv_w * INV_052;
    let du_048 = 0.28 * inv_w * INV_048;
    let dg0 = [g_mid[0] - g_top[0], g_mid[1] - g_top[1], g_mid[2] - g_top[2]];
    let dg1 = [g_bot[0] - g_mid[0], g_bot[1] - g_mid[1], g_bot[2] - g_mid[2]];
    let step_r0 = dg0[0] * du_052;
    let step_g0 = dg0[1] * du_052;
    let step_b0 = dg0[2] * du_052;
    let step_r1 = dg1[0] * du_048;
    let step_g1 = dg1[1] * du_048;
    let step_b1 = dg1[2] * du_048;

    let mut row_r = [0.0f32; W];
    let mut row_g = [0.0f32; W];
    let mut row_b = [0.0f32; W];

    for (y, row) in pixels.as_chunks_mut::<{ W * 4 }>().0.iter_mut().enumerate() {
        let v = y as f32 * inv_h;
        let v_term = 0.72 * v;

        // 1. Branchless piecewise-linear diagonal base gradient (split once per scanline).
        let x_split = if v_term > 0.52 {
            0usize
        } else if v_term + 0.28 <= 0.52 {
            W
        } else {
            let mut xs = (((0.52 - v_term) / (0.28 * inv_w)).floor() as usize + 1).min(W);
            while xs > 0 && 0.28 * ((xs - 1) as f32 * inv_w) + v_term > 0.52 {
                xs -= 1;
            }
            while xs < W && 0.28 * (xs as f32 * inv_w) + v_term <= 0.52 {
                xs += 1;
            }
            xs
        };

        if x_split > 0 {
            let t0 = v_term * INV_052;
            let (r0, g0, b0) = (
                fmadd(dg0[0], t0, g_top[0]),
                fmadd(dg0[1], t0, g_top[1]),
                fmadd(dg0[2], t0, g_top[2]),
            );
            for (((rr, gg), bb), &xf) in row_r[..x_split]
                .iter_mut()
                .zip(row_g[..x_split].iter_mut())
                .zip(row_b[..x_split].iter_mut())
                .zip(neb_geo.x_f32[..x_split].iter())
            {
                *rr = fmadd(step_r0, xf, r0);
                *gg = fmadd(step_g0, xf, g0);
                *bb = fmadd(step_b0, xf, b0);
            }
        }
        if x_split < W {
            let t1 = (0.28 * (x_split as f32 * inv_w) + v_term - 0.52) * INV_048;
            let (r1, g1, b1) = (
                fmadd(dg1[0], t1, g_mid[0]),
                fmadd(dg1[1], t1, g_mid[1]),
                fmadd(dg1[2], t1, g_mid[2]),
            );
            for (((rr, gg), bb), &xf) in row_r[x_split..]
                .iter_mut()
                .zip(row_g[x_split..].iter_mut())
                .zip(row_b[x_split..].iter_mut())
                .zip(neb_geo.x_f32[..(W - x_split)].iter())
            {
                *rr = fmadd(step_r1, xf, r1);
                *gg = fmadd(step_g1, xf, g1);
                *bb = fmadd(step_b1, xf, b1);
            }
        }

        // 2. Tight bounding-box sequential SIMD nebula passes (zero sqrt, zero LUT gather, exact IEEE).
        for (n_idx, spec) in nebulae.iter().enumerate() {
            if spec.alpha <= 0.0005 {
                continue;
            }
            let (x0_u16, x1_u16, offset) = neb_geo.spans[n_idx][y];
            let x0 = x0_u16 as usize;
            let x1 = x1_u16 as usize;
            if x0 >= x1 {
                continue;
            }
            let len = x1 - x0;
            let off = offset as usize;
            let alpha = spec.alpha.min(0.85);
            let (in0, in1, in2) = (spec.inner[0], spec.inner[1], spec.inner[2]);
            let (d0, d1, d2) = (spec.delta[0], spec.delta[1], spec.delta[2]);
            let b2_slice = &neb_geo.bell2[off..off + len];
            let fs_slice = &neb_geo.f_sqrt[off..off + len];
            for ((((r, g), b), &bell2), &f_sqrt) in row_r[x0..x1]
                .iter_mut()
                .zip(row_g[x0..x1].iter_mut())
                .zip(row_b[x0..x1].iter_mut())
                .zip(b2_slice.iter())
                .zip(fs_slice.iter())
            {
                let w = bell2 * alpha;
                let col_r = fmadd(d0, f_sqrt, in0);
                let col_g = fmadd(d1, f_sqrt, in1);
                let col_b = fmadd(d2, f_sqrt, in2);
                *r = fmadd(col_r - *r, w, *r);
                *g = fmadd(col_g - *g, w, *g);
                *b = fmadd(col_b - *b, w, *b);
            }
        }

        // 3. Vectorized LUT index conversion + 4-pixel unrolled sRGB + Bayer dither packing.
        pack_scanline_srgb_bayer(row, &row_r, &row_g, &row_b, y, srgb_lut);
    }
}

pub(crate) fn build_backdrop_rgba(design: DesignId, accent_override: Option<[u8; 3]>) -> Vec<u8> {
    if design == DesignId::Aurora {
        let (accent, _) = resolve_accent(design.palette(), accent_override);
        return build_aurora_rgba(accent);
    }

    let w = BACKDROP_W as usize;
    let h = BACKDROP_H as usize;
    if design == DesignId::Contrast {
        let mut pixels = vec![0u8; w * h * 4];
        for px in pixels.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        return pixels;
    }
    let total = w * h * 4;

    let p = design.palette();
    let (accent_c, accent_hi_c) = resolve_accent(p, accent_override);
    let accent = color_to_linear(accent_c);
    let accent_hi = color_to_linear(accent_hi_c);
    let ov_blend = if accent_override.is_some() { 0.45 } else { 0.0 };

    let (g_top, g_mid, g_bot) = match design {
        DesignId::Aurora => unreachable!(),
        DesignId::Nightlight => (hex_to_linear(0x13101b), hex_to_linear(0x0e0c14), hex_to_linear(0x0a090f)),
        DesignId::Firefly => (hex_to_linear(0x1e1730), hex_to_linear(0x161123), hex_to_linear(0x100c1a)),
        DesignId::Midnight => (hex_to_linear(0x050e28), hex_to_linear(0x03081c), hex_to_linear(0x010412)),
        DesignId::Kiln => (hex_to_linear(0x150a08), hex_to_linear(0x0c0605), hex_to_linear(0x070303)),
        DesignId::Neon => (hex_to_linear(0x0e0b1f), hex_to_linear(0x080712), hex_to_linear(0x04040b)),
        DesignId::Lumen => (hex_to_linear(0x0d0a1f), hex_to_linear(0x070513), hex_to_linear(0x04030b)),
        DesignId::Spore => (hex_to_linear(0x17100a), hex_to_linear(0x100b07), hex_to_linear(0x0a0604)),
        DesignId::Paper => (hex_to_linear(0xf2eee5), hex_to_linear(0xe8e4db), hex_to_linear(0xded8cc)),
        DesignId::Graphite => (hex_to_linear(0x1b1c1f), hex_to_linear(0x161719), hex_to_linear(0x101113)),
        DesignId::Ascii => (hex_to_linear(0x080c08), hex_to_linear(0x060806), hex_to_linear(0x030503)),
        DesignId::Amber => (hex_to_linear(0x120d05), hex_to_linear(0x0c0903), hex_to_linear(0x070501)),
        DesignId::Rim => (hex_to_linear(0x060403), hex_to_linear(0x030201), hex_to_linear(0x010100)),
        DesignId::Darkroom => (hex_to_linear(0x0d0907), hex_to_linear(0x090604), hex_to_linear(0x050302)),
        DesignId::Contrast => unreachable!(),
    };

    let (tr_out, tr_in, tr_a, bl_out, bl_in, bl_a, zen_col, zen_a) = match design {
        DesignId::Aurora => unreachable!(),
        // Nightlight keeps the ground almost still: the live accent lives in the UI, not the sky.
        DesignId::Nightlight => (
            mix_lin(hex_to_linear(0x6d3f7a), accent, ov_blend * 0.5),
            mix_lin(hex_to_linear(0xb8735f), accent_hi, ov_blend * 0.5),
            0.07,
            hex_to_linear(0x2b2a5c),
            hex_to_linear(0x4f8f86),
            0.05,
            hex_to_linear(0x5b4677),
            0.03,
        ),
        DesignId::Firefly => (
            mix_lin(hex_to_linear(0xd874a4), accent, ov_blend),
            mix_lin(hex_to_linear(0xffc78e), accent_hi, ov_blend),
            0.22,
            hex_to_linear(0x6b56bd),
            hex_to_linear(0x8edac7),
            0.17,
            hex_to_linear(0xc982b8),
            0.10,
        ),
        DesignId::Midnight => (
            mix_lin(hex_to_linear(0x154ec2), accent, ov_blend),
            mix_lin(hex_to_linear(0x5cc8ff), accent_hi, ov_blend),
            0.24,
            hex_to_linear(0x0e3a7a),
            hex_to_linear(0x38bdf8),
            0.18,
            hex_to_linear(0x3b82f6),
            0.10,
        ),
        DesignId::Kiln => (
            mix_lin(hex_to_linear(0xd9480f), accent, ov_blend),
            mix_lin(hex_to_linear(0xffb347), accent_hi, ov_blend),
            0.22,
            hex_to_linear(0x8a2609),
            hex_to_linear(0xff7a29),
            0.16,
            hex_to_linear(0xd96b27),
            0.09,
        ),
        DesignId::Neon => (
            mix_lin(hex_to_linear(0xd91b8f), accent, ov_blend),
            mix_lin(hex_to_linear(0xff74c5), accent_hi, ov_blend),
            0.22,
            hex_to_linear(0x3b28cc),
            hex_to_linear(0x2fe6ff),
            0.19,
            hex_to_linear(0x9b3cf2),
            0.10,
        ),
        DesignId::Lumen => (
            mix_lin(hex_to_linear(0x5b46b8), accent, ov_blend),
            mix_lin(hex_to_linear(0xffb86b), accent_hi, ov_blend),
            0.20,
            hex_to_linear(0x29225e),
            hex_to_linear(0x72d699),
            0.15,
            hex_to_linear(0x7c5cd6),
            0.09,
        ),
        DesignId::Spore => (
            mix_lin(hex_to_linear(0x9c5a49), accent, ov_blend),
            mix_lin(hex_to_linear(0xf6c3ba), accent_hi, ov_blend),
            0.19,
            hex_to_linear(0x5c3d28),
            hex_to_linear(0xe8b98f),
            0.14,
            hex_to_linear(0xb0755c),
            0.08,
        ),
        DesignId::Paper => (
            mix_lin(hex_to_linear(0xe6cc9c), accent, ov_blend * 0.5),
            [1.0, 0.988, 0.955],
            0.30,
            hex_to_linear(0xc9bea8),
            hex_to_linear(0xdbd2be),
            0.20,
            [1.0, 0.985, 0.96],
            0.0,
        ),
        DesignId::Graphite => (
            accent,
            accent_hi,
            0.13,
            hex_to_linear(0x4c6860),
            hex_to_linear(0x7cc58e),
            0.09,
            accent,
            0.06,
        ),
        DesignId::Ascii => (
            mix_lin(hex_to_linear(0x226630), accent, ov_blend),
            mix_lin(hex_to_linear(0x77ff8f), accent_hi, ov_blend),
            0.14,
            hex_to_linear(0x164420),
            hex_to_linear(0x4acc66),
            0.10,
            hex_to_linear(0x3a944a),
            0.06,
        ),
        DesignId::Amber => (
            mix_lin(hex_to_linear(0x8a5210), accent, ov_blend),
            mix_lin(hex_to_linear(0xffb347), accent_hi, ov_blend),
            0.16,
            hex_to_linear(0x593408),
            hex_to_linear(0xe69838),
            0.11,
            hex_to_linear(0xb36c19),
            0.07,
        ),
        DesignId::Rim => (
            mix_lin(hex_to_linear(0x9a3d14), accent, ov_blend),
            mix_lin(hex_to_linear(0xf97c3d), accent_hi, ov_blend),
            0.15,
            hex_to_linear(0x1c3d66),
            hex_to_linear(0x6db0f4),
            0.11,
            hex_to_linear(0xbf5b28),
            0.06,
        ),
        DesignId::Darkroom => (
            mix_lin(hex_to_linear(0x8c4a18), accent, ov_blend),
            mix_lin(hex_to_linear(0xec8d38), accent_hi, ov_blend),
            0.16,
            hex_to_linear(0x522a14),
            hex_to_linear(0xc06e41),
            0.11,
            hex_to_linear(0xa85b24),
            0.06,
        ),
        DesignId::Contrast => unreachable!(),
    };

    let nebulae = [
        NebulaColor {
            inner: tr_in,
            delta: [tr_out[0] - tr_in[0], tr_out[1] - tr_in[1], tr_out[2] - tr_in[2]],
            alpha: tr_a,
        },
        NebulaColor {
            inner: bl_in,
            delta: [bl_out[0] - bl_in[0], bl_out[1] - bl_in[1], bl_out[2] - bl_in[2]],
            alpha: bl_a,
        },
        NebulaColor {
            inner: zen_col,
            delta: [
                tr_out[0] - zen_col[0],
                tr_out[1] - zen_col[1],
                tr_out[2] - zen_col[2],
            ],
            alpha: zen_a,
        },
    ];

    let neb_geo = nebula_geometry_tables();
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if has_avx2_fma() {
        let mut pixels = Vec::<u8>::with_capacity(total);
        // SAFETY: `fill_nebula_backdrop_avx2` initializes every byte of `[0..total]` before `set_len`.
        unsafe {
            backdrop_avx2::fill_nebula_backdrop_avx2(
                &mut pixels.spare_capacity_mut()[..total],
                g_top,
                g_mid,
                g_bot,
                &nebulae,
                neb_geo,
            );
            pixels.set_len(total);
        }
        return pixels;
    }
    let mut pixels = vec![0u8; total];
    let srgb_lut = linear_to_srgb_u16_lut();
    fill_nebula_backdrop(&mut pixels, g_top, g_mid, g_bot, &nebulae, neb_geo, srgb_lut);
    pixels
}

/// Builds a `320×180` Bayer-dithered RGBA atmospheric backdrop texture tailored to `design`
/// and `accent_override`, replacing dozens of full-screen vector circles with a single GPU quad.
pub fn build_backdrop_handle(
    design: DesignId,
    accent_override: Option<[u8; 3]>,
) -> iced::widget::image::Handle {
    let pixels = build_backdrop_rgba(design, accent_override);
    iced::widget::image::Handle::from_rgba(BACKDROP_W, BACKDROP_H, pixels)
}

pub struct BackdropMotesCanvas {
    pub design: DesignId,
    pub accent_override: Option<[u8; 3]>,
    pub phase: f32,
    pub show_grid: bool,
    pub animated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MotesGridKey {
    w: u32,
    h: u32,
    design: DesignId,
    show_grid: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MotesLayerKey {
    w: u32,
    h: u32,
    design: DesignId,
    accent_override: Option<[u8; 3]>,
    animated: bool,
    phase_q: i32,
}

#[derive(Default)]
pub struct BackdropMotesState {
    grid_cache: canvas::Cache,
    grid_key: Cell<Option<MotesGridKey>>,
    motes_cache: canvas::Cache,
    motes_key: Cell<Option<MotesLayerKey>>,
}

struct BackdropMote {
    base_x: f32,
    base_y: f32,
    amp_x: f32,
    amp_y: f32,
    speed_x: f32,
    speed_y: f32,
    phase_offset: f32,
    pulse_hz: f32,
    radius: f32,
    hue_slot: u8,
}

const BACKDROP_MOTES: [BackdropMote; 10] = [
    BackdropMote { base_x: 0.12, base_y: 0.22, amp_x: 0.032, amp_y: 0.065, speed_x: 0.17, speed_y: 0.23, phase_offset: 0.3, pulse_hz: 0.42, radius: 2.1, hue_slot: 0 },
    BackdropMote { base_x: 0.28, base_y: 0.78, amp_x: 0.038, amp_y: 0.072, speed_x: 0.14, speed_y: 0.19, phase_offset: 1.7, pulse_hz: 0.36, radius: 1.8, hue_slot: 2 },
    BackdropMote { base_x: 0.44, base_y: 0.18, amp_x: 0.028, amp_y: 0.058, speed_x: 0.21, speed_y: 0.26, phase_offset: 2.9, pulse_hz: 0.48, radius: 1.6, hue_slot: 1 },
    BackdropMote { base_x: 0.63, base_y: 0.84, amp_x: 0.035, amp_y: 0.064, speed_x: 0.16, speed_y: 0.22, phase_offset: 4.1, pulse_hz: 0.39, radius: 2.2, hue_slot: 0 },
    BackdropMote { base_x: 0.84, base_y: 0.24, amp_x: 0.030, amp_y: 0.075, speed_x: 0.19, speed_y: 0.25, phase_offset: 0.9, pulse_hz: 0.51, radius: 2.4, hue_slot: 1 },
    BackdropMote { base_x: 0.91, base_y: 0.66, amp_x: 0.025, amp_y: 0.068, speed_x: 0.15, speed_y: 0.21, phase_offset: 3.4, pulse_hz: 0.44, radius: 1.9, hue_slot: 0 },
    BackdropMote { base_x: 0.08, base_y: 0.64, amp_x: 0.026, amp_y: 0.056, speed_x: 0.18, speed_y: 0.24, phase_offset: 5.2, pulse_hz: 0.37, radius: 1.7, hue_slot: 2 },
    BackdropMote { base_x: 0.74, base_y: 0.44, amp_x: 0.034, amp_y: 0.062, speed_x: 0.13, speed_y: 0.20, phase_offset: 2.2, pulse_hz: 0.46, radius: 2.0, hue_slot: 1 },
    BackdropMote { base_x: 0.36, base_y: 0.48, amp_x: 0.031, amp_y: 0.060, speed_x: 0.16, speed_y: 0.18, phase_offset: 4.8, pulse_hz: 0.34, radius: 1.5, hue_slot: 2 },
    BackdropMote { base_x: 0.54, base_y: 0.62, amp_x: 0.029, amp_y: 0.066, speed_x: 0.20, speed_y: 0.27, phase_offset: 1.2, pulse_hz: 0.49, radius: 1.8, hue_slot: 0 },
];

pub(crate) fn motes_grid_cache_key(
    width: f32,
    height: f32,
    design: DesignId,
    show_grid: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    (width.round() as u32).hash(&mut hasher);
    (height.round() as u32).hash(&mut hasher);
    design.hash(&mut hasher);
    show_grid.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn motes_static_cache_key(
    width: f32,
    height: f32,
    design: DesignId,
    accent_override: Option<[u8; 3]>,
    animated: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    (width.round() as u32).hash(&mut hasher);
    (height.round() as u32).hash(&mut hasher);
    design.hash(&mut hasher);
    accent_override.hash(&mut hasher);
    animated.hash(&mut hasher);
    hasher.finish()
}

#[allow(clippy::too_many_arguments)]
fn draw_bokeh_motes(
    frame: &mut Frame,
    w: f32,
    h: f32,
    t: f32,
    design: DesignId,
    p: DesignPalette,
    accent_override: Option<[u8; 3]>,
    accent: Color,
    accent_hi: Color,
) {
    let hue_0 = if design == DesignId::Firefly && accent_override.is_none() {
        Color::from_rgb8(255, 210, 142)
    } else {
        accent_hi
    };
    let hue_1 = if design == DesignId::Firefly && accent_override.is_none() {
        Color::from_rgb8(244, 158, 192)
    } else {
        accent
    };
    let hue_2 = if design == DesignId::Firefly {
        Color::from_rgb8(165, 222, 206)
    } else {
        rgb(p.ok)
    };

    for m in &BACKDROP_MOTES {
        let nx = (m.base_x + (t * m.speed_x + m.phase_offset).sin() * m.amp_x).clamp(0.02, 0.98);
        let ny = (m.base_y
            + (t * m.speed_y + m.phase_offset * 1.35).cos() * m.amp_y
            + (t * m.speed_x * 0.5 + m.phase_offset).sin() * 0.02)
            .clamp(0.04, 0.96);
        let pt = Point::new(nx * w, ny * h);

        let pulse = 0.5 + 0.5 * (t * m.pulse_hz * PI + m.phase_offset * 1.9).sin();
        let glow_k = 0.26 + 0.74 * (pulse * pulse.sqrt());

        let col = match m.hue_slot {
            0 => hue_0,
            1 => hue_1,
            _ => hue_2,
        };

        // 2-step outer halo + crisp specular core (3 circles per mote = 30 total)
        fill_bokeh_halo(
            frame,
            pt,
            m.radius * (5.2 + 2.2 * pulse),
            col,
            0.16 * glow_k,
            2,
        );
        let core = mix_color(col, Color::WHITE, 0.46 * pulse + 0.20);
        frame.fill(
            &Path::circle(pt, m.radius * (0.72 + 0.28 * pulse)),
            Color {
                a: (0.46 * glow_k).clamp(0.0, 0.60),
                ..core
            },
        );
    }
}

impl<Message> canvas::Program<Message> for BackdropMotesCanvas {
    type State = BackdropMotesState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        if bounds.width < 8.0 || bounds.height < 8.0 || self.design == DesignId::Contrast {
            return Vec::new();
        }

        let w = bounds.width;
        let h = bounds.height;
        let p = self.design.palette();
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);
        let mut out = Vec::with_capacity(2);

        if self.show_grid {
            let key = MotesGridKey {
                w: w.round() as u32,
                h: h.round() as u32,
                design: self.design,
                show_grid: self.show_grid,
            };
            if state.grid_key.get() != Some(key) {
                state.grid_cache.clear();
                state.grid_key.set(Some(key));
            }
            let grid_geo = state.grid_cache.draw(renderer, bounds.size(), |frame| {
                let step = 72.0_f32;
                let cross_col = if p.is_light {
                    Color::from_rgba(0.14, 0.12, 0.09, 0.065)
                } else {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.052)
                };
                let cols = (w / step).ceil() as usize;
                let rows = (h / step).ceil() as usize;
                let crosses = Path::new(|b| {
                    for iy in 0..rows {
                        let y = 36.0 + iy as f32 * step;
                        if y >= h {
                            break;
                        }
                        for ix in 0..cols {
                            let x = 36.0 + ix as f32 * step;
                            if x >= w {
                                break;
                            }
                            b.rectangle(Point::new(x - 2.5, y - 0.5), Size::new(5.0, 1.0));
                            b.rectangle(Point::new(x - 0.5, y - 2.5), Size::new(1.0, 5.0));
                        }
                    }
                });
                frame.fill(&crosses, cross_col);
            });
            out.push(grid_geo);
        }

        if p.is_light {
            return out;
        }

        // Quantize slow ambient drift to ~20 Hz so hover/click redraws and 60 FPS ticks reuse
        // cached geometry instead of re-tessellating 30 full-viewport circles every frame.
        let phase_q = if self.animated {
            (self.phase * 20.0).round() as i32
        } else {
            0
        };
        let mkey = MotesLayerKey {
            w: w.round() as u32,
            h: h.round() as u32,
            design: self.design,
            accent_override: self.accent_override,
            animated: self.animated,
            phase_q,
        };
        if state.motes_key.get() != Some(mkey) {
            state.motes_cache.clear();
            state.motes_key.set(Some(mkey));
        }
        let draw_t = if self.animated {
            phase_q as f32 * 0.05
        } else {
            0.4
        };
        let motes_geo = state.motes_cache.draw(renderer, bounds.size(), |frame| {
            draw_bokeh_motes(
                frame,
                w,
                h,
                draw_t,
                self.design,
                p,
                self.accent_override,
                accent,
                accent_hi,
            );
        });

        out.push(motes_geo);
        out
    }
}

// ---------------------------------------------------------------------------
// 2. Crisp Vector UI Icon System (`UiIcon` + `icon_canvas`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UiIcon {
    Overview,
    Lighting,
    Studio,
    Fans,
    Automations,
    Devices,
    Settings,
    Customize,
    Plus,
    Check,
    Refresh,
    Sparkle,
    Expand,
    Minimize,
    Search,
    Power,
    Sliders,
    Swap,
    Reset,
    Close,
    ArrowUp,
    ArrowDown,
    ArrowUpRight,
    ChevronDown,
    ChevronUp,
    Record,
    Stop,
    PanelLeft,
}

impl UiIcon {
    pub const ALL: [UiIcon; 28] = [
        UiIcon::Overview,
        UiIcon::Lighting,
        UiIcon::Studio,
        UiIcon::Fans,
        UiIcon::Automations,
        UiIcon::Devices,
        UiIcon::Settings,
        UiIcon::Customize,
        UiIcon::Plus,
        UiIcon::Check,
        UiIcon::Refresh,
        UiIcon::Sparkle,
        UiIcon::Expand,
        UiIcon::Minimize,
        UiIcon::Search,
        UiIcon::Power,
        UiIcon::Sliders,
        UiIcon::Swap,
        UiIcon::Reset,
        UiIcon::Close,
        UiIcon::ArrowUp,
        UiIcon::ArrowDown,
        UiIcon::ArrowUpRight,
        UiIcon::ChevronDown,
        UiIcon::ChevronUp,
        UiIcon::Record,
        UiIcon::Stop,
        UiIcon::PanelLeft,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct IconCacheKey {
    icon: UiIcon,
    w_half: i32,
    h_half: i32,
    rgba_bits: [u32; 4],
}

thread_local! {
    static SHARED_ICON_CACHE: RefCell<HashMap<IconCacheKey, canvas::Cache>> =
        RefCell::new(HashMap::with_capacity(64));
}

struct UiIconWidget {
    icon: UiIcon,
    color: Color,
    size: f32,
}

/// Renders a crisp, anti-aliased `LineCap::Round` geometric vector icon at `size × size`.
/// Uses a zero-state custom `Widget` backed by a shared thread-local geometry cache so every
/// icon avoids per-instance `Canvas` + `Tree::State` + `canvas::Cache` heap allocations.
pub fn icon_canvas<'a, Message: 'a>(
    icon: UiIcon,
    color: Color,
    size: f32,
) -> Element<'a, Message> {
    let s = size.max(10.0);
    Element::new(UiIconWidget {
        icon,
        color,
        size: s,
    })
}

impl<Message> Widget<Message, Theme, Renderer> for UiIconWidget {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.resolve(
            Length::Fixed(self.size),
            Length::Fixed(self.size),
            Size::new(self.size, self.size),
        ))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let key = IconCacheKey {
            icon: self.icon,
            w_half: (bounds.width * 2.0).round() as i32,
            h_half: (bounds.height * 2.0).round() as i32,
            rgba_bits: [
                self.color.r.to_bits(),
                self.color.g.to_bits(),
                self.color.b.to_bits(),
                self.color.a.to_bits(),
            ],
        };
        let geom = SHARED_ICON_CACHE.with(|map_cell| {
            let mut map = map_cell.borrow_mut();
            if map.len() > 512 {
                map.clear();
            }
            let cache = map.entry(key).or_default();
            cache.draw(renderer, bounds.size(), |frame| {
                self.draw_icon(frame, bounds);
            })
        });
        renderer.with_translation(Vector::new(bounds.x, bounds.y), |r| {
            r.draw_geometry(geom);
        });
    }
}

fn stroke_round(color: Color, width: f32) -> Stroke<'static> {
    Stroke {
        style: canvas::Style::Solid(color),
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

fn arc_path(cx: f32, cy: f32, r: f32, start_rad: f32, end_rad: f32) -> Path {
    Path::new(|b| {
        b.arc(Arc {
            center: Point::new(cx, cy),
            radius: r,
            start_angle: iced::Radians(start_rad),
            end_angle: iced::Radians(end_rad),
        });
    })
}

fn star4_path(cx: f32, cy: f32, outer_r: f32, inner_r: f32) -> Path {
    Path::new(|b| {
        let top = Point::new(cx, cy - outer_r);
        let right = Point::new(cx + outer_r, cy);
        let bot = Point::new(cx, cy + outer_r);
        let left = Point::new(cx - outer_r, cy);
        b.move_to(top);
        b.quadratic_curve_to(Point::new(cx + inner_r, cy - inner_r), right);
        b.quadratic_curve_to(Point::new(cx + inner_r, cy + inner_r), bot);
        b.quadratic_curve_to(Point::new(cx - inner_r, cy + inner_r), left);
        b.quadratic_curve_to(Point::new(cx - inner_r, cy - inner_r), top);
        b.close();
    })
}

impl UiIconWidget {
    fn draw_icon(&self, frame: &mut Frame, bounds: Rectangle) {
        let dim = bounds.width.min(bounds.height).max(8.0);
        // Normalized 20x20 icon grid centered in bounds
        let ox = (bounds.width - dim) * 0.5;
        let oy = (bounds.height - dim) * 0.5;
        let k = dim / 20.0;
        let p = |x: f32, y: f32| Point::new(ox + x * k, oy + y * k);

        let sw = (1.6 * (dim / 16.0).clamp(0.84, 1.24)).max(1.2);
        let st = stroke_round(self.color, sw);
        let soft_fill = Color {
            a: (self.color.a * 0.20).clamp(0.0, 0.28),
            ..self.color
        };

        match self.icon {
            UiIcon::Overview => {
                let rad = iced::border::Radius::from(1.7 * k);
                for ( idx, &(gx, gy) ) in [
                    (2.6_f32, 2.6_f32),
                    (11.2, 2.6),
                    (2.6, 11.2),
                    (11.2, 11.2),
                ]
                .iter()
                .enumerate()
                {
                    let tile = Path::rounded_rectangle(p(gx, gy), Size::new(6.2 * k, 6.2 * k), rad);
                    if idx == 0 {
                        frame.fill(&tile, soft_fill);
                    }
                    frame.stroke(&tile, st);
                }
            }
            UiIcon::Lighting => {
                let core = Path::circle(p(10.0, 10.0), 3.7 * k);
                frame.fill(&core, soft_fill);
                frame.stroke(&core, st);
                let rays = Path::new(|b| {
                    for i in 0..8 {
                        let (sa, ca) = ((i as f32) * PI * 0.25).sin_cos();
                        b.move_to(p(10.0 + 5.9 * ca, 10.0 + 5.9 * sa));
                        b.line_to(p(10.0 + 8.1 * ca, 10.0 + 8.1 * sa));
                    }
                });
                frame.stroke(&rays, st);
            }
            UiIcon::Studio => {
                let top_layer = Path::new(|b| {
                    b.move_to(p(10.0, 2.5));
                    b.line_to(p(17.4, 6.7));
                    b.line_to(p(10.0, 10.9));
                    b.line_to(p(2.6, 6.7));
                    b.close();
                });
                frame.fill(&top_layer, soft_fill);
                frame.stroke(&top_layer, st);

                let lower_layers = Path::new(|b| {
                    b.move_to(p(2.6, 10.2));
                    b.line_to(p(10.0, 14.3));
                    b.line_to(p(17.4, 10.2));
                    b.move_to(p(2.6, 13.5));
                    b.line_to(p(10.0, 17.6));
                    b.line_to(p(17.4, 13.5));
                });
                frame.stroke(&lower_layers, st);
            }
            UiIcon::Fans => {
                let hub = Path::circle(p(10.0, 10.0), 2.0 * k);
                frame.fill(&hub, soft_fill);
                frame.stroke(&hub, st);
                for i in 0..4 {
                    let a = (i as f32) * PI * 0.5 - 0.25;
                    let rot = |lx: f32, ly: f32| {
                        let (s, c) = a.sin_cos();
                        p(10.0 + lx * c - ly * s, 10.0 + lx * s + ly * c)
                    };
                    let blade = Path::new(|b| {
                        b.move_to(rot(1.9, -0.4));
                        b.quadratic_curve_to(rot(5.6, -4.2), rot(7.5, -0.8));
                        b.quadratic_curve_to(rot(6.8, 2.6), rot(1.8, 0.8));
                    });
                    frame.fill(&blade, soft_fill);
                    frame.stroke(&blade, st);
                }
            }
            UiIcon::Automations => {
                let bolt = Path::new(|b| {
                    b.move_to(p(11.3, 2.2));
                    b.line_to(p(4.6, 10.8));
                    b.line_to(p(9.8, 10.8));
                    b.line_to(p(8.7, 17.8));
                    b.line_to(p(15.4, 9.2));
                    b.line_to(p(10.2, 9.2));
                    b.close();
                });
                frame.fill(&bolt, soft_fill);
                frame.stroke(&bolt, st);
            }
            UiIcon::Devices => {
                let body = Path::rounded_rectangle(
                    p(5.3, 5.3),
                    Size::new(9.4 * k, 9.4 * k),
                    iced::border::Radius::from(2.0 * k),
                );
                frame.stroke(&body, st);
                let die = Path::rounded_rectangle(
                    p(8.0, 8.0),
                    Size::new(4.0 * k, 4.0 * k),
                    iced::border::Radius::from(0.8 * k),
                );
                frame.fill(&die, soft_fill);
                frame.stroke(&die, stroke_round(self.color, (sw * 0.85).max(1.0)));

                let pins = Path::new(|b| {
                    for &coord in &[7.8_f32, 12.2] {
                        b.move_to(p(coord, 2.4));
                        b.line_to(p(coord, 5.3));
                        b.move_to(p(coord, 14.7));
                        b.line_to(p(coord, 17.6));
                        b.move_to(p(2.4, coord));
                        b.line_to(p(5.3, coord));
                        b.move_to(p(14.7, coord));
                        b.line_to(p(17.6, coord));
                    }
                });
                frame.stroke(&pins, st);
            }
            UiIcon::Settings => {
                let cx = ox + 10.0 * k;
                let cy = oy + 10.0 * k;
                let ring = Path::circle(Point::new(cx, cy), 5.3 * k);
                frame.stroke(&ring, st);
                let inner = Path::circle(Point::new(cx, cy), 2.3 * k);
                frame.fill(&inner, soft_fill);
                frame.stroke(&inner, stroke_round(self.color, (sw * 0.9).max(1.1)));
                let teeth = Path::new(|b| {
                    for i in 0..6 {
                        let (sa, ca) = ((i as f32) * PI / 3.0).sin_cos();
                        b.move_to(p(10.0 + 5.3 * ca, 10.0 + 5.3 * sa));
                        b.line_to(p(10.0 + 7.7 * ca, 10.0 + 7.7 * sa));
                    }
                });
                frame.stroke(&teeth, stroke_round(self.color, sw * 1.12));
            }
            UiIcon::Customize => {
                let main_star = star4_path(ox + 9.0 * k, oy + 10.8 * k, 6.5 * k, 1.45 * k);
                frame.fill(&main_star, soft_fill);
                frame.stroke(&main_star, st);
                let mini_star = star4_path(ox + 15.4 * k, oy + 4.8 * k, 2.6 * k, 0.65 * k);
                frame.fill(&mini_star, self.color);
            }
            UiIcon::Sparkle => {
                let star = star4_path(ox + 10.0 * k, oy + 10.0 * k, 7.4 * k, 1.65 * k);
                frame.fill(&star, soft_fill);
                frame.stroke(&star, st);
                frame.fill(&Path::circle(p(15.6, 4.6), 1.05 * k), self.color);
                frame.fill(&Path::circle(p(4.6, 15.4), 0.85 * k), self.color);
            }
            UiIcon::Plus => {
                let cross = Path::new(|b| {
                    b.move_to(p(10.0, 3.8));
                    b.line_to(p(10.0, 16.2));
                    b.move_to(p(3.8, 10.0));
                    b.line_to(p(16.2, 10.0));
                });
                frame.stroke(&cross, st);
            }
            UiIcon::Check => {
                let chk = Path::new(|b| {
                    b.move_to(p(3.8, 10.4));
                    b.line_to(p(8.1, 14.8));
                    b.line_to(p(16.4, 5.4));
                });
                frame.stroke(&chk, st);
            }
            UiIcon::Refresh => {
                let cx = ox + 10.0 * k;
                let cy = oy + 10.0 * k;
                let r = 6.3 * k;
                frame.stroke(&arc_path(cx, cy, r, -2.55, -0.35), st);
                frame.stroke(&arc_path(cx, cy, r, 0.59, 2.79), st);

                let heads = Path::new(|b| {
                    b.move_to(p(15.9, 4.2));
                    b.line_to(p(15.9, 7.9));
                    b.line_to(p(12.2, 7.9));
                    b.move_to(p(4.1, 15.8));
                    b.line_to(p(4.1, 12.1));
                    b.line_to(p(7.8, 12.1));
                });
                frame.stroke(&heads, st);
            }
            UiIcon::Expand => {
                let expand = Path::new(|b| {
                    b.move_to(p(12.0, 3.2));
                    b.line_to(p(16.8, 3.2));
                    b.line_to(p(16.8, 8.0));
                    b.move_to(p(8.0, 16.8));
                    b.line_to(p(3.2, 16.8));
                    b.line_to(p(3.2, 12.0));
                    b.move_to(p(16.5, 3.5));
                    b.line_to(p(11.8, 8.2));
                    b.move_to(p(3.5, 16.5));
                    b.line_to(p(8.2, 11.8));
                });
                frame.stroke(&expand, st);
            }
            UiIcon::Minimize => {
                // Picture-in-Picture / Compact Mini-Mode window glyph (clearly distinct from Fullscreen)
                let outer = Path::rounded_rectangle(
                    p(2.6, 3.8),
                    Size::new(14.8 * k, 12.4 * k),
                    iced::border::Radius::from(2.4 * k),
                );
                frame.stroke(&outer, st);
                let pip = Path::rounded_rectangle(
                    p(9.8, 9.6),
                    Size::new(5.6 * k, 4.6 * k),
                    iced::border::Radius::from(1.2 * k),
                );
                frame.fill(&pip, self.color);
            }
            UiIcon::PanelLeft => {
                // Sidebar toggle: window outline with a filled left rail.
                let outer = Path::rounded_rectangle(
                    p(2.6, 3.6),
                    Size::new(14.8 * k, 12.8 * k),
                    iced::border::Radius::from(2.6 * k),
                );
                frame.stroke(&outer, st);
                let rail = Path::rounded_rectangle(
                    p(4.4, 5.4),
                    Size::new(3.6 * k, 9.2 * k),
                    iced::border::Radius::from(1.0 * k),
                );
                frame.fill(&rail, self.color);
            }
            UiIcon::Search => {
                let lens = Path::circle(p(8.9, 8.9), 5.3 * k);
                frame.fill(&lens, soft_fill);
                frame.stroke(&lens, st);
                frame.stroke(&Path::line(p(12.8, 12.8), p(17.0, 17.0)), st);
            }
            UiIcon::Power => {
                let cx = ox + 10.0 * k;
                let cy = oy + 10.7 * k;
                frame.stroke(&arc_path(cx, cy, 6.2 * k, -0.88, PI + 0.88), st);
                frame.stroke(&Path::line(p(10.0, 2.8), p(10.0, 9.8)), st);
            }
            UiIcon::Sliders => {
                let rails = Path::new(|b| {
                    for &(y, kx) in &[(5.2_f32, 7.2_f32), (10.0, 13.0), (14.8, 8.8)] {
                        if kx - 2.3 > 2.8 {
                            b.move_to(p(2.8, y));
                            b.line_to(p(kx - 2.2, y));
                        }
                        if kx + 2.3 < 17.2 {
                            b.move_to(p(kx + 2.2, y));
                            b.line_to(p(17.2, y));
                        }
                    }
                });
                frame.stroke(&rails, st);
                for &(y, kx) in &[(5.2_f32, 7.2_f32), (10.0, 13.0), (14.8, 8.8)] {
                    let knob = Path::circle(p(kx, y), 2.0 * k);
                    frame.fill(&knob, soft_fill);
                    frame.stroke(&knob, st);
                }
            }
            UiIcon::Swap => {
                let swap = Path::new(|b| {
                    b.move_to(p(3.6, 6.8));
                    b.line_to(p(16.4, 6.8));
                    b.move_to(p(13.0, 3.8));
                    b.line_to(p(16.4, 6.8));
                    b.line_to(p(13.0, 9.8));
                    b.move_to(p(16.4, 13.2));
                    b.line_to(p(3.6, 13.2));
                    b.move_to(p(7.0, 10.2));
                    b.line_to(p(3.6, 13.2));
                    b.line_to(p(7.0, 16.2));
                });
                frame.stroke(&swap, st);
            }
            UiIcon::Reset => {
                let cx = ox + 10.2 * k;
                let cy = oy + 10.4 * k;
                frame.stroke(&arc_path(cx, cy, 6.1 * k, -2.35, PI * 1.18), st);
                let head = Path::new(|b| {
                    b.move_to(p(5.2, 3.0));
                    b.line_to(p(5.2, 6.9));
                    b.line_to(p(9.1, 6.9));
                });
                frame.stroke(&head, st);
            }
            UiIcon::Close => {
                let x = Path::new(|b| {
                    b.move_to(p(5.2, 5.2));
                    b.line_to(p(14.8, 14.8));
                    b.move_to(p(14.8, 5.2));
                    b.line_to(p(5.2, 14.8));
                });
                frame.stroke(&x, st);
            }
            UiIcon::ArrowUp => {
                frame.stroke(&Path::line(p(10.0, 16.0), p(10.0, 4.4)), st);
                let head = Path::new(|b| {
                    b.move_to(p(5.6, 8.8));
                    b.line_to(p(10.0, 4.2));
                    b.line_to(p(14.4, 8.8));
                });
                frame.stroke(&head, st);
            }
            UiIcon::ArrowDown => {
                frame.stroke(&Path::line(p(10.0, 4.0), p(10.0, 15.6)), st);
                let head = Path::new(|b| {
                    b.move_to(p(5.6, 11.2));
                    b.line_to(p(10.0, 15.8));
                    b.line_to(p(14.4, 11.2));
                });
                frame.stroke(&head, st);
            }
            UiIcon::ArrowUpRight => {
                frame.stroke(&Path::line(p(5.4, 14.6), p(14.6, 5.4)), st);
                let head = Path::new(|b| {
                    b.move_to(p(8.4, 5.2));
                    b.line_to(p(14.8, 5.2));
                    b.line_to(p(14.8, 11.6));
                });
                frame.stroke(&head, st);
            }
            UiIcon::ChevronDown => {
                let chev = Path::new(|b| {
                    b.move_to(p(5.2, 7.6));
                    b.line_to(p(10.0, 12.6));
                    b.line_to(p(14.8, 7.6));
                });
                frame.stroke(&chev, st);
            }
            UiIcon::ChevronUp => {
                let chev = Path::new(|b| {
                    b.move_to(p(5.2, 12.4));
                    b.line_to(p(10.0, 7.4));
                    b.line_to(p(14.8, 12.4));
                });
                frame.stroke(&chev, st);
            }
            UiIcon::Record => {
                let outer = Path::circle(p(10.0, 10.0), 6.2 * k);
                frame.stroke(&outer, st);
                frame.fill(&Path::circle(p(10.0, 10.0), 3.1 * k), self.color);
            }
            UiIcon::Stop => {
                let sq = Path::rounded_rectangle(
                    p(5.2, 5.2),
                    Size::new(9.6 * k, 9.6 * k),
                    iced::border::Radius::from(1.8 * k),
                );
                frame.fill(&sq, self.color);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Bioluminescent Firefly Particles (`FireflyParticlesCanvas`)
// ---------------------------------------------------------------------------

/// Bioluminescent drifting golden/rose-pink/mint bokeh fireflies, delicate floating pollen
/// motes, and a warm breathing lantern aura positioned behind the Overview moth's lantern.
pub struct FireflyParticlesCanvas {
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub anim_t: f32,
    pub enabled: bool,
    pub show_lantern_aura: bool,
}

/// Precomputed deterministic particle parameters (zero allocation per frame).
struct FireflySeed {
    base_x: f32,
    base_y: f32,
    amp_x: f32,
    amp_y: f32,
    speed_x: f32,
    speed_y: f32,
    phase: f32,
    pulse_hz: f32,
    radius: f32,
    hue_slot: u8, // 0 = warm lantern gold, 1 = rose-pink / accent, 2 = bioluminescent mint
}

const FIREFLIES: &[FireflySeed] = &[
    FireflySeed { base_x: 0.78, base_y: 0.34, amp_x: 0.036, amp_y: 0.16, speed_x: 0.31, speed_y: 0.43, phase: 0.4, pulse_hz: 0.72, radius: 2.3, hue_slot: 0 },
    FireflySeed { base_x: 0.66, base_y: 0.62, amp_x: 0.042, amp_y: 0.18, speed_x: 0.27, speed_y: 0.37, phase: 1.9, pulse_hz: 0.58, radius: 2.0, hue_slot: 1 },
    FireflySeed { base_x: 0.88, base_y: 0.58, amp_x: 0.028, amp_y: 0.20, speed_x: 0.35, speed_y: 0.49, phase: 3.1, pulse_hz: 0.84, radius: 2.5, hue_slot: 0 },
    FireflySeed { base_x: 0.56, base_y: 0.28, amp_x: 0.038, amp_y: 0.14, speed_x: 0.24, speed_y: 0.34, phase: 4.5, pulse_hz: 0.64, radius: 1.8, hue_slot: 2 },
    FireflySeed { base_x: 0.93, base_y: 0.26, amp_x: 0.024, amp_y: 0.15, speed_x: 0.29, speed_y: 0.41, phase: 2.3, pulse_hz: 0.77, radius: 2.1, hue_slot: 1 },
    FireflySeed { base_x: 0.44, base_y: 0.74, amp_x: 0.045, amp_y: 0.12, speed_x: 0.22, speed_y: 0.31, phase: 5.2, pulse_hz: 0.52, radius: 1.7, hue_slot: 0 },
    FireflySeed { base_x: 0.73, base_y: 0.78, amp_x: 0.034, amp_y: 0.13, speed_x: 0.33, speed_y: 0.39, phase: 0.9, pulse_hz: 0.69, radius: 2.2, hue_slot: 2 },
    FireflySeed { base_x: 0.84, base_y: 0.18, amp_x: 0.030, amp_y: 0.11, speed_x: 0.26, speed_y: 0.45, phase: 3.8, pulse_hz: 0.91, radius: 1.6, hue_slot: 0 },
    FireflySeed { base_x: 0.61, base_y: 0.46, amp_x: 0.032, amp_y: 0.17, speed_x: 0.28, speed_y: 0.36, phase: 1.3, pulse_hz: 0.61, radius: 1.9, hue_slot: 1 },
    FireflySeed { base_x: 0.33, base_y: 0.24, amp_x: 0.040, amp_y: 0.13, speed_x: 0.21, speed_y: 0.29, phase: 2.7, pulse_hz: 0.48, radius: 1.5, hue_slot: 2 },
    FireflySeed { base_x: 0.50, base_y: 0.55, amp_x: 0.035, amp_y: 0.15, speed_x: 0.25, speed_y: 0.42, phase: 5.8, pulse_hz: 0.74, radius: 1.8, hue_slot: 0 },
    FireflySeed { base_x: 0.96, base_y: 0.72, amp_x: 0.018, amp_y: 0.16, speed_x: 0.32, speed_y: 0.38, phase: 4.1, pulse_hz: 0.67, radius: 1.9, hue_slot: 1 },
    FireflySeed { base_x: 0.22, base_y: 0.78, amp_x: 0.030, amp_y: 0.11, speed_x: 0.19, speed_y: 0.27, phase: 0.2, pulse_hz: 0.54, radius: 1.4, hue_slot: 1 },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FireflyCacheKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    brass: u32,
    brass_hi: u32,
    ok: u32,
    is_light: bool,
    firefly: bool,
    accent_override: Option<[u8; 3]>,
    show_lantern_aura: bool,
    t_q: i32,
}

#[derive(Default)]
pub struct FireflyParticlesState {
    cache: canvas::Cache,
    key: Cell<Option<FireflyCacheKey>>,
}

impl<Message> canvas::Program<Message> for FireflyParticlesCanvas {
    type State = FireflyParticlesState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        if !self.enabled || bounds.width < 12.0 || bounds.height < 12.0 {
            return Vec::new();
        }

        let w = bounds.width;
        let h = bounds.height;
        let p = self.palette;
        let firefly = is_firefly_palette(p);
        // Quantize to ~24 FPS so hover/click redraws & 60 FPS caps hit cache cleanly.
        let t_q = (self.anim_t * 24.0).round() as i32;
        let key = FireflyCacheKey {
            w_half: (w * 2.0).round() as i32,
            h_half: (h * 2.0).round() as i32,
            ground: p.ground,
            brass: p.brass,
            brass_hi: p.brass_hi,
            ok: p.ok,
            is_light: p.is_light,
            firefly,
            accent_override: self.accent_override,
            show_lantern_aura: self.show_lantern_aura,
            t_q,
        };
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }

        let geom = state.cache.draw(renderer, bounds.size(), |frame| {
            let t = t_q as f32 / 24.0;
            let (accent, accent_hi) = resolve_accent(p, self.accent_override);

            let gold_col = if self.accent_override.is_some() {
                mix_color(accent_hi, Color::from_rgb8(255, 224, 156), 0.55)
            } else if firefly {
                Color::from_rgb8(255, 212, 138)
            } else {
                accent_hi
            };
            let rose_col = if self.accent_override.is_some() {
                accent
            } else if firefly {
                Color::from_rgb8(244, 166, 198)
            } else {
                accent
            };
            let mint_col = if firefly {
                Color::from_rgb8(165, 226, 208)
            } else {
                rgb(p.ok)
            };

            if self.show_lantern_aura && w > 260.0 {
                let lantern_x = (w - 238.0).clamp(w * 0.50, w - 52.0);
                let lantern_y = h * 0.58;
                let breath = 0.80 + 0.14 * (t * 1.25).sin() + 0.06 * (t * 2.6 + 0.7).cos();
                let aura_r = (h * 0.64).clamp(40.0, 68.0) * (0.94 + 0.06 * breath);
                let center = Point::new(lantern_x, lantern_y);

                fill_bokeh_halo(frame, center, aura_r * 1.06, rose_col, 0.065 * breath, 3);
                fill_bokeh_halo(frame, center, aura_r * 0.74, gold_col, 0.19 * breath, 3);
                fill_bokeh_halo(
                    frame,
                    Point::new(lantern_x + 3.0, lantern_y + 3.0),
                    aura_r * 0.30,
                    Color::from_rgb8(255, 240, 200),
                    0.24 * breath,
                    2,
                );
            }

            let light_mote = if p.is_light { 0.75 } else { 1.0 };
            for i in 0..16 {
                let fi = i as f32;
                let seed_x = ((i * 37 + 13) % 97) as f32 / 97.0;
                let seed_y = ((i * 53 + 29) % 89) as f32 / 89.0;
                let drift_x = (seed_x + t * 0.008 * (0.6 + (i % 3) as f32 * 0.35)).fract();
                let sway_y = (seed_y - t * 0.014 * (0.5 + (i % 4) as f32 * 0.25)).rem_euclid(1.0);
                let x = drift_x * w + (t * 0.7 + fi * 1.3).sin() * 6.0;
                let y = sway_y * h;
                let twinkle = 0.25 + 0.75 * (0.5 + 0.5 * (t * (0.9 + fi * 0.11) + fi * 2.1).sin());
                let col = match i % 3 {
                    0 => gold_col,
                    1 => rose_col,
                    _ => mint_col,
                };
                let alpha = (0.08 + 0.16 * twinkle) * light_mote;
                let r = 0.85 + (i % 3) as f32 * 0.3;
                frame.fill(&Path::circle(Point::new(x, y), r), Color { a: alpha, ..col });
            }

            let light_scale = if p.is_light { 0.70 } else { 1.0 };
            for ff in FIREFLIES {
                let nx = (ff.base_x + (t * ff.speed_x + ff.phase).sin() * ff.amp_x).clamp(0.03, 0.97);
                let ny = (ff.base_y
                    + (t * ff.speed_y + ff.phase * 1.3).cos() * ff.amp_y
                    + (t * ff.speed_x * 0.55 + ff.phase).sin() * 0.05)
                    .clamp(0.08, 0.92);
                let pt = Point::new(nx * w, ny * h);

                let pulse_wave = 0.5 + 0.5 * (t * ff.pulse_hz * PI + ff.phase * 2.0).sin();
                let glow_k = (0.28 + 0.72 * (pulse_wave * pulse_wave.sqrt())) * light_scale;

                let col = match ff.hue_slot {
                    0 => gold_col,
                    1 => rose_col,
                    _ => mint_col,
                };

                fill_bokeh_halo(
                    frame,
                    pt,
                    ff.radius * (5.2 + 2.4 * pulse_wave),
                    col,
                    0.34 * glow_k,
                    2,
                );

                let core_col = mix_color(col, Color::WHITE, 0.55 * pulse_wave + 0.25);
                frame.fill(
                    &Path::circle(pt, ff.radius * (0.72 + 0.32 * pulse_wave)),
                    Color {
                        a: (0.88 * glow_k).clamp(0.0, 0.96),
                        ..core_col
                    },
                );

                if pulse_wave > 0.78 {
                    let spark = ((pulse_wave - 0.78) / 0.22) * light_scale;
                    let arm = ff.radius * (1.8 + 1.4 * spark);
                    let glint_col = Color::from_rgba(1.0, 0.98, 0.94, 0.42 * spark);
                    let glint = Path::new(|b| {
                        b.move_to(Point::new(pt.x - arm, pt.y));
                        b.line_to(Point::new(pt.x + arm, pt.y));
                        b.move_to(Point::new(pt.x, pt.y - arm));
                        b.line_to(Point::new(pt.x, pt.y + arm));
                    });
                    frame.stroke(
                        &glint,
                        Stroke::default()
                            .with_color(glint_col)
                            .with_width(0.75)
                            .with_line_cap(LineCap::Round),
                    );
                }
            }
        });

        vec![geom]
    }
}

// ---------------------------------------------------------------------------
// 4. 24-Band Luminous Audio Spectrum Visualizer (`AudioVisualizerCanvas`)
// ---------------------------------------------------------------------------

/// Sleek 24-band luminous rounded-capsule audio equalizer strip with soft bloom,
/// beat-reactive bass wash, and gravity-decaying falling peak-hold dots.
pub struct AudioVisualizerCanvas {
    pub bands: [f32; 24],
    pub bass: f32,
    pub beat: bool,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AudioTroughKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    well: u32,
    line: u32,
    is_light: bool,
    square_corners: bool,
    active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AudioIdleHintKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    line: u32,
    ink_2: u32,
    is_light: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AudioBarsKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    line: u32,
    brass: u32,
    brass_hi: u32,
    warm: u32,
    ok: u32,
    is_light: bool,
    square_corners: bool,
    firefly: bool,
    accent_override: Option<[u8; 3]>,
    active: bool,
    beat: bool,
    bass_q: i32,
    step_gen: u64,
}

pub struct AudioVisualizerState {
    smooth: RefCell<[f32; 24]>,
    peaks: RefCell<[f32; 24]>,
    idle_phase: Cell<f32>,
    last_step: Cell<Option<Instant>>,
    step_gen: Cell<u64>,
    last_active: Cell<bool>,
    trough_cache: canvas::Cache,
    trough_key: Cell<Option<AudioTroughKey>>,
    bars_cache: canvas::Cache,
    bars_key: Cell<Option<AudioBarsKey>>,
    idle_hint_cache: canvas::Cache,
    idle_hint_key: Cell<Option<AudioIdleHintKey>>,
}

impl Default for AudioVisualizerState {
    fn default() -> Self {
        Self {
            smooth: RefCell::new([0.0; 24]),
            peaks: RefCell::new([0.0; 24]),
            idle_phase: Cell::new(0.0),
            last_step: Cell::new(None),
            step_gen: Cell::new(0),
            last_active: Cell::new(false),
            trough_cache: canvas::Cache::default(),
            trough_key: Cell::new(None),
            bars_cache: canvas::Cache::default(),
            bars_key: Cell::new(None),
            idle_hint_cache: canvas::Cache::default(),
            idle_hint_key: Cell::new(None),
        }
    }
}

impl<Message> canvas::Program<Message> for AudioVisualizerCanvas {
    type State = AudioVisualizerState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let w = bounds.width.max(24.0);
        let h = bounds.height.max(14.0);
        let p = self.palette;
        let firefly = is_firefly_palette(p);
        let glass = p.ground == 0x08070e && !p.is_light;
        let w_half = (w * 2.0).round() as i32;
        let h_half = (h * 2.0).round() as i32;

        let pad_x = 7.0;
        let pad_top = 5.0;
        let pad_bot = 4.0;
        let usable_w = (w - pad_x * 2.0).max(24.0);
        let usable_h = (h - pad_top - pad_bot).max(6.0);
        let base_y = h - pad_bot;
        let r_outer = if p.square_corners {
            0.0
        } else if glass {
            12.0
        } else {
            9.0
        };

        // Layer 1 (CACHED): static trough gradient + border + baseline
        let tkey = AudioTroughKey {
            w_half,
            h_half,
            ground: p.ground,
            well: p.well,
            line: p.line,
            is_light: p.is_light,
            square_corners: p.square_corners,
            active: self.active,
        };
        if state.trough_key.get() != Some(tkey) {
            state.trough_cache.clear();
            state.trough_key.set(Some(tkey));
        }
        let trough_geom = state.trough_cache.draw(renderer, bounds.size(), |frame| {
            if !glass {
                let trough = Path::rounded_rectangle(
                    Point::ORIGIN,
                    Size::new(w, h),
                    iced::border::Radius::from(r_outer),
                );
                let trough_grad = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, h))
                    .add_stop(
                        0.0,
                        mix_color(rgb(p.well), Color::BLACK, if p.is_light { 0.04 } else { 0.22 }),
                    )
                    .add_stop(1.0, rgb(p.well));
                frame.fill(&trough, Fill::from(Gradient::Linear(trough_grad)));
                frame.stroke(
                    &trough,
                    Stroke::default()
                        .with_color(if p.is_light {
                            Color::from_rgba(0.11, 0.11, 0.09, 0.14)
                        } else {
                            Color::from_rgba(1.0, 1.0, 1.0, if self.active { 0.14 } else { 0.09 })
                        })
                        .with_width(1.0),
                );
            }
            frame.stroke(
                &Path::line(Point::new(pad_x, base_y), Point::new(w - pad_x, base_y)),
                Stroke::default()
                    .with_color(if glass {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.08)
                    } else {
                        rgba(p.line, 0.25)
                    })
                    .with_width(0.8),
            );
        });

        // Step smoothing / idle phase at real wall-clock dt (~30 Hz) so extra hover/click
        // redraws never re-tessellate the bars or speed up decay.
        let now = Instant::now();
        let active_changed = state.last_active.get() != self.active;
        let dt_secs = match state.last_step.get() {
            Some(prev) => now.saturating_duration_since(prev).as_secs_f32(),
            None => 1.0 / 30.0,
        };
        let should_step = state.last_step.get().is_none() || active_changed || dt_secs >= 0.028;

        let is_live = if should_step {
            state.last_step.set(Some(now));
            state.last_active.set(self.active);
            let dt_frames = (dt_secs.clamp(0.008, 0.10) * 30.0).clamp(0.25, 3.0);
            let alpha_up = 1.0 - (1.0 - 0.58_f32).powf(dt_frames);
            let alpha_down = 1.0 - (1.0 - 0.24_f32).powf(dt_frames);
            let peak_fall = 0.016 * dt_frames;

            let mut smooth = state.smooth.borrow_mut();
            let mut peaks = state.peaks.borrow_mut();
            let mut any_live = self.active;
            for i in 0..24 {
                let target = if self.active {
                    self.bands[i].clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let prev = smooth[i];
                let alpha = if target > prev { alpha_up } else { alpha_down };
                let next = prev + (target - prev) * alpha;
                smooth[i] = if next < 0.004 { 0.0 } else { next };

                if smooth[i] >= peaks[i] {
                    peaks[i] = smooth[i];
                } else {
                    peaks[i] = (peaks[i] - peak_fall).max(0.0);
                }
                if smooth[i] > 0.015 || peaks[i] > 0.025 {
                    any_live = true;
                }
            }
            if !any_live {
                let phase = (state.idle_phase.get() + 0.045 * dt_frames) % (2.0 * PI * 100.0);
                state.idle_phase.set(phase);
            }
            state.step_gen.set(state.step_gen.get().wrapping_add(1));
            any_live
        } else {
            let smooth = state.smooth.borrow();
            let peaks = state.peaks.borrow();
            self.active
                || smooth.iter().any(|&v| v > 0.015)
                || peaks.iter().any(|&v| v > 0.025)
        };

        let bass_k = if self.active {
            self.bass.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bkey = AudioBarsKey {
            w_half,
            h_half,
            ground: p.ground,
            line: p.line,
            brass: p.brass,
            brass_hi: p.brass_hi,
            warm: p.warm,
            ok: p.ok,
            is_light: p.is_light,
            square_corners: p.square_corners,
            firefly,
            accent_override: self.accent_override,
            active: self.active,
            beat: self.beat,
            bass_q: (bass_k * 32.0).round() as i32,
            step_gen: state.step_gen.get(),
        };
        if state.bars_key.get() != Some(bkey) {
            state.bars_cache.clear();
            state.bars_key.set(Some(bkey));
        }

        let bars_geom = state.bars_cache.draw(renderer, bounds.size(), |frame| {
            let (accent, accent_hi) = resolve_accent(p, self.accent_override);
            if bass_k > 0.08 {
                let beat_boost = if self.beat { 1.35 } else { 1.0 };
                let wash_col = if self.accent_override.is_some() {
                    accent
                } else if firefly {
                    Color::from_rgb8(242, 169, 196)
                } else {
                    accent
                };
                let trough = Path::rounded_rectangle(
                    Point::ORIGIN,
                    Size::new(w, h),
                    iced::border::Radius::from(r_outer),
                );
                let wash = gradient::Linear::new(Point::ORIGIN, Point::new(w * 0.55, 0.0))
                    .add_stop(
                        0.0,
                        Color {
                            a: (0.16 * bass_k * beat_boost).clamp(0.0, 0.28),
                            ..wash_col
                        },
                    )
                    .add_stop(1.0, Color { a: 0.0, ..wash_col });
                frame.fill(&trough, Fill::from(Gradient::Linear(wash)));
            }

            let c_bass = if self.accent_override.is_some() {
                accent
            } else if firefly {
                Color::from_rgb8(244, 143, 177)
            } else {
                accent
            };
            let c_mid = if self.accent_override.is_some() {
                mix_color(accent_hi, rgb(p.warm), 0.45)
            } else if firefly {
                Color::from_rgb8(255, 198, 138)
            } else {
                accent_hi
            };
            let c_treble = if firefly {
                Color::from_rgb8(165, 226, 208)
            } else {
                rgb(p.ok)
            };

            let gap = (usable_w * 0.012).clamp(1.6, 3.0);
            let bar_w = ((usable_w - gap * 23.0) / 24.0).max(2.0);
            let cap_r = if p.square_corners {
                0.0
            } else {
                (bar_w * 0.48).min(3.5)
            };

            if is_live {
                let smooth = state.smooth.borrow();
                let peaks = state.peaks.borrow();
                let mut quiet_ticks = [0.0_f32; 24];
                let mut quiet_len = 0usize;
                for i in 0..24 {
                    let f = i as f32 / 23.0;
                    let bar_col = if f < 0.5 {
                        mix_color(c_bass, c_mid, f * 2.0)
                    } else {
                        mix_color(c_mid, c_treble, (f - 0.5) * 2.0)
                    };

                    let x = pad_x + i as f32 * (bar_w + gap);
                    let lvl = smooth[i];
                    let peak = peaks[i];

                    if lvl > 0.01 {
                        let bh = (usable_h * lvl).max(3.0);
                        let y = base_y - bh;

                        if !p.square_corners {
                            let bloom_rect = Path::rounded_rectangle(
                                Point::new(x - 1.2, (y - 1.2).max(pad_top - 1.0)),
                                Size::new(bar_w + 2.4, (bh + 2.0).min(usable_h + 1.5)),
                                iced::border::Radius::from(cap_r + 1.0),
                            );
                            frame.fill(
                                &bloom_rect,
                                Color {
                                    a: (0.14 + 0.16 * lvl).clamp(0.0, 0.30),
                                    ..bar_col
                                },
                            );
                        }

                        let bar_rect = Path::rounded_rectangle(
                            Point::new(x, y),
                            Size::new(bar_w, bh),
                            iced::border::Radius::from(cap_r),
                        );
                        let bar_grad = gradient::Linear::new(Point::new(x, base_y), Point::new(x, y))
                            .add_stop(0.0, Color { a: 0.62, ..bar_col })
                            .add_stop(0.75, bar_col)
                            .add_stop(1.0, mix_color(bar_col, Color::WHITE, 0.38));
                        frame.fill(&bar_rect, Fill::from(Gradient::Linear(bar_grad)));
                    } else {
                        quiet_ticks[quiet_len] = x;
                        quiet_len += 1;
                    }

                    if peak > 0.04 {
                        let py = (base_y - usable_h * peak - 2.2).clamp(pad_top * 0.5, base_y - 3.0);
                        let dot_r = (bar_w * 0.38).clamp(1.2, 2.3);
                        let dot_center = Point::new(x + bar_w * 0.5, py);
                        let dot_alpha = (peak * 1.4).clamp(0.25, 0.96);
                        let peak_col = mix_color(bar_col, Color::WHITE, 0.65);
                        if !p.square_corners {
                            frame.fill(
                                &Path::circle(dot_center, dot_r * 2.1),
                                Color {
                                    a: 0.22 * dot_alpha,
                                    ..bar_col
                                },
                            );
                        }
                        frame.fill(
                            &Path::circle(dot_center, dot_r),
                            Color {
                                a: dot_alpha,
                                ..peak_col
                            },
                        );
                    }
                }
                if quiet_len > 0 {
                    let tick_h = 2.6;
                    let tick_rad = iced::border::Radius::from(cap_r.min(1.2));
                    let ticks_path = Path::new(|b| {
                        for &x in &quiet_ticks[..quiet_len] {
                            b.rounded_rectangle(
                                Point::new(x, base_y - tick_h),
                                Size::new(bar_w, tick_h),
                                tick_rad,
                            );
                        }
                    });
                    frame.fill(
                        &ticks_path,
                        if glass {
                            Color::from_rgba(1.0, 1.0, 1.0, 0.10)
                        } else {
                            rgba(p.line, 0.38)
                        },
                    );
                }
            } else {
                let phase = state.idle_phase.get();
                for i in 0..24 {
                    let f = i as f32 / 23.0;
                    let bar_col = if f < 0.5 {
                        mix_color(c_bass, c_mid, f * 2.0)
                    } else {
                        mix_color(c_mid, c_treble, (f - 0.5) * 2.0)
                    };
                    let x = pad_x + i as f32 * (bar_w + gap);
                    let arch = 0.65 + 0.35 * (f * PI).sin();
                    let wave = 0.5
                        + 0.34 * (f * 4.2 - phase).sin()
                        + 0.16 * (f * 8.5 + phase * 0.65).cos();
                    let idle_lvl = (0.14 + 0.22 * wave * arch).clamp(0.12, 0.38);
                    let bh = (usable_h * idle_lvl).max(3.5);
                    let y = base_y - bh;

                    let bar_rect = Path::rounded_rectangle(
                        Point::new(x, y),
                        Size::new(bar_w, bh),
                        iced::border::Radius::from(cap_r),
                    );
                    let bar_grad = gradient::Linear::new(Point::new(x, base_y), Point::new(x, y))
                        .add_stop(0.0, Color { a: 0.14, ..bar_col })
                        .add_stop(1.0, Color { a: 0.36, ..bar_col });
                    frame.fill(&bar_rect, Fill::from(Gradient::Linear(bar_grad)));

                    let dot_r = (bar_w * 0.30).clamp(1.0, 1.8);
                    frame.fill(
                        &Path::circle(Point::new(x + bar_w * 0.5, (y - 2.0).max(pad_top)), dot_r),
                        Color {
                            a: 0.34,
                            ..mix_color(bar_col, Color::WHITE, 0.45)
                        },
                    );
                }
            }
        });

        if !is_live && w >= 220.0 && h >= 28.0 {
            let hkey = AudioIdleHintKey {
                w_half,
                h_half,
                ground: p.ground,
                line: p.line,
                ink_2: p.ink_2,
                is_light: p.is_light,
            };
            if state.idle_hint_key.get() != Some(hkey) {
                state.idle_hint_cache.clear();
                state.idle_hint_key.set(Some(hkey));
            }
            let hint_geom = state.idle_hint_cache.draw(renderer, bounds.size(), |frame| {
                let hint = if w >= 330.0 {
                    "Enable Test beat or add a music layer for live EQ"
                } else {
                    "Enable Test beat for live EQ"
                };
                let pill_w = (hint.len() as f32 * 5.6 + 18.0).min(w - 20.0);
                let pill_h = 18.0;
                let px = (w - pill_w) * 0.5;
                let py = (h - pill_h) * 0.42;
                let pill = Path::rounded_rectangle(
                    Point::new(px, py),
                    Size::new(pill_w, pill_h),
                    iced::border::Radius::from(999.0),
                );
                frame.fill(
                    &pill,
                    if glass {
                        Color::from_rgba(0.035, 0.03, 0.06, 0.70)
                    } else {
                        rgba(p.ground, 0.80)
                    },
                );
                frame.stroke(
                    &pill,
                    Stroke::default()
                        .with_color(if glass {
                            Color::from_rgba(1.0, 1.0, 1.0, 0.16)
                        } else {
                            rgba(p.line, 0.45)
                        })
                        .with_width(if glass { 1.0 } else { 0.8 }),
                );
                frame.fill_text(canvas::Text {
                    content: hint.to_string(),
                    position: Point::new(w * 0.5, py + pill_h * 0.5),
                    color: rgba(p.ink_2, 0.86),
                    size: iced::Pixels(10.0),
                    align_x: iced::widget::text::Alignment::Center,
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            });
            return vec![trough_geom, bars_geom, hint_geom];
        }

        vec![trough_geom, bars_geom]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_backdrop_handle_sizes_and_contrast_black() {
        assert_eq!(DesignId::ALL.len(), 15);
        for &design in &DesignId::ALL {
            let rgba = build_backdrop_rgba(design, None);
            assert_eq!(rgba.len(), (BACKDROP_W * BACKDROP_H * 4) as usize);
            let _handle = build_backdrop_handle(design, None);
            let _handle_ov = build_backdrop_handle(design, Some([244, 143, 177]));
        }

        let contrast = build_backdrop_rgba(DesignId::Contrast, Some([244, 143, 177]));
        assert!(
            contrast
                .as_chunks::<4>()
                .0
                .iter()
                .all(|px| *px == [0, 0, 0, 255])
        );
    }

    #[test]
    fn motes_grid_cache_key_stable_and_sensitive_to_design_size_and_grid() {
        let k1 = motes_grid_cache_key(2048.0, 1152.0, DesignId::Firefly, true);
        let k2 = motes_grid_cache_key(2048.2, 1151.9, DesignId::Firefly, true);
        assert_eq!(k1, k2);

        let k_resize = motes_grid_cache_key(1440.0, 900.0, DesignId::Firefly, true);
        let k_design = motes_grid_cache_key(2048.0, 1152.0, DesignId::Midnight, true);
        let k_grid_off = motes_grid_cache_key(2048.0, 1152.0, DesignId::Firefly, false);
        assert_ne!(k1, k_resize);
        assert_ne!(k1, k_design);
        assert_ne!(k1, k_grid_off);

        let mk_static = motes_static_cache_key(2048.0, 1152.0, DesignId::Firefly, None, false);
        let mk_anim = motes_static_cache_key(2048.0, 1152.0, DesignId::Firefly, None, true);
        assert_ne!(mk_static, mk_anim);

        let _motes = BackdropMotesCanvas {
            design: DesignId::Firefly,
            accent_override: None,
            phase: 1.5,
            show_grid: true,
            animated: true,
        };
    }

    #[test]
    fn ui_icon_canvas_constructs_all_variants() {
        assert_eq!(UiIcon::ALL.len(), 28);
        for &icon in &UiIcon::ALL {
            let _el: Element<'static, ()> = icon_canvas(icon, Color::WHITE, 15.0);
        }
    }

    #[test]
    fn backdrop_luts_match_exact_math_within_one_lsb() {
        let srgb_lut = linear_to_srgb_u16_lut();
        for i in 0..8192 {
            let lin = (i as f32 + 0.5) / 8192.0;
            let exact_255 = linear_to_srgb_ch(lin) * 255.0;
            for &d_u16 in &BAYER_DITHER_U16[i & 3] {
                let d_f = (d_u16 as f32 / 256.0) - 0.5;
                let exact_u8 = (exact_255 + d_f).clamp(0.0, 255.0).round() as u8;
                let fast_u8 = linear_to_srgb_dithered_u8(lin, d_u16, srgb_lut);
                assert!(
                    exact_u8.abs_diff(fast_u8) <= 1,
                    "sRGB u16 LUT mismatch at {lin}: exact={exact_u8}, fast={fast_u8}"
                );
            }
        }
        // Verify precomputed nebula spans & profiles cover all in-radius pixels accurately
        let neb_geo = nebula_geometry_tables();
        assert!(!neb_geo.bell2.is_empty());
        assert_eq!(neb_geo.bell2.len(), neb_geo.f_sqrt.len());
        assert!(neb_geo.bell2.iter().all(|&v| (0.0..=1.0).contains(&v)));
        assert!(neb_geo.f_sqrt.iter().all(|&v| (0.0..=1.0).contains(&v)));
        // Spot-check all key backdrop designs produce opaque valid RGBA buffers
        for &design in &[
            DesignId::Aurora,
            DesignId::Firefly,
            DesignId::Nightlight,
            DesignId::Graphite,
            DesignId::Paper,
        ] {
            let px = build_backdrop_rgba(design, Some([180, 120, 240]));
            assert_eq!(px.len(), (BACKDROP_W * BACKDROP_H * 4) as usize);
            assert!(px.as_chunks::<4>().0.iter().all(|c| c[3] == 255));
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[test]
    fn avx2_lin_to_srgb_suppresses_nan_and_clamps_infinities() {
        if !has_avx2_fma() {
            return;
        }
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;

        let mut out = [0i32; 8];
        unsafe {
            let lin = _mm256_setr_ps(
                f32::NAN,
                f32::NEG_INFINITY,
                -0.5,
                0.0,
                0.5,
                1.0,
                f32::INFINITY,
                f32::from_bits(0x7FC0_1234),
            );
            let dither = _mm256_set1_ps(0.5);
            let res = backdrop_avx2::lin_to_srgb_255_avx2(lin, dither);
            _mm256_storeu_si256(out.as_mut_ptr() as *mut __m256i, res);

            // Also verify NaN dither cannot escape [0, 255]
            let nan_dither = _mm256_set1_ps(f32::NAN);
            let res_nan_d = backdrop_avx2::lin_to_srgb_255_avx2(_mm256_set1_ps(0.5), nan_dither);
            let mut out_nan_d = [0i32; 8];
            _mm256_storeu_si256(out_nan_d.as_mut_ptr() as *mut __m256i, res_nan_d);
            assert!(out_nan_d.iter().all(|&v| (0..=255).contains(&v)));
        }
        assert!(
            out.iter().all(|&v| (0..=255).contains(&v)),
            "expected all lanes in 0..=255, got {out:?}"
        );
        assert_eq!(out[1], 0);
        assert_eq!(out[2], 0);
        assert_eq!(out[3], 0);
        assert_eq!(out[5], 255);
        assert_eq!(out[6], 255);
    }
}
