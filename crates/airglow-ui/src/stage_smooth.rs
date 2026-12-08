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
    /// Float colours where the glide started, per LED across all zones.
    from: Vec<[f32; 3]>,
    /// Float colours currently shown, per LED across all zones.
    now_rgb: Vec<[f32; 3]>,
    retarget_at: Instant,
    last_arrival: Option<Instant>,
    /// Smoothed engine frame interval, in seconds.
    period: f32,
    last_step: Option<Instant>,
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
        }
    }
}

fn same_shape(a: &[ZoneFrame], b: &[ZoneFrame]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.zone_id == y.zone_id
                && x.enabled == y.enabled
                && x.colors.len() == y.colors.len()
                && x.layout == y.layout
                && Arc::ptr_eq(&x.canvas_pos, &y.canvas_pos)
                && Arc::ptr_eq(&x.fan_rings, &y.fan_rings)
        })
}

fn to_f(c: [u8; 3]) -> [f32; 3] {
    [c[0] as f32, c[1] as f32, c[2] as f32]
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
            self.now_rgb = frames
                .iter()
                .flat_map(|z| z.colors.iter().copied().map(to_f))
                .collect();
            self.from = self.now_rgb.clone();
            self.target = Arc::clone(frames);
            self.retarget_at = now;
            self.last_arrival = Some(now);
            return;
        }
        if let Some(prev) = self.last_arrival {
            let dt = now.duration_since(prev).as_secs_f32().clamp(MIN_PERIOD, MAX_PERIOD);
            self.period += (dt - self.period) * 0.25;
        }
        self.last_arrival = Some(now);
        self.from.clone_from(&self.now_rgb);
        self.target = Arc::clone(frames);
        self.retarget_at = now;
    }

    /// Advances the glide to `now`. `smooth == false` snaps straight to the target (motion off).
    pub fn step(&mut self, now: Instant, smooth: bool) {
        self.last_step = Some(now);
        if self.display.is_empty() && self.target.is_empty() {
            return;
        }
        let t = if smooth {
            (now.duration_since(self.retarget_at).as_secs_f32() / self.period.max(MIN_PERIOD))
                .clamp(0.0, 1.0)
        } else {
            1.0
        };
        // Ease-out-ish (smoothstep) keeps the arrival soft without overshoot.
        let e = t * t * (3.0 - 2.0 * t);
        let mut i = 0usize;
        for (dz, tz) in self.display.iter_mut().zip(self.target.iter()) {
            for (dc, &tc) in dz.colors.iter_mut().zip(tz.colors.iter()) {
                let (Some(from), Some(cur)) = (self.from.get(i), self.now_rgb.get_mut(i)) else {
                    *dc = tc;
                    i += 1;
                    continue;
                };
                let to = to_f(tc);
                for k in 0..3 {
                    cur[k] = from[k] + (to[k] - from[k]) * e;
                }
                *dc = [
                    cur[0].round().clamp(0.0, 255.0) as u8,
                    cur[1].round().clamp(0.0, 255.0) as u8,
                    cur[2].round().clamp(0.0, 255.0) as u8,
                ];
                i += 1;
            }
        }
    }

    /// Frames for the canvas: the interpolated copy while the glide is being stepped, otherwise
    /// the raw engine frames.
    pub fn frames<'a>(&'a self, raw: &'a [ZoneFrame], now: Instant) -> &'a [ZoneFrame] {
        let fresh = self
            .last_step
            .is_some_and(|at| now.duration_since(at) <= STALE_AFTER);
        if fresh && same_shape(&self.display, raw) {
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
}
