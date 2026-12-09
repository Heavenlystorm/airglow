//! Frame interpolation for the lighting canvas.
//!
//! The engine publishes LED frames at its own rate (~30 FPS) while the canvas redraws at the
//! UI cap (up to 60 FPS). Drawing the raw frames makes colours step; this keeps a display copy
//! that glides from wherever it was towards each new engine frame over one engine interval, so
//! effects flow at the redraw rate. It costs one engine frame of latency, which is invisible in a
//! preview, and nothing is sent to hardware from here.

use std::sync::Arc;
use std::time::{Duration, Instant};

use airglow_core::engine::ZoneFrame;

/// Shortest and longest engine interval we trust for the glide (spikes are clamped).
const MIN_PERIOD: f32 = 0.012;
const MAX_PERIOD: f32 = 0.120;
/// After this long without a step the display copy is considered stale and callers fall back to
/// the raw engine frames (for example when the canvas is static and no animation tick runs).
const STALE_AFTER: Duration = Duration::from_millis(250);

pub struct StageSmoother {
    /// Engine frames the glide is heading towards.
    target: Arc<Vec<ZoneFrame>>,
    /// Frames handed to the canvas: `target`'s geometry with interpolated colours.
    display: Vec<ZoneFrame>,
    /// Flat float RGB channels (`3 * total_leds`) where the current glide started.
    from: Vec<f32>,
    /// Flat float RGB channels (`3 * total_leds`) currently shown.
    now_rgb: Vec<f32>,
    retarget_at: Instant,
    last_arrival: Option<Instant>,
    /// Smoothed engine frame interval, in seconds.
    period: f32,
    last_step: Option<Instant>,
    /// True once `display` matches `target` so repeated `step()` calls short-circuit in O(1).
    settled: bool,
    /// True when `now_rgb` holds the interpolated float channels from the last `step()`.
    now_rgb_synced: bool,
    /// True when `step()` wrote `now_rgb` after the latest `retarget()`, so the next `retarget()`
    /// can O(1)-swap `from` and `now_rgb` instead of copying 6 KB.
    stepped_since_retarget: bool,
}

impl Default for StageSmoother {
    fn default() -> Self {
        Self {
            target: Arc::new(Vec::new()),
            display: Vec::new(),
            from: Vec::new(),
            now_rgb: Vec::new(),
            retarget_at: Instant::now(),
            last_arrival: None,
            period: 1.0 / 30.0,
            last_step: None,
            settled: true,
            now_rgb_synced: false,
            stepped_since_retarget: false,
        }
    }
}

#[inline]
fn same_shape(a: &[ZoneFrame], b: &[ZoneFrame]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            Arc::ptr_eq(&x.canvas_pos, &y.canvas_pos)
                && Arc::ptr_eq(&x.fan_rings, &y.fan_rings)
                && x.enabled == y.enabled
                && x.colors.len() == y.colors.len()
                && std::mem::discriminant(&x.layout) == std::mem::discriminant(&y.layout)
                && x.zone_id == y.zone_id
        })
}

#[inline(always)]
fn fmadd<const FMA: bool>(a: f32, b: f32, c: f32) -> f32 {
    if FMA {
        a.mul_add(b, c)
    } else {
        a * b + c
    }
}

