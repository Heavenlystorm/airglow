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
    /// Flat Q8.7 fixed-point RGB channels (`3 * total_leds`, `0..=32640`) where the current glide started.
    from: Vec<i16>,
    /// Flat Q8.7 fixed-point RGB channels (`3 * total_leds`, `0..=32640`) currently shown.
    now_rgb: Vec<i16>,
    retarget_at: Instant,
    last_arrival: Option<Instant>,
    /// Smoothed engine frame interval, in seconds.
    period: f32,
    last_step: Option<Instant>,
    /// True once `display` matches `target` so repeated `step()` calls short-circuit in O(1).
    settled: bool,
    /// True when `now_rgb` holds the interpolated channels from the last `step()`.
    now_rgb_synced: bool,
    /// True when `step()` wrote `now_rgb` after the latest `retarget()`, so the next `retarget()`
    /// can O(1)-swap `from` and `now_rgb` instead of copying.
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
                && x.zone_name == y.zone_name
                && x.colors.len() == y.colors.len()
                && std::mem::discriminant(&x.layout) == std::mem::discriminant(&y.layout)
                && x.zone_id == y.zone_id
        })
}

#[inline(always)]
fn has_avx2() -> bool {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        static DETECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *DETECTED.get_or_init(|| std::arch::is_x86_feature_detected!("avx2"))
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        false
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn step_glide_slice_avx2(
    dst_bytes: &mut [u8],
    tgt_bytes: &[u8],
    from_slice: &[i16],
    now_slice: &mut [i16],
    e_q15: i16,
) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = dst_bytes
        .len()
        .min(tgt_bytes.len())
        .min(from_slice.len())
        .min(now_slice.len());
    let ve = _mm256_set1_epi16(e_q15);
    let vhalf = _mm256_set1_epi16(64);
    let mut i = 0usize;
    while i + 16 <= n {
        unsafe {
            let tgt8 = _mm_loadu_si128(tgt_bytes.as_ptr().add(i) as *const __m128i);
            let tgt16 = _mm256_slli_epi16(_mm256_cvtepu8_epi16(tgt8), 7);
            let fr = _mm256_loadu_si256(from_slice.as_ptr().add(i) as *const __m256i);
            let diff = _mm256_sub_epi16(tgt16, fr);
            let delta = _mm256_mulhrs_epi16(diff, ve);
            let v = _mm256_add_epi16(fr, delta);
            _mm256_storeu_si256(now_slice.as_mut_ptr().add(i) as *mut __m256i, v);
            let rounded = _mm256_srli_epi16(_mm256_add_epi16(v, vhalf), 7);
            let lo = _mm256_castsi256_si128(rounded);
            let hi = _mm256_extracti128_si256(rounded, 1);
            let packed = _mm_packus_epi16(lo, hi);
            _mm_storeu_si128(dst_bytes.as_mut_ptr().add(i) as *mut __m128i, packed);
        }
        i += 16;
    }
    let eq = e_q15 as i32;
    while i < n {
        let fr = from_slice[i] as i32;
        let diff = ((tgt_bytes[i] as i32) << 7) - fr;
        let v = fr + ((diff * eq + 16384) >> 15);
        now_slice[i] = v as i16;
        dst_bytes[i] = ((v + 64) >> 7) as u8;
        i += 1;
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "avx2")]
unsafe fn hydrate_q87_avx2(src: &[u8], dst: &mut [i16]) {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;

    let n = src.len().min(dst.len());
    let mut i = 0usize;
    while i + 16 <= n {
        unsafe {
            let v8 = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
            let v16 = _mm256_slli_epi16(_mm256_cvtepu8_epi16(v8), 7);
            _mm256_storeu_si256(dst.as_mut_ptr().add(i) as *mut __m256i, v16);
        }
        i += 16;
    }
    while i < n {
        dst[i] = (src[i] as i16) << 7;
        i += 1;
    }
}

