//! Nightlight's live accent: the interface takes its accent colour from what the rig is
//! showing. The scene's primary colour is tuned for legibility on the dark ground (lightness
//! and saturation clamped, greys and white fall back to the design's own accent) and every
//! change crossfades over roughly 400 ms instead of snapping.

use airglow_core::config::SceneConfig;
use airglow_core::effects::EffectId;

/// Picks the colour that represents the current scene, before legibility tuning.
fn scene_colour(scene: &SceneConfig) -> Option<[u8; 3]> {
    if !scene.on {
        return None;
    }
    match scene.effect {
        EffectId::Off => None,
        // Multi-colour effects have no single "primary": use the first palette stop if the
        // user picked one, otherwise keep the design accent (stable, no constant repaints).
        EffectId::Rainbow | EffectId::Cycle | EffectId::Spectrum | EffectId::Screen => {
            scene.params.colors.first().copied()
        }
        EffectId::Studio => scene
            .studio_stack
            .layers
            .iter()
            .find(|l| l.enabled)
            .or_else(|| scene.studio_stack.layers.first())
            .map(|l| l.color),
        eff if eff.is_journey() => eff
            .signature_colors()
            .map(|(c1, _)| airglow_core::journeys::rotate_hue_u8(c1, scene.params.hue_shift)),
        _ => Some(scene.params.color),
    }
}

fn to_hsl(c: [u8; 3]) -> (f32, f32, f32) {
    let r = c[0] as f32 / 255.0;
    let g = c[1] as f32 / 255.0;
    let b = c[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if (max - min).abs() < f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, l)
}

fn from_hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= 0.0 {
        return [l, l, l];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f32| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [hue(h + 1.0 / 3.0), hue(h), hue(h - 1.0 / 3.0)]
}

fn rel_luminance(c: [f32; 3]) -> f32 {
    let lin = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// Tunes an LED colour into a legible UI accent for a dark ground, or `None` when it carries
/// too little hue to be an accent (white, grey, near-black).
pub fn tune_for_ui(c: [u8; 3]) -> Option<[u8; 3]> {
    let (h, s, l) = to_hsl(c);
    if s < 0.16 || !(0.06..=0.97).contains(&l) {
        return None;
    }
    let s2 = s.clamp(0.58, 0.92);
    let mut l2 = l.clamp(0.60, 0.72);
    // Deep blues and violets read darker than their HSL lightness: lift them until dark
    // text on an accent fill and accent text on the ground both stay readable.
    let mut rgbf = from_hsl(h, s2, l2);
    let mut guard = 0;
    while rel_luminance(rgbf) < 0.30 && l2 < 0.82 && guard < 16 {
        l2 += 0.015;
        rgbf = from_hsl(h, s2, l2);
        guard += 1;
    }
    Some([
        (rgbf[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgbf[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (rgbf[2] * 255.0).round().clamp(0.0, 255.0) as u8,
    ])
}

/// Crossfading accent state owned by the app.
#[derive(Debug, Clone)]
pub struct LiveAccent {
    shown: [f32; 3],
    target: [f32; 3],
    default: [u8; 3],
    animating: bool,
}

impl LiveAccent {
    pub fn new(default_hex: u32) -> Self {
        let d = hex_arr(default_hex);
        let f = [d[0] as f32, d[1] as f32, d[2] as f32];
        Self {
            shown: f,
            target: f,
            default: d,
            animating: false,
        }
    }

    /// Points the accent at the scene's colour (or the design default). With `instant`, the
    /// shown colour jumps there (first frame, design switch).
    pub fn retarget(&mut self, scene: &SceneConfig, default_hex: u32, instant: bool) {
        self.default = hex_arr(default_hex);
        let want = scene_colour(scene)
            .and_then(tune_for_ui)
            .unwrap_or(self.default);
        let wf = [want[0] as f32, want[1] as f32, want[2] as f32];
        if instant {
            self.shown = wf;
            self.target = wf;
            self.animating = false;
        } else if wf != self.target || self.animating {
            self.target = wf;
            self.animating = self.distance() > 0.5;
        }
    }

    fn distance(&self) -> f32 {
        (0..3)
            .map(|i| (self.target[i] - self.shown[i]).abs())
            .fold(0.0, f32::max)
    }

    /// Advances the crossfade by `dt` seconds. Returns true while still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.animating {
            return false;
        }
        let k = 1.0 - (-dt.clamp(0.0, 0.25) * 9.0).exp();
        for i in 0..3 {
            self.shown[i] += (self.target[i] - self.shown[i]) * k;
        }
        if self.distance() <= 0.6 {
            self.shown = self.target;
            self.animating = false;
        }
        self.animating
    }

    pub fn animating(&self) -> bool {
        self.animating
    }

    /// The accent to hand to `DesignTokens` (`None` = design default, so its tuned
    /// highlight and ink stay exactly as designed).
    pub fn current(&self) -> Option<[u8; 3]> {
        let c = [
            self.shown[0].round() as u8,
            self.shown[1].round() as u8,
            self.shown[2].round() as u8,
        ];
        if c == self.default { None } else { Some(c) }
    }
}

fn hex_arr(hex: u32) -> [u8; 3] {
    [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greys_and_white_fall_back_to_design_accent() {
        assert_eq!(tune_for_ui([255, 255, 255]), None);
        assert_eq!(tune_for_ui([128, 128, 128]), None);
        assert_eq!(tune_for_ui([4, 4, 4]), None);
    }

    #[test]
    fn deep_blue_is_lifted_to_a_readable_accent() {
        let c = tune_for_ui([0, 0, 255]).expect("blue is a hue");
        let f = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0];
        assert!(rel_luminance(f) >= 0.29, "{c:?}");
    }

    #[test]
    fn ember_orange_stays_ember() {
        let c = tune_for_ui([0xff, 0x9b, 0x52]).expect("orange");
        assert!(c[0] > c[1] && c[1] > c[2], "{c:?}");
    }

    #[test]
    fn crossfade_settles_on_target() {
        let mut a = LiveAccent::new(0xffa66e);
        let mut scene = SceneConfig {
            on: true,
            effect: EffectId::Solid,
            ..Default::default()
        };
        scene.params.color = [0x30, 0xc0, 0xff];
        a.retarget(&scene, 0xffa66e, false);
        assert!(a.animating());
        for _ in 0..60 {
            a.step(1.0 / 30.0);
        }
        assert!(!a.animating());
        assert_eq!(a.current(), tune_for_ui([0x30, 0xc0, 0xff]));
    }
}