#[inline(always)]
fn step_glide_slice<const FMA: bool>(
    dst_bytes: &mut [u8],
    tgt_bytes: &[u8],
    from_slice: &[f32],
    now_slice: &mut [f32],
    e: f32,
) {
    for (((dc, &tc), &fr), cur) in dst_bytes
        .iter_mut()
        .zip(tgt_bytes.iter())
        .zip(from_slice.iter())
        .zip(now_slice.iter_mut())
    {
        let v = fmadd::<FMA>(tc as f32 - fr, e, fr);
        *cur = v;
        *dc = (v + 0.5) as u8;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2,fma")]
unsafe fn step_glide_all_avx2(
    display: &mut [ZoneFrame],
    target: &[ZoneFrame],
    from: &[f32],
    now_rgb: &mut [f32],
    e: f32,
) {
    step_glide_all_inner::<true>(display, target, from, now_rgb, e);
}

#[inline(always)]
fn step_glide_all_inner<const FMA: bool>(
    display: &mut [ZoneFrame],
    target: &[ZoneFrame],
    from: &[f32],
    now_rgb: &mut [f32],
    e: f32,
) {
    let total = from.len().min(now_rgb.len());
    let mut offset = 0usize;
    for (dz, tz) in display.iter_mut().zip(target.iter()) {
        let len = dz.colors.len().min(tz.colors.len());
        let ch_len = len * 3;
        let end = offset + ch_len;
        if end <= total {
            step_glide_slice::<FMA>(
                dz.colors[..len].as_flattened_mut(),
                tz.colors[..len].as_flattened(),
                &from[offset..end],
                &mut now_rgb[offset..end],
                e,
            );
        } else {
            dz.colors[..len].copy_from_slice(&tz.colors[..len]);
        }
        offset = end;
    }
}

#[inline]
fn step_glide_all(
    display: &mut [ZoneFrame],
    target: &[ZoneFrame],
    from: &[f32],
    now_rgb: &mut [f32],
    e: f32,
) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        // SAFETY: Runtime feature check confirmed AVX2 + FMA support on this CPU.
        unsafe {
            step_glide_all_avx2(display, target, from, now_rgb, e);
        }
        return;
    }
    step_glide_all_inner::<false>(display, target, from, now_rgb, e);
}

impl StageSmoother {
    /// Points the glide at a newly published engine frame set.
    pub fn retarget(&mut self, frames: &Arc<Vec<ZoneFrame>>, now: Instant) {
        if Arc::ptr_eq(&self.target, frames) {
            return;
        }
        if !same_shape(&self.display, frames) {
            // Zones added, moved, resized or toggled: start over from the new frame.
            self.display = frames.as_ref().clone();
            let total_ch: usize = frames.iter().map(|z| z.colors.len() * 3).sum();
            self.from.clear();
            self.from.reserve(total_ch.saturating_sub(self.from.capacity()));
            for z in frames.iter() {
                for &b in z.colors.as_flattened() {
                    self.from.push(b as f32);
                }
            }
            self.now_rgb.resize(total_ch, 0.0);
            self.target = Arc::clone(frames);
            self.retarget_at = now;
            self.last_arrival = Some(now);
            self.settled = true;
            self.now_rgb_synced = false;
            self.stepped_since_retarget = false;
            return;
        }
        if let Some(prev) = self.last_arrival {
            let dt = now
                .saturating_duration_since(prev)
                .as_secs_f32()
                .clamp(MIN_PERIOD, MAX_PERIOD);
            self.period += (dt - self.period) * 0.25;
        }
        self.last_arrival = Some(now);
        // If already settled and incoming frame has identical RGB data (e.g. Solid / Off),
        // keep `settled = true` and skip all float work.
        if self.settled
            && self
                .display
                .iter()
                .zip(frames.iter())
                .all(|(dz, fz)| dz.colors == fz.colors)
        {
            self.target = Arc::clone(frames);
            return;
        }
        if self.stepped_since_retarget && self.now_rgb_synced {
            // O(1) buffer swap: last frame's `now_rgb` becomes the new glide origin `from`.
            std::mem::swap(&mut self.from, &mut self.now_rgb);
        } else if !self.now_rgb_synced {
            // `display` settled via direct `copy_from_slice`; hydrate `from` directly from it.
            self.from.clear();
            for dz in &self.display {
                for &b in dz.colors.as_flattened() {
                    self.from.push(b as f32);
                }
            }
            if self.now_rgb.len() != self.from.len() {
                self.now_rgb.resize(self.from.len(), 0.0);
            }
            self.now_rgb_synced = true;
        }
        // Else (`!stepped_since_retarget && now_rgb_synced`): no `step()` ran since the previous
        // `retarget()`, so `self.from` already holds the current visual colours — zero work.
        self.target = Arc::clone(frames);
        self.retarget_at = now;
        self.settled = false;
        self.stepped_since_retarget = false;
    }