#[inline(always)]
fn hydrate_from_frames(frames: &[ZoneFrame], out: &mut Vec<i16>) {
    let total_ch: usize = frames.iter().map(|z| z.colors.len() * 3).sum();
    out.resize(total_ch, 0);
    let use_avx2 = has_avx2();
    let mut offset = 0usize;
    for z in frames {
        let src = z.colors.as_flattened();
        let end = offset + src.len();
        let dst = &mut out[offset..end];
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if use_avx2 && src.len() >= 16 {
            unsafe { hydrate_q87_avx2(src, dst) };
            offset = end;
            continue;
        }
        let _ = use_avx2;
        for (d, &b) in dst.iter_mut().zip(src.iter()) {
            *d = (b as i16) << 7;
        }
        offset = end;
    }
}

#[inline(always)]
fn step_glide_slice(
    dst_bytes: &mut [u8],
    tgt_bytes: &[u8],
    from_slice: &[i16],
    now_slice: &mut [i16],
    e_q15: i16,
) {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    if has_avx2() && dst_bytes.len() >= 16 {
        unsafe { step_glide_slice_avx2(dst_bytes, tgt_bytes, from_slice, now_slice, e_q15) };
        return;
    }
    let eq = e_q15 as i32;
    for (((dc, &tc), &fr), cur) in dst_bytes
        .iter_mut()
        .zip(tgt_bytes.iter())
        .zip(from_slice.iter())
        .zip(now_slice.iter_mut())
    {
        let f = fr as i32;
        let diff = ((tc as i32) << 7) - f;
        let v = f + ((diff * eq + 16384) >> 15);
        *cur = v as i16;
        *dc = ((v + 64) >> 7) as u8;
    }
}

#[inline(always)]
fn step_glide_all(
    display: &mut [ZoneFrame],
    target: &[ZoneFrame],
    from: &[i16],
    now_rgb: &mut [i16],
    e: f32,
) {
    let e_q15 = (e * 32768.0 + 0.5).clamp(0.0, 32767.0) as i16;
    let total = from.len().min(now_rgb.len());
    let mut offset = 0usize;
    for (dz, tz) in display.iter_mut().zip(target.iter()) {
        let len = dz.colors.len().min(tz.colors.len());
        let ch_len = len * 3;
        let end = offset + ch_len;
        if end <= total {
            step_glide_slice(
                dz.colors[..len].as_flattened_mut(),
                tz.colors[..len].as_flattened(),
                &from[offset..end],
                &mut now_rgb[offset..end],
                e_q15,
            );
        } else {
            dz.colors[..len].copy_from_slice(&tz.colors[..len]);
        }
        offset = end;
    }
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
            hydrate_from_frames(frames, &mut self.from);
            self.now_rgb.resize(self.from.len(), 0);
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
            hydrate_from_frames(&self.display, &mut self.from);
            if self.now_rgb.len() != self.from.len() {
                self.now_rgb.resize(self.from.len(), 0);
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
        // bounded within `[0, 255]` without per-channel clamping, so the loop needs no per-channel clamping.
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

    #[test]
    fn zone_rename_detected_as_shape_change_and_refreshes_display_name() {
        let pos = Arc::new(vec![[0.0, 0.0], [1.0, 0.0]]);
        let rings = Arc::new(vec![]);
        let t0 = Instant::now();
        let mut s = StageSmoother::default();
        let a = Arc::new(vec![frame([60, 120, 180], &pos, &rings)]);
        s.retarget(&a, t0);
        s.step(t0, true);
        assert_eq!(s.frames(&a, t0)[0].zone_name, "Z");

        let mut renamed = frame([60, 120, 180], &pos, &rings);
        renamed.zone_name = "Front Intake".into();
        let b = Arc::new(vec![renamed]);
        assert!(!same_shape(&a, &b));

        let t1 = t0 + Duration::from_millis(16);
        s.retarget(&b, t1);
        assert_eq!(s.frames(&b, t1)[0].zone_name, "Front Intake");
    }
}