    /// Advances the glide to `now`. `smooth == false` snaps straight to the target (motion off).
    pub fn step(&mut self, now: Instant, smooth: bool) {
        self.last_step = Some(now);
        if self.settled || (self.display.is_empty() && self.target.is_empty()) {
            return;
        }
        let t = if smooth {
            if now <= self.retarget_at {
                // At `t == 0`, smoothstep `e == 0` so `display` already equals `from`.
                return;
            }
            (now.duration_since(self.retarget_at).as_secs_f32()
                / self.period.max(MIN_PERIOD))
            .min(1.0)
        } else {
            1.0
        };
        if t >= 1.0 {
            for (dz, tz) in self.display.iter_mut().zip(self.target.iter()) {
                let len = dz.colors.len().min(tz.colors.len());
                dz.colors[..len].copy_from_slice(&tz.colors[..len]);
            }
            self.settled = true;
            self.now_rgb_synced = false;
            self.stepped_since_retarget = false;
            return;
        }
        // Ease-out-ish (smoothstep) keeps the arrival soft without overshoot.
        // Because `from` and `tgt` are in `[0, 255]` and `e` is in `[0, 1]`, `v` is strictly
        // bounded within `[0, 255]` without per-channel clamping, enabling flat SIMD vectorization
        // (and 8-wide AVX2+FMA when supported by the CPU).
        let e = t * t * (3.0 - 2.0 * t);
        step_glide_all(&mut self.display, &self.target, &self.from, &mut self.now_rgb, e);
        self.now_rgb_synced = true;
        self.stepped_since_retarget = true;
    }

    /// Frames for the canvas: the interpolated copy while the glide is being stepped, otherwise
    /// the raw engine frames.
    pub fn frames<'a>(&'a self, raw: &'a [ZoneFrame], now: Instant) -> &'a [ZoneFrame] {
        let fresh = self
            .last_step
            .is_some_and(|at| now.saturating_duration_since(at) <= STALE_AFTER);
        if !fresh {
            return raw;
        }
        if (std::ptr::eq(self.target.as_ptr(), raw.as_ptr()) && self.target.len() == raw.len())
            || same_shape(&self.display, raw)
        {
            &self.display
        } else {
            raw
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use airglow_core::geometry::ZoneLayout;

    fn frame(rgb: [u8; 3], pos: &Arc<Vec<[f32; 2]>>, rings: &Arc<Vec<([f32; 2], f32)>>) -> ZoneFrame {
        ZoneFrame {
            zone_id: "z".into(),
            zone_name: "Z".into(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 2,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.2,
                reverse: false,
            },
            canvas_pos: Arc::clone(pos),
            fan_rings: Arc::clone(rings),
            colors: vec![rgb; 2],
        }
    }

    #[test]
    fn glides_between_engine_frames_and_lands_on_target() {
        let pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let rings = Arc::new(vec![]);
        let t0 = Instant::now();
        let mut s = StageSmoother::default();
        s.retarget(&Arc::new(vec![frame([0, 0, 0], &pos, &rings)]), t0);
        s.step(t0, true);
        let t1 = t0 + Duration::from_millis(33);
        let next = Arc::new(vec![frame([200, 100, 0], &pos, &rings)]);
        s.retarget(&next, t1);
        s.step(t1 + Duration::from_millis(16), true);
        let mid = s.frames(&next, t1 + Duration::from_millis(16))[0].colors[0];
        assert!(mid[0] > 0 && mid[0] < 200, "mid-glide colour {mid:?}");
        s.step(t1 + Duration::from_millis(200), true);
        assert_eq!(
            s.frames(&next, t1 + Duration::from_millis(200))[0].colors[0],
            [200, 100, 0]
        );
    }

    #[test]
    fn falls_back_to_raw_frames_when_stale_or_reshaped() {
        let pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let rings = Arc::new(vec![]);
        let t0 = Instant::now();
        let mut s = StageSmoother::default();
        let a = Arc::new(vec![frame([10, 10, 10], &pos, &rings)]);
        s.retarget(&a, t0);
        s.step(t0, true);
        let late = t0 + Duration::from_secs(1);
        assert!(std::ptr::eq(s.frames(&a, late).as_ptr(), a.as_ptr()));
        let other_pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let b = vec![frame([10, 10, 10], &other_pos, &rings)];
        assert!(std::ptr::eq(s.frames(&b, t0).as_ptr(), b.as_ptr()));
    }

    #[test]
    fn motion_off_snaps_to_target() {
        let pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let rings = Arc::new(vec![]);
        let t0 = Instant::now();
        let mut s = StageSmoother::default();
        s.retarget(&Arc::new(vec![frame([0, 0, 0], &pos, &rings)]), t0);
        let next = Arc::new(vec![frame([90, 40, 250], &pos, &rings)]);
        s.retarget(&next, t0 + Duration::from_millis(33));
        s.step(t0 + Duration::from_millis(34), false);
        assert_eq!(s.frames(&next, t0 + Duration::from_millis(34))[0].colors[1], [90, 40, 250]);
    }

    #[test]
    fn settled_identical_retarget_stays_settled_and_preserves_colors() {
        let pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let rings = Arc::new(vec![]);
        let t0 = Instant::now();
        let mut s = StageSmoother::default();
        let a = Arc::new(vec![frame([42, 128, 220], &pos, &rings)]);
        s.retarget(&a, t0);
        s.step(t0, true);
        assert!(s.settled);

        // Identical frame colors keep smoother settled with zero glide restart
        let a_copy = Arc::new(vec![frame([42, 128, 220], &pos, &rings)]);
        let t1 = t0 + Duration::from_millis(33);
        s.retarget(&a_copy, t1);
        assert!(s.settled);
        s.step(t1 + Duration::from_millis(10), true);
        assert_eq!(
            s.frames(&a_copy, t1 + Duration::from_millis(10))[0].colors[0],
            [42, 128, 220]
        );
    }

    #[test]
    fn back_to_back_retarget_and_zero_dt_step_preserve_origin() {
        let pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let rings = Arc::new(vec![]);
        let t0 = Instant::now();
        let mut s = StageSmoother::default();
        let a = Arc::new(vec![frame([0, 0, 0], &pos, &rings)]);
        let b = Arc::new(vec![frame([100, 50, 200], &pos, &rings)]);
        let c = Arc::new(vec![frame([200, 100, 40], &pos, &rings)]);
        s.retarget(&a, t0);
        s.step(t0, true);
        // Retarget to B, step at t=0 (must remain at A), then retarget to C without stepping
        let t1 = t0 + Duration::from_millis(33);
        s.retarget(&b, t1);
        s.step(t1, true);
        assert_eq!(s.frames(&b, t1)[0].colors[0], [0, 0, 0]);
        let t2 = t1 + Duration::from_millis(33);
        s.retarget(&c, t2);
        // Halfway through glide from A -> C (origin must still be [0,0,0], not B!)
        let mid_t = t2 + Duration::from_millis(16);
        s.step(mid_t, true);
        let mid = s.frames(&c, mid_t)[0].colors[0];
        assert!(mid[0] > 20 && mid[0] < 180, "expected mid A->C, got {mid:?}");
        // Next retarget after a step swaps `now_rgb` into `from` cleanly
        let t3 = t2 + Duration::from_millis(33);
        s.retarget(&a, t3);
        s.step(t3, true);
        assert_eq!(s.frames(&a, t3)[0].colors[0], mid);
    }
}
