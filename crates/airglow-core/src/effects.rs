//! Built-in lighting effects and pure-Rust Studio Layer Mode compositor.

use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::f64::consts::TAU as TAU64;
use std::sync::OnceLock;

use crate::config::TempSource;
use crate::fans;
use crate::geometry::ZoneGeometry;
use crate::inputs::{AudioFrame, InputContext};
use crate::journeys::{fast_cos, fast_sin};
#[cfg(target_arch = "x86_64")]
use crate::journeys::has_avx2_fma;
use crate::sensors::SensorSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum EffectId {
    Solid,
    Breathing,
    Cycle,
    Rainbow,
    #[default]
    Gradient,
    Comet,
    Aurora,
    FireflySwarm,
    CelestialOdyssey,
    AbyssalReef,
    TempestNocturne,
    SolarGenesis,
    MeteorShower,
    Heatmap,
    Temperature,
    Screen,
    Spectrum,
    Pulse,
    Studio,
    Off,
}

impl EffectId {
    pub const ALL: [EffectId; 20] = [
        Self::Solid,
        Self::Breathing,
        Self::Cycle,
        Self::Rainbow,
        Self::Gradient,
        Self::Comet,
        Self::Aurora,
        Self::FireflySwarm,
        Self::CelestialOdyssey,
        Self::AbyssalReef,
        Self::TempestNocturne,
        Self::SolarGenesis,
        Self::MeteorShower,
        Self::Heatmap,
        Self::Temperature,
        Self::Screen,
        Self::Spectrum,
        Self::Pulse,
        Self::Studio,
        Self::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Breathing => "Breathing",
            Self::Cycle => "Colour cycle",
            Self::Rainbow => "Rainbow wave",
            Self::Gradient => "Gradient",
            Self::Comet => "Comet",
            Self::Aurora => "Aurora",
            Self::FireflySwarm => "Firefly swarm",
            Self::CelestialOdyssey => "Celestial odyssey",
            Self::AbyssalReef => "Abyssal reef",
            Self::TempestNocturne => "Tempest nocturne",
            Self::SolarGenesis => "Solar genesis",
            Self::MeteorShower => "Meteor shower",
            Self::Heatmap => "Heat map",
            Self::Temperature => "Temperature",
            Self::Screen => "Screen ambience",
            Self::Spectrum => "Music spectrum",
            Self::Pulse => "Music pulse",
            Self::Studio => "Studio layers",
            Self::Off => "Off",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Solid => "One steady colour everywhere.",
            Self::Breathing => "Fades slowly in and out.",
            Self::Cycle => "The whole rig drifts through every colour together.",
            Self::Rainbow => "Bands of colour sweep across every device.",
            Self::Gradient => "Your colours blend across the rig and drift.",
            Self::Comet => "A bright head with a fading tail races around each fan.",
            Self::Aurora => "Silky multi-ribbon northern lights drifting with twinkling stars.",
            Self::FireflySwarm => "Warm lantern fireflies drifting and pulsing softly across the rig.",
            Self::CelestialOdyssey => {
                "A 3½-minute 5-act voyage from starlit nebula birth to pulsar rings and supernova bloom."
            }
            Self::AbyssalReef => {
                "A 3⅓-minute 5-act ocean dive from sunlit aqua caustics to midnight bioluminescence."
            }
            Self::TempestNocturne => {
                "A 3⅔-minute 5-act atmospheric storm from golden dusk through lightning to dawn."
            }
            Self::SolarGenesis => {
                "A 3½-minute 5-act stellar forge from volcanic embers to coronal flares and eclipse."
            }
            Self::MeteorShower => "Diagonal shooting stars with glowing ember tails across the rig.",
            Self::Heatmap => "Spatial thermal gradient shifting with live CPU and GPU temperatures.",
            Self::Temperature => "Shifts from cool blue to hot red with PC temperature.",
            Self::Screen => "Each LED takes the colour of the part of your screen it sits next to.",
            Self::Spectrum => "Bass on the left to treble on the right, glowing with your music.",
            Self::Pulse => "The whole rig flashes with the beat in your chosen colour.",
            Self::Studio => "Multi-layer composited effect built in Studio.",
            Self::Off => "All LEDs dark.",
        }
    }

    pub fn journey_meta(self) -> Option<&'static crate::journeys::JourneyMeta> {
        match self {
            Self::CelestialOdyssey => Some(&crate::journeys::CELESTIAL_ODYSSEY_META),
            Self::AbyssalReef => Some(&crate::journeys::ABYSSAL_REEF_META),
            Self::TempestNocturne => Some(&crate::journeys::TEMPEST_NOCTURNE_META),
            Self::SolarGenesis => Some(&crate::journeys::SOLAR_GENESIS_META),
            _ => None,
        }
    }

    pub fn is_journey(self) -> bool {
        self.journey_meta().is_some()
    }

    pub fn signature_colors(self) -> Option<([u8; 3], [u8; 3])> {
        match self {
            Self::CelestialOdyssey => Some(([154, 108, 255], [76, 228, 255])),
            Self::AbyssalReef => Some(([46, 224, 212], [74, 118, 255])),
            Self::TempestNocturne => Some(([116, 178, 255], [255, 166, 98])),
            Self::SolarGenesis => Some(([255, 152, 54], [238, 62, 74])),
            _ => None,
        }
    }

    pub fn is_animated(self) -> bool {
        !matches!(self, Self::Solid | Self::Off)
    }

    pub fn needs_screen(self) -> bool {
        matches!(self, Self::Screen)
    }

    pub fn needs_audio(self) -> bool {
        matches!(self, Self::Spectrum | Self::Pulse)
    }
}

/// Curated 3-stop RGB color harmony palette usable in Lighting and Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorHarmony {
    pub name: &'static str,
    pub colors: [[u8; 3]; 3],
}

pub const HARMONIES: &[ColorHarmony] = &[
    ColorHarmony {
        name: "Firefly Dusk",
        colors: [[244, 143, 177], [255, 195, 139], [165, 222, 206]],
    },
    ColorHarmony {
        name: "Cherry Blossom",
        colors: [[255, 92, 138], [255, 179, 209], [206, 147, 216]],
    },
    ColorHarmony {
        name: "Northern Lights",
        colors: [[66, 245, 185], [107, 203, 247], [164, 110, 255]],
    },
    ColorHarmony {
        name: "Rose Quartz",
        colors: [[244, 143, 177], [232, 165, 152], [197, 155, 255]],
    },
    ColorHarmony {
        name: "Sunset Coral",
        colors: [[255, 107, 107], [255, 166, 107], [255, 217, 125]],
    },
    ColorHarmony {
        name: "Cyber Vapor",
        colors: [[255, 47, 180], [138, 61, 255], [0, 229, 255]],
    },
    ColorHarmony {
        name: "Mint Aurora",
        colors: [[124, 232, 200], [72, 202, 228], [199, 249, 204]],
    },
    ColorHarmony {
        name: "Amber Workshop",
        colors: [[255, 179, 71], [236, 122, 46], [255, 224, 158]],
    },
    ColorHarmony {
        name: "Deep Ocean",
        colors: [[0, 150, 255], [0, 212, 190], [67, 97, 238]],
    },
    ColorHarmony {
        name: "Tokyo Neon",
        colors: [[255, 42, 133], [0, 245, 212], [254, 228, 64]],
    },
];

fn default_sensitivity() -> u8 {
    60
}

fn default_floor() -> u8 {
    10
}

fn default_hot_color() -> [u8; 3] {
    [255, 34, 0]
}

fn default_display() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneParams {
    pub color: [u8; 3],
    pub secondary: [u8; 3],
    pub colors: Vec<[u8; 3]>,
    pub speed: u8,
    pub angle: u16,
    pub size: u8,
    pub saturation: u8,
    pub tail: u8,
    pub reverse: bool,
    pub cool_temp: u8,
    pub hot_temp: u8,
    #[serde(default)]
    pub mirror: bool,
    #[serde(default = "default_display")]
    pub display: u8,
    #[serde(default = "default_sensitivity")]
    pub sensitivity: u8,
    #[serde(default)]
    pub hue_shift: u16,
    #[serde(default = "default_floor")]
    pub floor: u8,
    #[serde(default)]
    pub temp_source: TempSource,
    #[serde(default = "default_hot_color")]
    pub hot_color: [u8; 3],
}

impl Default for SceneParams {
    fn default() -> Self {
        Self {
            color: [0, 155, 222],
            secondary: [6, 18, 28],
            colors: vec![[255, 47, 180], [47, 91, 255]],
            speed: 40,
            angle: 0,
            size: 50,
            saturation: 100,
            tail: 45,
            reverse: false,
            cool_temp: 40,
            hot_temp: 80,
            mirror: false,
            display: 1,
            sensitivity: 60,
            hue_shift: 0,
            floor: 10,
            temp_source: TempSource::Max,
            hot_color: [255, 34, 0],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    #[default]
    Normal,
    Add,
    Screen,
    Multiply,
}

impl BlendMode {
    pub const ALL: [BlendMode; 4] = [Self::Normal, Self::Add, Self::Screen, Self::Multiply];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Add => "Add",
            Self::Screen => "Screen",
            Self::Multiply => "Multiply",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LayerKind {
    Solid,
    #[default]
    Gradient,
    Rainbow,
    Plasma,
    Wave,
    Scanner,
    Comet,
    Chase,
    Sparkles,
    Breathing,
    Beat,
    Spectrum,
    Bass,
}

impl LayerKind {
    pub const ALL: [LayerKind; 13] = [
        Self::Solid,
        Self::Gradient,
        Self::Rainbow,
        Self::Plasma,
        Self::Wave,
        Self::Scanner,
        Self::Comet,
        Self::Chase,
        Self::Sparkles,
        Self::Breathing,
        Self::Beat,
        Self::Spectrum,
        Self::Bass,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Gradient => "Gradient",
            Self::Rainbow => "Rainbow",
            Self::Plasma => "Plasma",
            Self::Wave => "Wave",
            Self::Scanner => "Scanner",
            Self::Comet => "Comet",
            Self::Chase => "Chase",
            Self::Sparkles => "Sparkles",
            Self::Breathing => "Breathing",
            Self::Beat => "Beat pulse",
            Self::Spectrum => "Spectrum",
            Self::Bass => "Bass glow",
        }
    }

    pub fn is_music(self) -> bool {
        matches!(self, Self::Beat | Self::Spectrum | Self::Bass)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: u64,
    pub kind: LayerKind,
    pub enabled: bool,
    pub blend: BlendMode,
    pub opacity: u8,
    pub color: [u8; 3],
    pub secondary: [u8; 3],
    pub speed: u8,
    pub angle: u16,
    pub scale: u8,
    pub reverse: bool,
    /// Per-layer music reactivity (0..=100).
    #[serde(default)]
    pub react: u8,
}

impl Layer {
    pub fn preset(id: u64, kind: LayerKind) -> Self {
        let (blend, opacity, color, secondary, speed, scale, react) = match kind {
            LayerKind::Solid => (BlendMode::Normal, 100, [0, 155, 222], [12, 18, 28], 30, 50, 0),
            LayerKind::Gradient => (BlendMode::Normal, 100, [255, 47, 180], [47, 91, 255], 25, 55, 0),
            LayerKind::Rainbow => (BlendMode::Normal, 100, [255, 255, 255], [0, 0, 0], 40, 50, 0),
            LayerKind::Plasma => (BlendMode::Normal, 100, [0, 224, 200], [138, 61, 255], 35, 50, 0),
            LayerKind::Wave => (BlendMode::Screen, 70, [255, 255, 255], [0, 0, 0], 45, 50, 0),
            LayerKind::Scanner => (BlendMode::Add, 90, [255, 32, 80], [0, 0, 0], 40, 28, 0),
            LayerKind::Comet => (BlendMode::Add, 95, [255, 235, 190], [6, 18, 28], 45, 45, 0),
            LayerKind::Chase => (BlendMode::Screen, 85, [0, 224, 200], [0, 0, 0], 40, 50, 0),
            LayerKind::Sparkles => (BlendMode::Add, 85, [255, 255, 255], [0, 0, 0], 55, 35, 0),
            LayerKind::Breathing => (BlendMode::Multiply, 100, [255, 90, 31], [0, 0, 0], 30, 50, 0),
            LayerKind::Beat => (BlendMode::Add, 75, [138, 61, 255], [0, 0, 0], 60, 50, 0),
            LayerKind::Spectrum => (BlendMode::Screen, 85, [0, 224, 200], [0, 0, 0], 60, 60, 0),
            LayerKind::Bass => (BlendMode::Add, 70, [255, 47, 180], [0, 0, 0], 60, 60, 0),
        };
        Self {
            id,
            kind,
            enabled: true,
            blend,
            opacity,
            color,
            secondary,
            speed,
            angle: 0,
            scale,
            reverse: false,
            react,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerStack {
    pub name: String,
    pub master_speed: u8,
    pub layers: Vec<Layer>,
    pub next_id: u64,
}

impl Default for LayerStack {
    fn default() -> Self {
        Self {
            name: "Aurora Drift".to_string(),
            master_speed: 100,
            layers: vec![
                Layer::preset(1, LayerKind::Plasma),
                Layer::preset(2, LayerKind::Comet),
            ],
            next_id: 3,
        }
    }
}

impl LayerStack {
    pub fn uses_audio(&self) -> bool {
        self.layers
            .iter()
            .any(|l| l.enabled && (l.kind.is_music() || l.react > 0))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedStudioEffect {
    pub id: String,
    pub name: String,
    pub stack: LayerStack,
}

pub fn default_studio_effects() -> Vec<SavedStudioEffect> {
    vec![
        SavedStudioEffect {
            id: "aurora-drift".to_string(),
            name: "Aurora Drift".to_string(),
            stack: LayerStack {
                name: "Aurora Drift".to_string(),
                master_speed: 100,
                layers: vec![
                    Layer {
                        id: 1,
                        kind: LayerKind::Gradient,
                        enabled: true,
                        blend: BlendMode::Normal,
                        opacity: 100,
                        color: [0, 255, 163],
                        secondary: [47, 91, 255],
                        speed: 18,
                        angle: 20,
                        scale: 45,
                        reverse: false,
                        react: 0,
                    },
                    Layer {
                        id: 2,
                        kind: LayerKind::Plasma,
                        enabled: true,
                        blend: BlendMode::Screen,
                        opacity: 50,
                        color: [0, 224, 200],
                        secondary: [138, 61, 255],
                        speed: 22,
                        angle: 0,
                        scale: 60,
                        reverse: false,
                        react: 0,
                    },
                    Layer {
                        id: 3,
                        kind: LayerKind::Sparkles,
                        enabled: true,
                        blend: BlendMode::Add,
                        opacity: 70,
                        color: [232, 255, 246],
                        secondary: [0, 0, 0],
                        speed: 30,
                        angle: 0,
                        scale: 20,
                        reverse: false,
                        react: 0,
                    },
                ],
                next_id: 4,
            },
        },
        SavedStudioEffect {
            id: "ember-coals".to_string(),
            name: "Ember".to_string(),
            stack: LayerStack {
                name: "Ember".to_string(),
                master_speed: 100,
                layers: vec![
                    Layer {
                        id: 1,
                        kind: LayerKind::Plasma,
                        enabled: true,
                        blend: BlendMode::Normal,
                        opacity: 100,
                        color: [26, 4, 0],
                        secondary: [255, 58, 0],
                        speed: 35,
                        angle: 0,
                        scale: 55,
                        reverse: false,
                        react: 0,
                    },
                    Layer {
                        id: 2,
                        kind: LayerKind::Sparkles,
                        enabled: true,
                        blend: BlendMode::Add,
                        opacity: 80,
                        color: [255, 207, 122],
                        secondary: [0, 0, 0],
                        speed: 60,
                        angle: 0,
                        scale: 25,
                        reverse: false,
                        react: 0,
                    },
                ],
                next_id: 3,
            },
        },
        SavedStudioEffect {
            id: "party-beat".to_string(),
            name: "Party Beat".to_string(),
            stack: LayerStack {
                name: "Party Beat".to_string(),
                master_speed: 100,
                layers: vec![
                    Layer {
                        id: 1,
                        kind: LayerKind::Spectrum,
                        enabled: true,
                        blend: BlendMode::Normal,
                        opacity: 100,
                        color: [138, 61, 255],
                        secondary: [0, 0, 0],
                        speed: 65,
                        angle: 0,
                        scale: 65,
                        reverse: false,
                        react: 0,
                    },
                    Layer {
                        id: 2,
                        kind: LayerKind::Beat,
                        enabled: true,
                        blend: BlendMode::Add,
                        opacity: 60,
                        color: [255, 255, 255],
                        secondary: [0, 0, 0],
                        speed: 60,
                        angle: 0,
                        scale: 45,
                        reverse: false,
                        react: 0,
                    },
                ],
                next_id: 3,
            },
        },
    ]
}

/// Deterministic "Surprise me" Studio layer generator using a splitmix64 PRNG seeded by `seed`.
pub fn surprise_me_stack(seed: u64) -> LayerStack {
    struct Rng(u64);
    impl Rng {
        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
        fn range(&mut self, lo: u64, hi: u64) -> u64 {
            if hi <= lo {
                return lo;
            }
            lo + (self.next_u64() % (hi - lo + 1))
        }
    }

    type SurprisePalette = ([u8; 3], [u8; 3], [u8; 3], &'static str);
    const PALETTES: &[SurprisePalette] = &[
        ([0, 255, 163], [47, 91, 255], [138, 61, 255], "Northern Pulse"),
        ([255, 47, 180], [255, 178, 26], [255, 90, 31], "Solar Flare"),
        ([0, 224, 200], [0, 180, 255], [216, 244, 255], "Arctic Current"),
        ([255, 16, 64], [138, 61, 255], [47, 91, 255], "Neon Overdrive"),
        ([200, 255, 42], [34, 224, 107], [0, 224, 200], "Phosphor Bloom"),
        ([255, 207, 122], [255, 58, 0], [26, 4, 0], "Kiln Ember"),
        ([232, 255, 246], [138, 61, 255], [47, 91, 255], "Starlight Drift"),
        ([255, 178, 26], [255, 90, 31], [255, 47, 180], "Sunset Horizon"),
    ];

    let mut rng = Rng(seed ^ 0xA1B2_C3D4_E5F6_0718);
    let (c0, c1, c2, name) = PALETTES[rng.range(0, (PALETTES.len() - 1) as u64) as usize];

    let base_kinds = [LayerKind::Gradient, LayerKind::Plasma, LayerKind::Rainbow];
    let base_kind = base_kinds[rng.range(0, (base_kinds.len() - 1) as u64) as usize];
    let mut base = Layer::preset(1, base_kind);
    base.color = c0;
    base.secondary = c1;
    base.speed = rng.range(14, 48) as u8;
    base.angle = rng.range(0, 359) as u16;
    base.scale = rng.range(35, 78) as u8;

    let motion_kinds = [
        LayerKind::Wave,
        LayerKind::Scanner,
        LayerKind::Sparkles,
        LayerKind::Comet,
        LayerKind::Chase,
    ];
    let motion_kind = motion_kinds[rng.range(0, (motion_kinds.len() - 1) as u64) as usize];
    let mut motion = Layer::preset(2, motion_kind);
    motion.blend = if rng.range(0, 1) == 0 {
        BlendMode::Add
    } else {
        BlendMode::Screen
    };
    motion.opacity = rng.range(40, 80) as u8;
    motion.color = c2;
    motion.secondary = [5, 7, 13];
    motion.speed = rng.range(20, 62) as u8;
    motion.angle = rng.range(0, 359) as u16;
    motion.scale = rng.range(20, 72) as u8;
    motion.reverse = rng.range(0, 1) == 1;

    let mut layers = vec![base, motion];
    let mut next_id = 3;

    if rng.range(0, 9) < 4 {
        let music_kind = match rng.range(0, 2) {
            0 => LayerKind::Beat,
            1 => LayerKind::Spectrum,
            _ => LayerKind::Bass,
        };
        let mut music = Layer::preset(next_id, music_kind);
        next_id += 1;
        music.color = c0;
        music.opacity = rng.range(45, 75) as u8;
        music.blend = if music_kind == LayerKind::Spectrum {
            BlendMode::Screen
        } else {
            BlendMode::Add
        };
        music.speed = rng.range(50, 80) as u8;
        music.angle = rng.range(0, 359) as u16;
        layers.push(music);
    }

    LayerStack {
        name: name.to_string(),
        master_speed: 100,
        layers,
        next_id,
    }
}

const INV_255: f32 = 1.0 / 255.0;
const INV_TAU64: f64 = 1.0 / TAU64;

pub fn speed_hz(speed: u8, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf(speed as f32 * 0.01)
}

#[inline]
fn rgb_f(c: [u8; 3]) -> [f32; 3] {
    [
        c[0] as f32 * INV_255,
        c[1] as f32 * INV_255,
        c[2] as f32 * INV_255,
    ]
}

#[inline]
fn to_u8(c: [f32; 3]) -> [u8; 3] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

#[inline]
fn floor_i32(x: f32) -> i32 {
    let i = x as i32;
    i - (x < i as f32) as i32
}

#[inline]
fn floor_i64(x: f64) -> i64 {
    let i = x as i64;
    i - (x < i as f64) as i64
}

#[inline]
fn wrap01(x: f32) -> f32 {
    let f = x - floor_i32(x) as f32;
    if f >= 1.0 { 0.0 } else { f }
}

#[inline]
fn wrap01_f64(x: f64) -> f64 {
    if (-1e15..1e15).contains(&x) {
        let f = x - floor_i64(x) as f64;
        if f >= 1.0 { 0.0 } else { f }
    } else {
        x.rem_euclid(1.0)
    }
}

#[inline]
fn wrap_tau_f64(x: f64) -> f32 {
    (wrap01_f64(x * INV_TAU64) * TAU64) as f32
}

#[inline(always)]
fn lerp3_unclamped(a: [f32; 3], b: [f32; 3], f: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

#[inline]
fn scale3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

#[derive(Clone, Copy)]
struct AlongProj {
    cx: f32,
    cy: f32,
}

impl AlongProj {
    #[inline]
    fn new(angle_deg: u16, scale: f32) -> Self {
        let (s, c) = (angle_deg as f32).to_radians().sin_cos();
        Self {
            cx: c * scale,
            cy: s * scale,
        }
    }

    #[inline]
    fn project(self, pos: [f32; 2]) -> f32 {
        pos[0] * self.cx + pos[1] * self.cy
    }
}

#[derive(Clone, Copy)]
struct AlongNormProj {
    cx: f32,
    cy: f32,
    bias: f32,
}

impl AlongNormProj {
    #[inline]
    fn new(angle_deg: u16) -> Self {
        let (s, c) = (angle_deg as f32).to_radians().sin_cos();
        let lo = 0.0f32.min(c).min(s).min(c + s);
        let hi = 0.0f32.max(c).max(s).max(c + s);
        let inv_span = 1.0 / (hi - lo).max(1e-5);
        Self {
            cx: c * inv_span,
            cy: s * inv_span,
            bias: -lo * inv_span,
        }
    }

    #[inline(always)]
    fn project(self, pos: [f32; 2]) -> f32 {
        (pos[0] * self.cx + pos[1] * self.cy + self.bias).clamp(0.0, 1.0)
    }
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
fn pow01_16_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(1.6))
}

#[inline]
fn pow01_18_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(1.8))
}

#[inline]
fn pow01_21_lut() -> &'static [f32; 258] {
    static LUT: OnceLock<[f32; 258]> = OnceLock::new();
    LUT.get_or_init(|| make_pow01_lut(2.1))
}

#[inline(always)]
fn sparkle_hash(idx: u32, bucket: u32) -> f32 {
    let mut x = idx.wrapping_mul(0x9E37_79B9) ^ bucket.wrapping_mul(0x85EB_CA6B);
    x = (x ^ (x >> 13)).wrapping_mul(0xC2B2_AE35);
    let u = x ^ (x >> 16);
    f32::from_bits(0x3F80_0000 | (u >> 9)) - 1.0
}

const STAR_LUT_LEN: usize = 512;

#[inline]
fn aurora_star_lut() -> &'static [f32; STAR_LUT_LEN] {
    static LUT: OnceLock<[f32; STAR_LUT_LEN]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let sh = ((i as f32 * 12.9898 + 78.233).sin() * 43758.547)
                .fract()
                .abs();
            if sh > 0.78 { sh } else { 0.0 }
        })
    })
}

#[inline]
fn meteor_star_lut() -> &'static [i32; STAR_LUT_LEN] {
    static LUT: OnceLock<[i32; STAR_LUT_LEN]> = OnceLock::new();
    LUT.get_or_init(|| {
        std::array::from_fn(|i| {
            let sh = ((i as f32 * 19.31 + 31.7).sin() * 14753.17).fract().abs();
            if sh > 0.84 { -1 } else { 0 }
        })
    })
}

/// Branchless, exact HSV-to-RGB conversion (SIMD auto-vectorizable).
#[inline(always)]
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h = if (-1e6..1e6).contains(&h) {
        wrap01(h)
    } else {
        h.rem_euclid(1.0)
    };
    let h6 = h * 6.0;
    let r = ((h6 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    let g = (2.0 - (h6 - 2.0).abs()).clamp(0.0, 1.0);
    let b = (2.0 - (h6 - 4.0).abs()).clamp(0.0, 1.0);
    let p = v * (1.0 - s);
    let sv = v * s;
    [p + r * sv, p + g * sv, p + b * sv]
}

/// Branchless HSV-to-RGB for `s == 1.0` and bounded `h` (SIMD auto-vectorizable).
#[inline(always)]
fn hsv_full_sat(h: f32, v: f32) -> [f32; 3] {
    let h6 = wrap01(h) * 6.0;
    let r = ((h6 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    let g = (2.0 - (h6 - 2.0).abs()).clamp(0.0, 1.0);
    let b = (2.0 - (h6 - 4.0).abs()).clamp(0.0, 1.0);
    [r * v, g * v, b * v]
}

#[inline(always)]
fn hsv_to_u8_prescaled(h: f32, p255: f32, sv255: f32) -> [u8; 3] {
    let h6 = wrap01(h) * 6.0;
    let r = ((h6 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
    let g = (2.0 - (h6 - 2.0).abs()).clamp(0.0, 1.0);
    let b = (2.0 - (h6 - 4.0).abs()).clamp(0.0, 1.0);
    [
        (p255 + r * sv255 + 0.5) as u8,
        (p255 + g * sv255 + 0.5) as u8,
        (p255 + b * sv255 + 0.5) as u8,
    ]
}

#[inline(always)]
fn blend_uniform(
    buf: &mut [[f32; 3]],
    src: [f32; 3],
    mode: BlendMode,
    alpha: f32,
    overwrite: bool,
) {
    if overwrite {
        buf.fill(src);
        return;
    }
    match mode {
        BlendMode::Normal => {
            let inv = 1.0 - alpha;
            let sr = src[0] * alpha;
            let sg = src[1] * alpha;
            let sb = src[2] * alpha;
            for dst in buf.iter_mut() {
                dst[0] = dst[0] * inv + sr;
                dst[1] = dst[1] * inv + sg;
                dst[2] = dst[2] * inv + sb;
            }
        }
        BlendMode::Add => {
            for dst in buf.iter_mut() {
                dst[0] += ((dst[0] + src[0]).min(1.0) - dst[0]) * alpha;
                dst[1] += ((dst[1] + src[1]).min(1.0) - dst[1]) * alpha;
                dst[2] += ((dst[2] + src[2]).min(1.0) - dst[2]) * alpha;
            }
        }
        BlendMode::Screen => {
            let k0 = src[0] * alpha;
            let k1 = src[1] * alpha;
            let k2 = src[2] * alpha;
            for dst in buf.iter_mut() {
                dst[0] += (1.0 - dst[0]) * k0;
                dst[1] += (1.0 - dst[1]) * k1;
                dst[2] += (1.0 - dst[2]) * k2;
            }
        }
        BlendMode::Multiply => {
            let m0 = 1.0 + (src[0] - 1.0) * alpha;
            let m1 = 1.0 + (src[1] - 1.0) * alpha;
            let m2 = 1.0 + (src[2] - 1.0) * alpha;
            for dst in buf.iter_mut() {
                dst[0] *= m0;
                dst[1] *= m1;
                dst[2] *= m2;
            }
        }
    }
}

#[inline(always)]
fn blend_all(
    buf: &mut [[f32; 3]],
    geom: &ZoneGeometry,
    mode: BlendMode,
    alpha: f32,
    overwrite: bool,
    mut eval: impl FnMut(usize, [f32; 2], f32) -> [f32; 3],
) {
    let n = buf.len().min(geom.norm_pos.len()).min(geom.local.len());
    let dst_s = &mut buf[..n];
    let pos_s = &geom.norm_pos[..n];
    let loc_s = &geom.local[..n];
    if overwrite {
        for (i, ((dst, &pos), &loc)) in dst_s.iter_mut().zip(pos_s).zip(loc_s).enumerate() {
            *dst = eval(i, pos, loc);
        }
        return;
    }
    match mode {
        BlendMode::Normal => {
            for (i, ((dst, &pos), &loc)) in dst_s.iter_mut().zip(pos_s).zip(loc_s).enumerate() {
                let src = eval(i, pos, loc);
                dst[0] += (src[0] - dst[0]) * alpha;
                dst[1] += (src[1] - dst[1]) * alpha;
                dst[2] += (src[2] - dst[2]) * alpha;
            }
        }
        BlendMode::Add => {
            for (i, ((dst, &pos), &loc)) in dst_s.iter_mut().zip(pos_s).zip(loc_s).enumerate() {
                let src = eval(i, pos, loc);
                dst[0] += ((dst[0] + src[0]).min(1.0) - dst[0]) * alpha;
                dst[1] += ((dst[1] + src[1]).min(1.0) - dst[1]) * alpha;
                dst[2] += ((dst[2] + src[2]).min(1.0) - dst[2]) * alpha;
            }
        }
        BlendMode::Screen => {
            for (i, ((dst, &pos), &loc)) in dst_s.iter_mut().zip(pos_s).zip(loc_s).enumerate() {
                let src = eval(i, pos, loc);
                dst[0] += (1.0 - dst[0]) * src[0] * alpha;
                dst[1] += (1.0 - dst[1]) * src[1] * alpha;
                dst[2] += (1.0 - dst[2]) * src[2] * alpha;
            }
        }
        BlendMode::Multiply => {
            for (i, ((dst, &pos), &loc)) in dst_s.iter_mut().zip(pos_s).zip(loc_s).enumerate() {
                let src = eval(i, pos, loc);
                dst[0] += dst[0] * (src[0] - 1.0) * alpha;
                dst[1] += dst[1] * (src[1] - 1.0) * alpha;
                dst[2] += dst[2] * (src[2] - 1.0) * alpha;
            }
        }
    }
}

/// Reusable scratch buffers for zero-allocation per-zone effect rendering.
#[derive(Debug, Default)]
pub struct EffectScratch {
    pub stops: Vec<[f32; 3]>,
    pub studio_buf: Vec<[f32; 3]>,
}

impl EffectScratch {
    pub fn new() -> Self {
        Self::default()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_zone(
    effect: EffectId,
    params: &SceneParams,
    studio: &LayerStack,
    geom: &ZoneGeometry,
    t: f32,
    brightness: u8,
    on: bool,
    sensors: &SensorSnapshot,
) -> Vec<[u8; 3]> {
    render_zone_with_inputs(
        effect,
        params,
        studio,
        geom,
        t,
        brightness,
        on,
        sensors,
        &InputContext::empty(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_zone_with_inputs(
    effect: EffectId,
    params: &SceneParams,
    studio: &LayerStack,
    geom: &ZoneGeometry,
    t: f32,
    brightness: u8,
    on: bool,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
) -> Vec<[u8; 3]> {
    let mut scratch = EffectScratch::new();
    let mut out = Vec::with_capacity(geom.len());
    render_effect_into(
        effect,
        params,
        studio,
        geom,
        t as f64,
        brightness,
        on,
        sensors,
        inputs,
        &mut scratch,
        &mut out,
    );
    out
}

/// Renders a single zone's RGB colors directly into `out`, reusing `out` and `scratch` with
/// zero per-zone heap allocations once warmed up. Accepts `t` in `f64` seconds so long uptimes
/// retain sub-frame phase precision.
#[allow(clippy::too_many_arguments)]
pub fn render_effect_into(
    effect: EffectId,
    params: &SceneParams,
    studio: &LayerStack,
    geom: &ZoneGeometry,
    t: f64,
    brightness: u8,
    on: bool,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    scratch: &mut EffectScratch,
    out: &mut Vec<[u8; 3]>,
) {
    let n = geom.len();
    if out.len() != n {
        out.resize(n, [0, 0, 0]);
    }
    if !on || brightness == 0 || effect == EffectId::Off {
        out.fill([0, 0, 0]);
        return;
    }

    #[cfg(target_arch = "x86_64")]
    if n >= 8
        && has_avx2_fma()
        && unsafe {
            avx2_effects::render_effect_into_avx2(
                effect, params, studio, geom, t, brightness, sensors, inputs, scratch, out,
            )
        }
    {
        return;
    }

    render_effect_into_scalar(
        effect, params, studio, geom, t, brightness, sensors, inputs, scratch, out,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_effect_into_scalar(
    effect: EffectId,
    params: &SceneParams,
    studio: &LayerStack,
    geom: &ZoneGeometry,
    t: f64,
    brightness: u8,
    sensors: &SensorSnapshot,
    inputs: &InputContext,
    scratch: &mut EffectScratch,
    out: &mut Vec<[u8; 3]>,
) {
    let n = geom.len();
    let bright = brightness as f32 * 0.01;
    let b255 = bright * 255.0;

    match effect {
        EffectId::Off => {
            out.fill([0, 0, 0]);
        }
        EffectId::Solid => {
            let c = scale3(rgb_f(params.color), bright);
            out.fill(to_u8(c));
        }
        EffectId::Breathing => {
            let phase = wrap_tau_f64(TAU64 * speed_hz(params.speed, 0.05, 0.6) as f64 * t);
            let k = 0.5 - 0.5 * fast_cos(phase);
            let factor = (0.06 + 0.94 * k * k) * bright;
            let c = scale3(rgb_f(params.color), factor);
            out.fill(to_u8(c));
        }
        EffectId::Cycle => {
            let h = wrap01_f64(speed_hz(params.speed, 0.005, 0.25) as f64 * t) as f32;
            let c = hsv_to_rgb(h, params.saturation as f32 * 0.01, bright);
            out.fill(to_u8(c));
        }
        EffectId::Rainbow => {
            let scale = 0.4 + 2.6 * (1.0 - params.size as f32 * 0.01);
            let sat = params.saturation as f32 * 0.01;
            let shift = wrap01_f64(speed_hz(params.speed, 0.02, 0.8) as f64 * t) as f32;
            let proj = AlongProj::new(params.angle, scale);
            let p255 = b255 * (1.0 - sat);
            let sv255 = b255 * sat;
            for (dst, &pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                *dst = hsv_to_u8_prescaled(proj.project(pos) - shift, p255, sv255);
            }
        }
        EffectId::Gradient => {
            scratch.stops.clear();
            if params.colors.len() >= 2 {
                scratch
                    .stops
                    .extend(params.colors.iter().copied().map(|c| scale3(rgb_f(c), b255)));
            } else {
                scratch.stops.push(scale3(rgb_f(params.color), b255));
                scratch.stops.push(scale3(rgb_f(params.secondary), b255));
            }
            let stops = &scratch.stops;
            let max_seg = stops.len() - 2;
            let seg_scale = (stops.len() - 1) as f32;
            let drift = wrap01_f64(speed_hz(params.speed, 0.005, 0.2) as f64 * t) as f32;
            let proj = AlongProj::new(params.angle, 0.8);
            for (dst, &pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                let mut s = wrap01(proj.project(pos) + drift);
                s = 1.0 - (2.0 * s - 1.0).abs();
                let x = s * seg_scale;
                let idx = (x as usize).min(max_seg);
                let c = lerp3_unclamped(stops[idx], stops[idx + 1], x - idx as f32);
                *dst = [(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8];
            }
        }
        EffectId::Comet => {
            let head = wrap01_f64(speed_hz(params.speed, 0.08, 2.0) as f64 * t) as f32;
            let inv_tail = 1.0 / (0.04 + 0.9 * (params.tail as f32 * 0.01));
            let fg = scale3(rgb_f(params.color), b255);
            let bg = scale3(rgb_f(params.secondary), b255);
            if params.reverse {
                for (dst, &loc) in out.iter_mut().zip(geom.local.iter()) {
                    let mut d = loc - head;
                    if d < 0.0 {
                        d += 1.0;
                    }
                    let u = (1.0 - d * inv_tail).max(0.0);
                    let c = lerp3_unclamped(bg, fg, u * u);
                    *dst = [(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8];
                }
            } else {
                for (dst, &loc) in out.iter_mut().zip(geom.local.iter()) {
                    let mut d = head - loc;
                    if d < 0.0 {
                        d += 1.0;
                    }
                    let u = (1.0 - d * inv_tail).max(0.0);
                    let c = lerp3_unclamped(bg, fg, u * u);
                    *dst = [(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8];
                }
            }
        }
        EffectId::Aurora => {
            let (c0_raw, c1_raw, c2_raw) = if params.colors.len() >= 3 {
                (
                    rgb_f(params.colors[0]),
                    rgb_f(params.colors[1]),
                    rgb_f(params.colors[2]),
                )
            } else if params.colors.len() == 2 {
                (
                    rgb_f(params.colors[0]),
                    [0.24, 0.95, 0.72],
                    rgb_f(params.colors[1]),
                )
            } else {
                ([0.26, 0.96, 0.72], [0.96, 0.56, 0.70], [0.56, 0.36, 1.0])
            };
            let c0 = scale3(c0_raw, b255);
            let c1 = scale3(c1_raw, 0.82 * b255);
            let sky = scale3(c2_raw, 0.14 * b255);
            let sp64 = speed_hz(params.speed, 0.08, 0.95) as f64 * t;
            let sp_11 = wrap_tau_f64(sp64 * 1.1);
            let sp_06 = wrap_tau_f64(sp64 * 0.6);
            let sp_085 = wrap_tau_f64(sp64 * 0.85);
            let sp_05 = wrap_tau_f64(sp64 * 0.5);
            let sp_04 = wrap_tau_f64(sp64 * 0.4);
            let proj = AlongNormProj::new(params.angle);
            let star_lut = aurora_star_lut();
            let lut16 = pow01_16_lut();
            let lut18 = pow01_18_lut();
            let tw_scale = 0.65 * b255;
            for (i, (dst, &pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                let u = proj.project(pos);
                let v = pos[1];
                let w1 =
                    0.5 + 0.5 * (u * 4.2 + sp_11 + (v * 3.1 - sp_06).sin() * 1.4).sin();
                let w2 = 0.5
                    + 0.5
                        * (u * 6.5 - sp_085 + (pos[0] * 2.7 + v * 4.0 + sp_05).cos() * 1.2)
                            .sin();
                let ridge = 0.36 + 0.24 * (u * 3.0 + sp_04).sin();
                let curtain = 0.32 + 0.68 * (1.0 - (v - ridge).abs() * 1.35).clamp(0.0, 1.0);
                let a1 = pow01_lut(lut16, w1) * curtain;
                let a2 = pow01_lut(lut18, w2);
                let mut r = (sky[0] + c0[0] * a1 + c1[0] * a2).min(b255);
                let mut g = (sky[1] + c0[1] * a1 + c1[1] * a2).min(b255);
                let mut b = (sky[2] + c0[2] * a1 + c1[2] * a2).min(b255);
                let star_hash = if i < STAR_LUT_LEN {
                    star_lut[i]
                } else {
                    let sh = ((i as f32 * 12.9898 + 78.233).sin() * 43758.547)
                        .fract()
                        .abs();
                    if sh > 0.78 { sh } else { 0.0 }
                };
                if star_hash > 0.0 {
                    let tw_phase = wrap_tau_f64(t * (1.2 + star_hash as f64 * 2.4) + i as f64);
                    let s = 0.5 + 0.5 * tw_phase.sin();
                    let s2 = s * s;
                    let twinkle = s2 * s2 * tw_scale;
                    r = (r + twinkle).min(b255);
                    g = (g + twinkle * 0.96).min(b255);
                    b = (b + twinkle * 0.90).min(b255);
                }
                *dst = [(r + 0.5) as u8, (g + 0.5) as u8, (b + 0.5) as u8];
            }
        }
        EffectId::FireflySwarm => {
            let base_raw = rgb_f(params.secondary);
            let base = [
                (base_raw[0] * 0.25).max(0.06) * b255,
                (base_raw[1] * 0.22).max(0.04) * b255,
                (base_raw[2] * 0.30).max(0.10) * b255,
            ];
            let palette: [[f32; 3]; 3] = if params.colors.len() >= 3 {
                [
                    rgb_f(params.colors[0]),
                    rgb_f(params.colors[1]),
                    rgb_f(params.colors[2]),
                ]
            } else {
                [
                    [1.0, 0.77, 0.48],  // warm apricot lantern
                    [0.96, 0.56, 0.69], // rose pink bloom
                    [0.65, 0.92, 0.80], // soft bioluminescent mint
                ]
            };
            let rate = speed_hz(params.speed, 0.12, 1.05) as f64;
            let rad = 0.15 + 0.24 * (params.size as f32 * 0.01);
            let rad_sq = rad * rad;
            let inv_rad = 1.0 / rad;
            let mut flies = [([0.0f32; 2], [0.0f32; 3]); 6];
            for (k, slot) in flies.iter_mut().enumerate() {
                let kf = k as f64;
                let px = wrap_tau_f64(t * rate * (0.62 + kf * 0.13) + kf * 1.73);
                let py = wrap_tau_f64(t * rate * (0.49 + kf * 0.17) + kf * 2.41);
                let pp = wrap_tau_f64(t * (0.85 + kf * 0.27) + kf * 1.15);
                let fx = 0.5 + 0.44 * fast_sin(px);
                let fy = 0.5 + 0.42 * fast_cos(py);
                let p_sin = 0.5 + 0.5 * fast_sin(pp);
                let pulse = (0.24 + 0.76 * p_sin * p_sin) * b255;
                *slot = ([fx, fy], scale3(palette[k % 3], pulse));
            }
            let lut21 = pow01_21_lut();
            for (dst, &pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                let mut r = base[0];
                let mut g = base[1];
                let mut b = base[2];
                for &(fpos, fcol_pulsed) in &flies {
                    let dx = pos[0] - fpos[0];
                    let dy = pos[1] - fpos[1];
                    let d2 = dx * dx + dy * dy;
                    if d2 < rad_sq {
                        let glow = pow01_lut(lut21, 1.0 - d2.sqrt() * inv_rad);
                        r = (r + fcol_pulsed[0] * glow).min(b255);
                        g = (g + fcol_pulsed[1] * glow).min(b255);
                        b = (b + fcol_pulsed[2] * glow).min(b255);
                    }
                }
                *dst = [(r + 0.5) as u8, (g + 0.5) as u8, (b + 0.5) as u8];
            }
        }
        EffectId::CelestialOdyssey
        | EffectId::AbyssalReef
        | EffectId::TempestNocturne
        | EffectId::SolarGenesis => {
            if !crate::journeys::render_journey_into(effect, params, geom, t, bright, out) {
                out.fill([0, 0, 0]);
            }
        }
        EffectId::MeteorShower => {
            let eff_angle = if params.angle == 0 { 35 } else { params.angle };
            let (dy, dx) = (eff_angle as f32).to_radians().sin_cos();
            let (px, py) = (-dy, dx);
            let dir_sign = if params.reverse { -1.0 } else { 1.0 };
            let dxs = dx * dir_sign;
            let dys = dy * dir_sign;
            let tail_len = 0.20 + 0.55 * (params.tail as f32 * 0.01);
            let inv_tail_len = 1.0 / tail_len;
            let width = 0.10 + 0.14 * (params.size as f32 * 0.01);
            let inv_width = 1.0 / width;
            let base_raw = rgb_f(params.secondary);
            let bg = [
                (base_raw[0] * 0.20).max(0.03) * b255,
                (base_raw[1] * 0.18).max(0.03) * b255,
                (base_raw[2] * 0.26).max(0.07) * b255,
            ];
            let head_col = if params.colors.len() >= 2 {
                scale3(rgb_f(params.colors[0]), b255)
            } else {
                scale3(rgb_f(params.color), b255)
            };
            let tail_col = if params.colors.len() >= 2 {
                scale3(rgb_f(params.colors[1]), b255)
            } else {
                scale3(rgb_f(params.hot_color), b255)
            };
            let white_hot = [b255, 0.97 * b255, 0.92 * b255];
            let base_rate = speed_hz(params.speed, 0.24, 1.85) as f64;

            let mut meteors = [(0.0f32, 0.0f32); 5];
            for (m, slot) in meteors.iter_mut().enumerate() {
                let mf = m as f64;
                let lane = -0.30 + 0.22 * m as f32;
                let rate = base_rate * (0.82 + 0.12 * mf);
                let head = ((t * rate + mf * 0.41).rem_euclid(1.85) as f32 - 0.25) * dir_sign;
                *slot = (head, lane);
            }

            let star_lut = meteor_star_lut();
            let lut18 = pow01_18_lut();
            let t22 = t * 2.2;
            let glint_scale = 0.35 * b255;
            for (i, (dst, &pos)) in out.iter_mut().zip(geom.norm_pos.iter()).enumerate() {
                let mut r = bg[0];
                let mut g = bg[1];
                let mut b = bg[2];
                let proj = pos[0] * dxs + pos[1] * dys;
                let perp = pos[0] * px + pos[1] * py;
                for &(head, lane) in &meteors {
                    let perp_d = (perp - lane).abs();
                    if perp_d >= width {
                        continue;
                    }
                    let behind = head - proj;
                    if behind >= -0.05 && behind <= tail_len {
                        let along_k = if behind < 0.0 {
                            (1.0 + behind * 20.0).clamp(0.0, 1.0)
                        } else {
                            pow01_lut(lut18, 1.0 - behind * inv_tail_len)
                        };
                        let pk = 1.0 - perp_d * inv_width;
                        let intensity = along_k * pk * pk;
                        let c0 = (1.0 - (behind.abs() * 12.5).min(1.0)).max(0.0);
                        let core = c0 * c0;
                        let ember = lerp3_unclamped(tail_col, head_col, along_k);
                        let streak_col = lerp3_unclamped(ember, white_hot, core * 0.85);
                        r = (r + streak_col[0] * intensity).min(b255);
                        g = (g + streak_col[1] * intensity).min(b255);
                        b = (b + streak_col[2] * intensity).min(b255);
                    }
                }
                let is_star = if i < STAR_LUT_LEN {
                    star_lut[i] != 0
                } else {
                    ((i as f32 * 19.31 + 31.7).sin() * 14753.17).fract().abs() > 0.84
                };
                if is_star {
                    let glint_phase = wrap_tau_f64(t22 + i as f64 * 0.7);
                    let s = 0.5 + 0.5 * fast_sin(glint_phase);
                    let s2 = s * s;
                    let glint = s2 * s2 * glint_scale;
                    r = (r + glint).min(b255);
                    g = (g + glint * 0.95).min(b255);
                    b = (b + glint).min(b255);
                }
                *dst = [(r + 0.5) as u8, (g + 0.5) as u8, (b + 0.5) as u8];
            }
        }
        EffectId::Heatmap => {
            let cpu_t = sensors.cpu_temp.unwrap_or(46.0);
            let gpu_t = sensors.gpu_temp.unwrap_or(42.0);
            let temp_delta = gpu_t - cpu_t;
            let lo = params.cool_temp as f32;
            let hi = (params.hot_temp as f32).max(lo + 1.0);
            let inv_span = 1.0 / (hi - lo);
            let wave_sp = wrap_tau_f64(speed_hz(params.speed, 0.08, 0.75) as f64 * t);
            let hot_scale = if cpu_t >= hi || gpu_t >= hi {
                let hot_phase = wrap_tau_f64(TAU64 * 1.1 * t);
                0.78 + 0.22 * fast_cos(hot_phase)
            } else {
                1.0
            };
            let stops: [[f32; 3]; 4] = [
                scale3([0.36, 0.88, 0.78], b255), // cool mint
                scale3([0.38, 0.70, 1.00], b255), // cool sky blue
                scale3([1.00, 0.75, 0.46], b255), // warm apricot
                scale3([1.00, 0.33, 0.31], b255), // hot coral-crimson
            ];
            for (dst, &pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                let w_gpu = (pos[0] * 0.45
                    + pos[1] * 0.55
                    + 0.07 * (wave_sp + pos[0] * 3.2 - pos[1] * 2.4).sin())
                .clamp(0.0, 1.0);
                let local_temp = cpu_t + temp_delta * w_gpu;
                let frac = ((local_temp - lo) * inv_span).clamp(0.0, 1.0);
                let x = frac * 3.0;
                let idx = (x as usize).min(2);
                let mut col = lerp3_unclamped(stops[idx], stops[idx + 1], x - idx as f32);
                if local_temp >= hi {
                    col = scale3(col, hot_scale);
                }
                *dst = [
                    (col[0] + 0.5) as u8,
                    (col[1] + 0.5) as u8,
                    (col[2] + 0.5) as u8,
                ];
            }
        }
        EffectId::Temperature => {
            let temp = fans::source_temp(sensors, params.temp_source);
            let lo = params.cool_temp as f32;
            let hi = (params.hot_temp as f32).max(lo + 1.0);
            let frac = temp
                .map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let mut c = lerp3_unclamped(rgb_f(params.color), rgb_f(params.hot_color), frac);
            if temp.is_some_and(|v| v >= hi) {
                let hot_phase = wrap_tau_f64(TAU64 * 1.2 * t);
                c = scale3(c, 0.75 + 0.25 * fast_cos(hot_phase));
            }
            out.fill(to_u8(scale3(c, bright)));
        }
        EffectId::Screen => {
            let Some(screen) = inputs.screen.as_ref() else {
                out.fill([0, 0, 0]);
                return;
            };
            let w = screen.width();
            let h = screen.height();
            let pixels = screen.pixels();
            if w == 0 || h == 0 || pixels.len() < w * h {
                out.fill([0, 0, 0]);
                return;
            }
            let max_x = w - 1;
            let max_y = h - 1;
            let fx_scale = max_x as f32;
            let fy_scale = max_y as f32;
            let (x_scale, x_bias) = if params.mirror {
                (-fx_scale, fx_scale + 0.5)
            } else {
                (fx_scale, 0.5)
            };
            let boost = 1.0 + (params.saturation.min(100) as f32) * 0.02;
            const INV_3: f32 = 1.0 / 3.0;
            let c_k = boost * b255;
            let grey_k = (1.0 - boost) * INV_3 * b255;
            for (dst, &pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                let x = pos[0].clamp(0.0, 1.0);
                let y = pos[1].clamp(0.0, 1.0);
                let xi = ((x * x_scale + x_bias) as usize).min(max_x);
                let yi = ((y * fy_scale + 0.5) as usize).min(max_y);
                let rgb = pixels[yi * w + xi];
                let g_off = (rgb[0] + rgb[1] + rgb[2]) * grey_k;
                *dst = [
                    ((rgb[0] * c_k + g_off).clamp(0.0, b255) + 0.5) as u8,
                    ((rgb[1] * c_k + g_off).clamp(0.0, b255) + 0.5) as u8,
                    ((rgb[2] * c_k + g_off).clamp(0.0, b255) + 0.5) as u8,
                ];
            }
        }
        EffectId::Spectrum => {
            let Some(aud) = inputs.audio else {
                out.fill([0, 0, 0]);
                return;
            };
            let gain = 0.4 + 1.6 * (params.sensitivity as f32 * 0.01);
            let hue_base = params.hue_shift as f32 * (1.0 / 360.0) + 0.66;
            let proj = AlongProj::new(params.angle, 1.0);
            let mut band_vals = [0.0f32; crate::inputs::AUDIO_BANDS];
            for (dst, &b) in band_vals.iter_mut().zip(aud.bands.iter()) {
                let lvl = (b * gain).clamp(0.0, 1.0);
                *dst = if lvl > 0.0 { lvl.powf(1.4) * b255 } else { 0.0 };
            }
            let bands_f = crate::inputs::AUDIO_BANDS as f32;
            let max_band = crate::inputs::AUDIO_BANDS - 1;
            for (dst, &pos) in out.iter_mut().zip(geom.norm_pos.iter()) {
                let mut x = proj.project(pos);
                if x >= 1.0 {
                    x = 1.0 - 1e-6;
                }
                x = wrap01(x);
                let v255 = band_vals[((x * bands_f) as usize).min(max_band)];
                *dst = if v255 <= 0.0 {
                    [0, 0, 0]
                } else {
                    hsv_to_u8_prescaled(hue_base - x * 0.66, 0.0, v255)
                };
            }
        }
        EffectId::Pulse => {
            let bass = inputs.audio_bass();
            let gain = 0.4 + 1.6 * (params.sensitivity as f32 * 0.01);
            let k = (bass * gain).clamp(0.0, 1.0);
            let floor = params.floor as f32 * 0.01;
            let c = scale3(rgb_f(params.color), (floor + (1.0 - floor) * k) * bright);
            out.fill(to_u8(c));
        }
        EffectId::Studio => {
            let master_rate = studio.master_speed as f64 * 0.01;
            let st = t * master_rate;
            let aud = inputs.audio_frame();
            if scratch.studio_buf.len() != n {
                scratch.studio_buf.resize(n, [0.0f32; 3]);
            }
            let buf = &mut scratch.studio_buf[..n];
            let mut is_first_layer = true;
            let mut zeroed = false;
            for layer in &studio.layers {
                if !layer.enabled || layer.opacity == 0 {
                    continue;
                }
                let base_alpha = layer.opacity as f32 * 0.01;
                let alpha = if layer.react > 0 {
                    let r_mod = layer.react as f32 * 0.01;
                    let energy = if aud.beat {
                        1.0
                    } else {
                        (aud.bass * 1.4).clamp(0.0, 1.0)
                    };
                    (base_alpha * ((1.0 - 0.65 * r_mod) + 0.65 * r_mod * energy)).clamp(0.0, 1.0)
                } else {
                    base_alpha
                };
                let overwrite =
                    is_first_layer && layer.blend == BlendMode::Normal && alpha >= 1.0 - 1e-6;
                if is_first_layer && !overwrite {
                    buf.fill([0.0f32; 3]);
                    zeroed = true;
                }
                is_first_layer = false;
                apply_studio_layer(layer, geom, st, &aud, alpha, overwrite, buf);
            }
            if is_first_layer && !zeroed {
                out.fill([0, 0, 0]);
                return;
            }
            for (dst, &c) in out.iter_mut().zip(buf.iter()) {
                *dst = [
                    (c[0].clamp(0.0, 1.0) * b255 + 0.5) as u8,
                    (c[1].clamp(0.0, 1.0) * b255 + 0.5) as u8,
                    (c[2].clamp(0.0, 1.0) * b255 + 0.5) as u8,
                ];
            }
        }
    }
}

fn apply_studio_layer(
    layer: &Layer,
    geom: &ZoneGeometry,
    t: f64,
    audio: &AudioFrame,
    alpha: f32,
    overwrite: bool,
    buf: &mut [[f32; 3]],
) {
    let fg = rgb_f(layer.color);
    let bg = rgb_f(layer.secondary);
    let blend = layer.blend;
    match layer.kind {
        LayerKind::Solid => {
            blend_uniform(buf, fg, blend, alpha, overwrite);
        }
        LayerKind::Gradient => {
            let scale = 0.3 + 1.4 * (layer.scale as f32 * 0.01);
            let drift = wrap01_f64(speed_hz(layer.speed, 0.005, 0.25) as f64 * t) as f32;
            let proj = AlongProj::new(layer.angle, scale);
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                let mut s = wrap01(proj.project(pos) + drift);
                s = 1.0 - (2.0 * s - 1.0).abs();
                lerp3_unclamped(fg, bg, s)
            });
        }
        LayerKind::Rainbow => {
            let scale = 0.4 + 2.4 * (1.0 - layer.scale as f32 * 0.01);
            let shift = wrap01_f64(speed_hz(layer.speed, 0.02, 0.8) as f64 * t) as f32;
            let proj = AlongProj::new(layer.angle, scale);
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                hsv_full_sat(proj.project(pos) - shift, 1.0)
            });
        }
        LayerKind::Plasma => {
            let sp64 = speed_hz(layer.speed, 0.2, 1.8) as f64 * t;
            let sp1 = wrap_tau_f64(sp64);
            let sp2 = wrap_tau_f64(sp64 * 0.7);
            let sp3 = wrap_tau_f64(sp64 * 1.1);
            let sc = 2.0 + 6.0 * (layer.scale as f32 * 0.01);
            let sc07 = sc * 0.7;
            const INV_6: f32 = 1.0 / 6.0;
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                let v1 = fast_sin(pos[0] * sc + sp1);
                let v2 = fast_cos(pos[1] * sc - sp2);
                let v3 = fast_sin((pos[0] + pos[1]) * sc07 + sp3);
                let mix = (v1 + v2 + v3) * INV_6 + 0.5;
                lerp3_unclamped(fg, bg, mix.clamp(0.0, 1.0))
            });
        }
        LayerKind::Wave => {
            let freq = 2.0 + 10.0 * (1.0 - layer.scale as f32 * 0.01);
            let shift_tau = wrap01_f64(speed_hz(layer.speed, 0.2, 2.5) as f64 * t) as f32 * TAU;
            let proj = AlongProj::new(layer.angle, freq * TAU);
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                let w = 0.5 + 0.5 * fast_sin(proj.project(pos) - shift_tau);
                scale3(fg, w * w)
            });
        }
        LayerKind::Scanner => {
            let p = wrap01_f64(speed_hz(layer.speed, 0.1, 1.0) as f64 * t) as f32;
            let bar = 1.0 - (2.0 * p - 1.0).abs();
            let inv_width = 1.0 / (layer.scale as f32 * 0.01).clamp(0.05, 0.6);
            let proj = AlongNormProj::new(layer.angle);
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                let dist = (proj.project(pos) - bar).abs();
                let u = (1.0 - dist * inv_width).max(0.0);
                scale3(fg, u * u)
            });
        }
        LayerKind::Comet => {
            let head = wrap01_f64(speed_hz(layer.speed, 0.08, 2.0) as f64 * t) as f32;
            let inv_tail = 1.0 / (0.06 + 0.8 * (layer.scale as f32 * 0.01));
            if layer.reverse {
                blend_all(buf, geom, blend, alpha, overwrite, |_, _, local| {
                    let mut d = local - head;
                    if d < 0.0 {
                        d += 1.0;
                    }
                    let u = (1.0 - d * inv_tail).max(0.0);
                    lerp3_unclamped(bg, fg, u * u)
                });
            } else {
                blend_all(buf, geom, blend, alpha, overwrite, |_, _, local| {
                    let mut d = head - local;
                    if d < 0.0 {
                        d += 1.0;
                    }
                    let u = (1.0 - d * inv_tail).max(0.0);
                    lerp3_unclamped(bg, fg, u * u)
                });
            }
        }
        LayerKind::Chase => {
            let head = wrap01_f64(speed_hz(layer.speed, 0.08, 1.8) as f64 * t) as f32;
            let sign = if layer.reverse { 1.0 } else { -1.0 };
            let head_rad = head * sign * (3.0 * TAU);
            const THREE_TAU: f32 = 3.0 * TAU;
            blend_all(buf, geom, blend, alpha, overwrite, |_, _, local| {
                let k = 0.5 + 0.5 * fast_cos(local * THREE_TAU + head_rad);
                scale3(fg, k * k)
            });
        }
        LayerKind::Sparkles => {
            let rate = speed_hz(layer.speed, 0.5, 5.0) as f64;
            let t_rate = t * rate;
            let threshold = 1.0 - (layer.scale as f32 / 120.0).clamp(0.05, 0.75);
            blend_all(buf, geom, blend, alpha, overwrite, |idx, _, _| {
                let phase = t_rate + (idx as f64) * 0.37;
                let p_floor = floor_i64(phase);
                let frac = (phase - p_floor as f64) as f32;
                let hash = sparkle_hash(idx as u32, p_floor as u32);
                if hash > threshold {
                    let u = 1.0 - frac;
                    scale3(fg, u * u)
                } else {
                    [0.0, 0.0, 0.0]
                }
            });
        }
        LayerKind::Breathing => {
            let phase = wrap_tau_f64(TAU64 * speed_hz(layer.speed, 0.05, 0.7) as f64 * t);
            let k = 0.5 - 0.5 * fast_cos(phase);
            let src = scale3(fg, 0.1 + 0.9 * k * k);
            blend_uniform(buf, src, blend, alpha, overwrite);
        }
        LayerKind::Beat => {
            let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
            let hit = if audio.beat {
                1.0
            } else {
                (audio.bass * gain).clamp(0.0, 1.0)
            };
            let src = scale3(fg, hit);
            blend_uniform(buf, src, blend, alpha, overwrite);
        }
        LayerKind::Spectrum => {
            let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
            let proj = AlongNormProj::new(layer.angle);
            let hue_base = layer.scale as f32 * 0.01 + 0.66;
            let mut band_vals = [0.0f32; crate::inputs::AUDIO_BANDS];
            for (dst, &b) in band_vals.iter_mut().zip(audio.bands.iter()) {
                let lvl = (b * gain).clamp(0.0, 1.0);
                *dst = if lvl > 0.0 { lvl.powf(1.4) } else { 0.0 };
            }
            let bands_f = crate::inputs::AUDIO_BANDS as f32;
            let max_band = crate::inputs::AUDIO_BANDS - 1;
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                let s = proj.project(pos).min(0.999_999);
                let v = band_vals[((s * bands_f) as usize).min(max_band)];
                if v <= 0.0 {
                    [0.0, 0.0, 0.0]
                } else {
                    hsv_full_sat(hue_base - s * 0.66, v)
                }
            });
        }
        LayerKind::Bass => {
            let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
            let r = (0.05
                + (layer.scale as f32 * 0.01) * 0.9 * (audio.bass * gain).clamp(0.0, 1.0))
            .max(0.01);
            let r_sq = r * r;
            let inv_r = 1.0 / r;
            blend_all(buf, geom, blend, alpha, overwrite, |_, pos, _| {
                let dx = (pos[0] - 0.5) * 1.6;
                let dy = pos[1] - 0.5;
                let d2 = dx * dx + dy * dy;
                if d2 < r_sq {
                    let u = 1.0 - d2.sqrt() * inv_r;
                    scale3(fg, u * u.sqrt())
                } else {
                    [0.0, 0.0, 0.0]
                }
            });
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod avx2_effects {
    use super::*;
    use crate::journeys::avx2::{
        Rgb8, abs8, clamp01_8, cos8, load_xy8, pow01_lut8, sin8, store_rgb8_prescaled, wrap01_8,
    };
    use std::arch::x86_64::*;

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn wrap_tau_f64x8(lo: __m256d, hi: __m256d) -> __m256 {
        let inv_tau = _mm256_set1_pd(INV_TAU64);
        let tau = _mm256_set1_pd(TAU64);
        let one = _mm256_set1_pd(1.0);
        let t_lo = _mm256_mul_pd(lo, inv_tau);
        let f_lo = _mm256_sub_pd(t_lo, _mm256_floor_pd(t_lo));
        let f_lo = _mm256_and_pd(f_lo, _mm256_cmp_pd::<_CMP_LT_OQ>(f_lo, one));
        let w_lo = _mm256_cvtpd_ps(_mm256_mul_pd(f_lo, tau));

        let t_hi = _mm256_mul_pd(hi, inv_tau);
        let f_hi = _mm256_sub_pd(t_hi, _mm256_floor_pd(t_hi));
        let f_hi = _mm256_and_pd(f_hi, _mm256_cmp_pd::<_CMP_LT_OQ>(f_hi, one));
        let w_hi = _mm256_cvtpd_ps(_mm256_mul_pd(f_hi, tau));

        _mm256_insertf128_ps::<1>(_mm256_castps128_ps256(w_lo), w_hi)
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn hsv_to_u8_prescaled8(h: __m256, p255: __m256, sv255: __m256, out: &mut [[u8; 3]]) {
        let h6 = _mm256_mul_ps(wrap01_8(h), _mm256_set1_ps(6.0));
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let three = _mm256_set1_ps(3.0);
        let four = _mm256_set1_ps(4.0);
        let r0 = clamp01_8(_mm256_sub_ps(abs8(_mm256_sub_ps(h6, three)), one));
        let g0 = clamp01_8(_mm256_sub_ps(two, abs8(_mm256_sub_ps(h6, two))));
        let b0 = clamp01_8(_mm256_sub_ps(two, abs8(_mm256_sub_ps(h6, four))));
        let r = _mm256_fmadd_ps(r0, sv255, p255);
        let g = _mm256_fmadd_ps(g0, sv255, p255);
        let b = _mm256_fmadd_ps(b0, sv255, p255);
        store_rgb8_prescaled(out, r, g, b);
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn hsv_full_sat8(h: __m256, v: __m256) -> Rgb8 {
        let h6 = _mm256_mul_ps(wrap01_8(h), _mm256_set1_ps(6.0));
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let three = _mm256_set1_ps(3.0);
        let four = _mm256_set1_ps(4.0);
        let r0 = clamp01_8(_mm256_sub_ps(abs8(_mm256_sub_ps(h6, three)), one));
        let g0 = clamp01_8(_mm256_sub_ps(two, abs8(_mm256_sub_ps(h6, two))));
        let b0 = clamp01_8(_mm256_sub_ps(two, abs8(_mm256_sub_ps(h6, four))));
        Rgb8 {
            r: _mm256_mul_ps(r0, v),
            g: _mm256_mul_ps(g0, v),
            b: _mm256_mul_ps(b0, v),
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_effect_into_avx2(
        effect: EffectId,
        params: &SceneParams,
        studio: &LayerStack,
        geom: &ZoneGeometry,
        t: f64,
        brightness: u8,
        sensors: &SensorSnapshot,
        inputs: &InputContext,
        scratch: &mut EffectScratch,
        out: &mut [[u8; 3]],
    ) -> bool {
        let bright = brightness as f32 * 0.01;
        let b255 = bright * 255.0;
        match effect {
            EffectId::Rainbow => {
                render_rainbow_avx2(params, geom, t, b255, out);
                true
            }
            EffectId::Gradient => {
                render_gradient_avx2(params, geom, t, b255, scratch, out);
                true
            }
            EffectId::Comet => {
                render_comet_avx2(params, geom, t, b255, out);
                true
            }
            EffectId::Aurora => {
                render_aurora_avx2(params, geom, t, b255, out);
                true
            }
            EffectId::FireflySwarm => {
                render_firefly_avx2(params, geom, t, b255, out);
                true
            }
            EffectId::MeteorShower => {
                render_meteor_avx2(params, geom, t, b255, out);
                true
            }
            EffectId::Heatmap => {
                render_heatmap_avx2(params, geom, t, b255, sensors, out);
                true
            }
            EffectId::Screen => {
                render_screen_avx2(params, geom, b255, inputs, out);
                true
            }
            EffectId::Spectrum => {
                render_spectrum_avx2(params, geom, b255, inputs, out);
                true
            }
            EffectId::Studio => {
                render_studio_avx2(studio, geom, t, b255, inputs, scratch, out);
                true
            }
            _ => false,
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_rainbow_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let scale = 0.4 + 2.6 * (1.0 - params.size as f32 * 0.01);
        let sat = params.saturation as f32 * 0.01;
        let shift = wrap01_f64(speed_hz(params.speed, 0.02, 0.8) as f64 * t) as f32;
        let proj = AlongProj::new(params.angle, scale);
        let p255 = b255 * (1.0 - sat);
        let sv255 = b255 * sat;

        let cx = _mm256_set1_ps(proj.cx);
        let cy = _mm256_set1_ps(proj.cy);
        let neg_shift = _mm256_set1_ps(-shift);
        let p255_v = _mm256_set1_ps(p255);
        let sv255_v = _mm256_set1_ps(sv255);

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let h = _mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, neg_shift));
            hsv_to_u8_prescaled8(h, p255_v, sv255_v, &mut out[i..i + 8]);
        }
        for (dst, &pos) in out[chunks..n].iter_mut().zip(&geom.norm_pos[chunks..n]) {
            *dst = hsv_to_u8_prescaled(proj.project(pos) - shift, p255, sv255);
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_gradient_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        scratch: &mut EffectScratch,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        scratch.stops.clear();
        if params.colors.len() >= 2 {
            scratch
                .stops
                .extend(params.colors.iter().copied().map(|c| scale3(rgb_f(c), b255)));
        } else {
            scratch.stops.push(scale3(rgb_f(params.color), b255));
            scratch.stops.push(scale3(rgb_f(params.secondary), b255));
        }
        let stops = &scratch.stops;
        let max_seg = stops.len() - 2;
        let seg_scale = (stops.len() - 1) as f32;
        let drift = wrap01_f64(speed_hz(params.speed, 0.005, 0.2) as f64 * t) as f32;
        let proj = AlongProj::new(params.angle, 0.8);

        let cx = _mm256_set1_ps(proj.cx);
        let cy = _mm256_set1_ps(proj.cy);
        let drift_v = _mm256_set1_ps(drift);
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let neg_one = _mm256_set1_ps(-1.0);

        match stops.len() {
            2 => {
                let s0r = _mm256_set1_ps(stops[0][0]);
                let s0g = _mm256_set1_ps(stops[0][1]);
                let s0b = _mm256_set1_ps(stops[0][2]);
                let dr = _mm256_set1_ps(stops[1][0] - stops[0][0]);
                let dg = _mm256_set1_ps(stops[1][1] - stops[0][1]);
                let db = _mm256_set1_ps(stops[1][2] - stops[0][2]);
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let s0 = wrap01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, drift_v)));
                    let s = _mm256_sub_ps(one, abs8(_mm256_fmadd_ps(two, s0, neg_one)));
                    store_rgb8_prescaled(
                        &mut out[i..i + 8],
                        _mm256_fmadd_ps(dr, s, s0r),
                        _mm256_fmadd_ps(dg, s, s0g),
                        _mm256_fmadd_ps(db, s, s0b),
                    );
                }
            }
            3 => {
                let s0 = stops[0];
                let s1 = stops[1];
                let s2 = stops[2];
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let w = wrap01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, drift_v)));
                    let s = _mm256_sub_ps(one, abs8(_mm256_fmadd_ps(two, w, neg_one)));
                    let x = _mm256_mul_ps(s, two);
                    let ge1 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, one);
                    let f = _mm256_blendv_ps(x, _mm256_sub_ps(x, one), ge1);
                    let a_r = _mm256_blendv_ps(_mm256_set1_ps(s0[0]), _mm256_set1_ps(s1[0]), ge1);
                    let b_r = _mm256_blendv_ps(_mm256_set1_ps(s1[0]), _mm256_set1_ps(s2[0]), ge1);
                    let a_g = _mm256_blendv_ps(_mm256_set1_ps(s0[1]), _mm256_set1_ps(s1[1]), ge1);
                    let b_g = _mm256_blendv_ps(_mm256_set1_ps(s1[1]), _mm256_set1_ps(s2[1]), ge1);
                    let a_b = _mm256_blendv_ps(_mm256_set1_ps(s0[2]), _mm256_set1_ps(s1[2]), ge1);
                    let b_b = _mm256_blendv_ps(_mm256_set1_ps(s1[2]), _mm256_set1_ps(s2[2]), ge1);
                    store_rgb8_prescaled(
                        &mut out[i..i + 8],
                        _mm256_fmadd_ps(_mm256_sub_ps(b_r, a_r), f, a_r),
                        _mm256_fmadd_ps(_mm256_sub_ps(b_g, a_g), f, a_g),
                        _mm256_fmadd_ps(_mm256_sub_ps(b_b, a_b), f, a_b),
                    );
                }
            }
            _ => {
                let seg_v = _mm256_set1_ps(seg_scale);
                let max_seg_i = _mm256_set1_epi32(max_seg as i32);
                let ptr = stops.as_ptr() as *const f32;
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let w = wrap01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, drift_v)));
                    let s = _mm256_sub_ps(one, abs8(_mm256_fmadd_ps(two, w, neg_one)));
                    let x = _mm256_mul_ps(s, seg_v);
                    let idx = _mm256_min_epi32(_mm256_cvttps_epi32(x), max_seg_i);
                    let f = _mm256_sub_ps(x, _mm256_cvtepi32_ps(idx));
                    let idx3 = _mm256_add_epi32(_mm256_add_epi32(idx, idx), idx);
                    let (ar, ag, ab, br, bg, bb) = unsafe {
                        (
                            _mm256_i32gather_ps::<4>(ptr, idx3),
                            _mm256_i32gather_ps::<4>(ptr.add(1), idx3),
                            _mm256_i32gather_ps::<4>(ptr.add(2), idx3),
                            _mm256_i32gather_ps::<4>(ptr.add(3), idx3),
                            _mm256_i32gather_ps::<4>(ptr.add(4), idx3),
                            _mm256_i32gather_ps::<4>(ptr.add(5), idx3),
                        )
                    };
                    store_rgb8_prescaled(
                        &mut out[i..i + 8],
                        _mm256_fmadd_ps(_mm256_sub_ps(br, ar), f, ar),
                        _mm256_fmadd_ps(_mm256_sub_ps(bg, ag), f, ag),
                        _mm256_fmadd_ps(_mm256_sub_ps(bb, ab), f, ab),
                    );
                }
            }
        }

        for (dst, &pos) in out[chunks..n].iter_mut().zip(&geom.norm_pos[chunks..n]) {
            let mut s = wrap01(proj.project(pos) + drift);
            s = 1.0 - (2.0 * s - 1.0).abs();
            let x = s * seg_scale;
            let idx = (x as usize).min(max_seg);
            let c = lerp3_unclamped(stops[idx], stops[idx + 1], x - idx as f32);
            *dst = [(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_comet_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let head = wrap01_f64(speed_hz(params.speed, 0.08, 2.0) as f64 * t) as f32;
        let inv_tail = 1.0 / (0.04 + 0.9 * (params.tail as f32 * 0.01));
        let fg = scale3(rgb_f(params.color), b255);
        let bg = scale3(rgb_f(params.secondary), b255);

        let head_v = _mm256_set1_ps(head);
        let inv_tail_v = _mm256_set1_ps(inv_tail);
        let zero = _mm256_setzero_ps();
        let one = _mm256_set1_ps(1.0);
        let bgr = _mm256_set1_ps(bg[0]);
        let bgg = _mm256_set1_ps(bg[1]);
        let bgb = _mm256_set1_ps(bg[2]);
        let dr = _mm256_set1_ps(fg[0] - bg[0]);
        let dg = _mm256_set1_ps(fg[1] - bg[1]);
        let db = _mm256_set1_ps(fg[2] - bg[2]);

        if params.reverse {
            for i in (0..chunks).step_by(8) {
                let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                let d0 = _mm256_sub_ps(loc, head_v);
                let d = _mm256_add_ps(d0, _mm256_and_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(d0, zero), one));
                let u = _mm256_max_ps(_mm256_fnmadd_ps(d, inv_tail_v, one), zero);
                let u2 = _mm256_mul_ps(u, u);
                store_rgb8_prescaled(
                    &mut out[i..i + 8],
                    _mm256_fmadd_ps(dr, u2, bgr),
                    _mm256_fmadd_ps(dg, u2, bgg),
                    _mm256_fmadd_ps(db, u2, bgb),
                );
            }
            for (dst, &loc) in out[chunks..n].iter_mut().zip(&geom.local[chunks..n]) {
                let mut d = loc - head;
                if d < 0.0 {
                    d += 1.0;
                }
                let u = (1.0 - d * inv_tail).max(0.0);
                let c = lerp3_unclamped(bg, fg, u * u);
                *dst = [(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8];
            }
        } else {
            for i in (0..chunks).step_by(8) {
                let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                let d0 = _mm256_sub_ps(head_v, loc);
                let d = _mm256_add_ps(d0, _mm256_and_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(d0, zero), one));
                let u = _mm256_max_ps(_mm256_fnmadd_ps(d, inv_tail_v, one), zero);
                let u2 = _mm256_mul_ps(u, u);
                store_rgb8_prescaled(
                    &mut out[i..i + 8],
                    _mm256_fmadd_ps(dr, u2, bgr),
                    _mm256_fmadd_ps(dg, u2, bgg),
                    _mm256_fmadd_ps(db, u2, bgb),
                );
            }
            for (dst, &loc) in out[chunks..n].iter_mut().zip(&geom.local[chunks..n]) {
                let mut d = head - loc;
                if d < 0.0 {
                    d += 1.0;
                }
                let u = (1.0 - d * inv_tail).max(0.0);
                let c = lerp3_unclamped(bg, fg, u * u);
                *dst = [(c[0] + 0.5) as u8, (c[1] + 0.5) as u8, (c[2] + 0.5) as u8];
            }
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_aurora_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let (c0_raw, c1_raw, c2_raw) = if params.colors.len() >= 3 {
            (
                rgb_f(params.colors[0]),
                rgb_f(params.colors[1]),
                rgb_f(params.colors[2]),
            )
        } else if params.colors.len() == 2 {
            (
                rgb_f(params.colors[0]),
                [0.24, 0.95, 0.72],
                rgb_f(params.colors[1]),
            )
        } else {
            ([0.26, 0.96, 0.72], [0.96, 0.56, 0.70], [0.56, 0.36, 1.0])
        };
        let c0 = scale3(c0_raw, b255);
        let c1 = scale3(c1_raw, 0.82 * b255);
        let sky = scale3(c2_raw, 0.14 * b255);
        let sp64 = speed_hz(params.speed, 0.08, 0.95) as f64 * t;
        let sp_11 = wrap_tau_f64(sp64 * 1.1);
        let sp_06 = wrap_tau_f64(sp64 * 0.6);
        let sp_085 = wrap_tau_f64(sp64 * 0.85);
        let sp_05 = wrap_tau_f64(sp64 * 0.5);
        let sp_04 = wrap_tau_f64(sp64 * 0.4);
        let proj = AlongNormProj::new(params.angle);
        let star_lut = aurora_star_lut();
        let lut16 = pow01_16_lut();
        let lut18 = pow01_18_lut();
        let tw_scale = 0.65 * b255;

        let cx = _mm256_set1_ps(proj.cx);
        let cy = _mm256_set1_ps(proj.cy);
        let bias = _mm256_set1_ps(proj.bias);
        let zero = _mm256_setzero_ps();
        let half = _mm256_set1_ps(0.5);
        let one = _mm256_set1_ps(1.0);
        let b255_v = _mm256_set1_ps(b255);
        let sp11_v = _mm256_set1_ps(sp_11);
        let neg_sp06_v = _mm256_set1_ps(-sp_06);
        let neg_sp085_v = _mm256_set1_ps(-sp_085);
        let sp05_v = _mm256_set1_ps(sp_05);
        let sp04_v = _mm256_set1_ps(sp_04);
        let k42 = _mm256_set1_ps(4.2);
        let k31 = _mm256_set1_ps(3.1);
        let k14 = _mm256_set1_ps(1.4);
        let k65 = _mm256_set1_ps(6.5);
        let k27 = _mm256_set1_ps(2.7);
        let k40 = _mm256_set1_ps(4.0);
        let k12 = _mm256_set1_ps(1.2);
        let k30 = _mm256_set1_ps(3.0);
        let k036 = _mm256_set1_ps(0.36);
        let k024 = _mm256_set1_ps(0.24);
        let k135 = _mm256_set1_ps(1.35);
        let k068 = _mm256_set1_ps(0.68);
        let k032 = _mm256_set1_ps(0.32);
        let sky_r = _mm256_set1_ps(sky[0]);
        let sky_g = _mm256_set1_ps(sky[1]);
        let sky_b = _mm256_set1_ps(sky[2]);
        let c0_r = _mm256_set1_ps(c0[0]);
        let c0_g = _mm256_set1_ps(c0[1]);
        let c0_b = _mm256_set1_ps(c0[2]);
        let c1_r = _mm256_set1_ps(c1[0]);
        let c1_g = _mm256_set1_ps(c1[1]);
        let c1_b = _mm256_set1_ps(c1[2]);
        let tw_scale_v = _mm256_set1_ps(tw_scale);
        let k096 = _mm256_set1_ps(0.96);
        let k090 = _mm256_set1_ps(0.90);
        let t_d = _mm256_set1_pd(t);
        let d12 = _mm256_set1_pd(1.2);
        let d24 = _mm256_set1_pd(2.4);
        let ramp_lo = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);
        let ramp_hi = _mm256_setr_pd(4.0, 5.0, 6.0, 7.0);

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let u = clamp01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, bias)));
            let v = ys;

            let inner1 = sin8(_mm256_fmadd_ps(v, k31, neg_sp06_v));
            let w1 = _mm256_fmadd_ps(
                half,
                sin8(_mm256_fmadd_ps(inner1, k14, _mm256_fmadd_ps(u, k42, sp11_v))),
                half,
            );
            let inner2 = cos8(_mm256_fmadd_ps(v, k40, _mm256_fmadd_ps(xs, k27, sp05_v)));
            let w2 = _mm256_fmadd_ps(
                half,
                sin8(_mm256_fmadd_ps(inner2, k12, _mm256_fmadd_ps(u, k65, neg_sp085_v))),
                half,
            );
            let ridge = _mm256_fmadd_ps(k024, sin8(_mm256_fmadd_ps(u, k30, sp04_v)), k036);
            let curtain = _mm256_fmadd_ps(
                k068,
                clamp01_8(_mm256_fnmadd_ps(abs8(_mm256_sub_ps(v, ridge)), k135, one)),
                k032,
            );
            let a1 = _mm256_mul_ps(pow01_lut8(lut16, w1), curtain);
            let a2 = pow01_lut8(lut18, w2);
            let mut r = _mm256_min_ps(_mm256_fmadd_ps(c1_r, a2, _mm256_fmadd_ps(c0_r, a1, sky_r)), b255_v);
            let mut g = _mm256_min_ps(_mm256_fmadd_ps(c1_g, a2, _mm256_fmadd_ps(c0_g, a1, sky_g)), b255_v);
            let mut b = _mm256_min_ps(_mm256_fmadd_ps(c1_b, a2, _mm256_fmadd_ps(c0_b, a1, sky_b)), b255_v);

            let sh = if i + 8 <= STAR_LUT_LEN {
                unsafe { _mm256_loadu_ps(star_lut[i..].as_ptr()) }
            } else {
                let mut arr = [0.0f32; 8];
                for (k, slot) in arr.iter_mut().enumerate() {
                    let idx = i + k;
                    *slot = if idx < STAR_LUT_LEN {
                        star_lut[idx]
                    } else {
                        let s = ((idx as f32 * 12.9898 + 78.233).sin() * 43758.547)
                            .fract()
                            .abs();
                        if s > 0.78 { s } else { 0.0 }
                    };
                }
                unsafe { _mm256_loadu_ps(arr.as_ptr()) }
            };
            let star_mask = _mm256_cmp_ps::<_CMP_GT_OQ>(sh, zero);
            if _mm256_movemask_ps(star_mask) != 0 {
                let sh_lo = _mm256_cvtps_pd(_mm256_castps256_ps128(sh));
                let sh_hi = _mm256_cvtps_pd(_mm256_extractf128_ps::<1>(sh));
                let base_d = _mm256_set1_pd(i as f64);
                let ph_lo = _mm256_fmadd_pd(
                    _mm256_fmadd_pd(sh_lo, d24, d12),
                    t_d,
                    _mm256_add_pd(base_d, ramp_lo),
                );
                let ph_hi = _mm256_fmadd_pd(
                    _mm256_fmadd_pd(sh_hi, d24, d12),
                    t_d,
                    _mm256_add_pd(base_d, ramp_hi),
                );
                let tw_phase = wrap_tau_f64x8(ph_lo, ph_hi);
                let s = _mm256_fmadd_ps(half, sin8(tw_phase), half);
                let s2 = _mm256_mul_ps(s, s);
                let twinkle = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(s2, s2), tw_scale_v), star_mask);
                r = _mm256_min_ps(_mm256_add_ps(r, twinkle), b255_v);
                g = _mm256_min_ps(_mm256_fmadd_ps(twinkle, k096, g), b255_v);
                b = _mm256_min_ps(_mm256_fmadd_ps(twinkle, k090, b), b255_v);
            }
            store_rgb8_prescaled(&mut out[i..i + 8], r, g, b);
        }

        for (offset, (dst, &pos)) in out[chunks..n]
            .iter_mut()
            .zip(&geom.norm_pos[chunks..n])
            .enumerate()
        {
            let i = chunks + offset;
            let u = proj.project(pos);
            let v = pos[1];
            let w1 = 0.5 + 0.5 * (u * 4.2 + sp_11 + (v * 3.1 - sp_06).sin() * 1.4).sin();
            let w2 = 0.5 + 0.5 * (u * 6.5 - sp_085 + (pos[0] * 2.7 + v * 4.0 + sp_05).cos() * 1.2).sin();
            let ridge = 0.36 + 0.24 * (u * 3.0 + sp_04).sin();
            let curtain = 0.32 + 0.68 * (1.0 - (v - ridge).abs() * 1.35).clamp(0.0, 1.0);
            let a1 = pow01_lut(lut16, w1) * curtain;
            let a2 = pow01_lut(lut18, w2);
            let mut r = (sky[0] + c0[0] * a1 + c1[0] * a2).min(b255);
            let mut g = (sky[1] + c0[1] * a1 + c1[1] * a2).min(b255);
            let mut b = (sky[2] + c0[2] * a1 + c1[2] * a2).min(b255);
            let star_hash = if i < STAR_LUT_LEN {
                star_lut[i]
            } else {
                let sh = ((i as f32 * 12.9898 + 78.233).sin() * 43758.547)
                    .fract()
                    .abs();
                if sh > 0.78 { sh } else { 0.0 }
            };
            if star_hash > 0.0 {
                let tw_phase = wrap_tau_f64(t * (1.2 + star_hash as f64 * 2.4) + i as f64);
                let s = 0.5 + 0.5 * tw_phase.sin();
                let s2 = s * s;
                let twinkle = s2 * s2 * tw_scale;
                r = (r + twinkle).min(b255);
                g = (g + twinkle * 0.96).min(b255);
                b = (b + twinkle * 0.90).min(b255);
            }
            *dst = [(r + 0.5) as u8, (g + 0.5) as u8, (b + 0.5) as u8];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_firefly_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let base_raw = rgb_f(params.secondary);
        let base = [
            (base_raw[0] * 0.25).max(0.06) * b255,
            (base_raw[1] * 0.22).max(0.04) * b255,
            (base_raw[2] * 0.30).max(0.10) * b255,
        ];
        let palette: [[f32; 3]; 3] = if params.colors.len() >= 3 {
            [
                rgb_f(params.colors[0]),
                rgb_f(params.colors[1]),
                rgb_f(params.colors[2]),
            ]
        } else {
            [
                [1.0, 0.77, 0.48],
                [0.96, 0.56, 0.69],
                [0.65, 0.92, 0.80],
            ]
        };
        let rate = speed_hz(params.speed, 0.12, 1.05) as f64;
        let rad = 0.15 + 0.24 * (params.size as f32 * 0.01);
        let rad_sq = rad * rad;
        let inv_rad = 1.0 / rad;
        let mut flies = [([0.0f32; 2], [0.0f32; 3]); 6];
        for (k, slot) in flies.iter_mut().enumerate() {
            let kf = k as f64;
            let px = wrap_tau_f64(t * rate * (0.62 + kf * 0.13) + kf * 1.73);
            let py = wrap_tau_f64(t * rate * (0.49 + kf * 0.17) + kf * 2.41);
            let pp = wrap_tau_f64(t * (0.85 + kf * 0.27) + kf * 1.15);
            let fx = 0.5 + 0.44 * fast_sin(px);
            let fy = 0.5 + 0.42 * fast_cos(py);
            let p_sin = 0.5 + 0.5 * fast_sin(pp);
            let pulse = (0.24 + 0.76 * p_sin * p_sin) * b255;
            *slot = ([fx, fy], scale3(palette[k % 3], pulse));
        }
        let lut21 = pow01_21_lut();

        let base_r = _mm256_set1_ps(base[0]);
        let base_g = _mm256_set1_ps(base[1]);
        let base_b = _mm256_set1_ps(base[2]);
        let rad_sq_v = _mm256_set1_ps(rad_sq);
        let inv_rad_v = _mm256_set1_ps(inv_rad);
        let one = _mm256_set1_ps(1.0);
        let b255_v = _mm256_set1_ps(b255);

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let mut r = base_r;
            let mut g = base_g;
            let mut b = base_b;
            for &(fpos, fcol) in &flies {
                let dx = _mm256_sub_ps(xs, _mm256_set1_ps(fpos[0]));
                let dy = _mm256_sub_ps(ys, _mm256_set1_ps(fpos[1]));
                let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                let hit = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, rad_sq_v);
                if _mm256_movemask_ps(hit) != 0 {
                    let glow = _mm256_and_ps(
                        pow01_lut8(lut21, _mm256_fnmadd_ps(_mm256_sqrt_ps(d2), inv_rad_v, one)),
                        hit,
                    );
                    r = _mm256_min_ps(_mm256_fmadd_ps(_mm256_set1_ps(fcol[0]), glow, r), b255_v);
                    g = _mm256_min_ps(_mm256_fmadd_ps(_mm256_set1_ps(fcol[1]), glow, g), b255_v);
                    b = _mm256_min_ps(_mm256_fmadd_ps(_mm256_set1_ps(fcol[2]), glow, b), b255_v);
                }
            }
            store_rgb8_prescaled(&mut out[i..i + 8], r, g, b);
        }

        for (dst, &pos) in out[chunks..n].iter_mut().zip(&geom.norm_pos[chunks..n]) {
            let mut r = base[0];
            let mut g = base[1];
            let mut b = base[2];
            for &(fpos, fcol_pulsed) in &flies {
                let dx = pos[0] - fpos[0];
                let dy = pos[1] - fpos[1];
                let d2 = dx * dx + dy * dy;
                if d2 < rad_sq {
                    let glow = pow01_lut(lut21, 1.0 - d2.sqrt() * inv_rad);
                    r = (r + fcol_pulsed[0] * glow).min(b255);
                    g = (g + fcol_pulsed[1] * glow).min(b255);
                    b = (b + fcol_pulsed[2] * glow).min(b255);
                }
            }
            *dst = [(r + 0.5) as u8, (g + 0.5) as u8, (b + 0.5) as u8];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_meteor_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let eff_angle = if params.angle == 0 { 35 } else { params.angle };
        let (dy, dx) = (eff_angle as f32).to_radians().sin_cos();
        let (px, py) = (-dy, dx);
        let dir_sign = if params.reverse { -1.0 } else { 1.0 };
        let dxs = dx * dir_sign;
        let dys = dy * dir_sign;
        let tail_len = 0.20 + 0.55 * (params.tail as f32 * 0.01);
        let inv_tail_len = 1.0 / tail_len;
        let width = 0.10 + 0.14 * (params.size as f32 * 0.01);
        let inv_width = 1.0 / width;
        let base_raw = rgb_f(params.secondary);
        let bg = [
            (base_raw[0] * 0.20).max(0.03) * b255,
            (base_raw[1] * 0.18).max(0.03) * b255,
            (base_raw[2] * 0.26).max(0.07) * b255,
        ];
        let head_col = if params.colors.len() >= 2 {
            scale3(rgb_f(params.colors[0]), b255)
        } else {
            scale3(rgb_f(params.color), b255)
        };
        let tail_col = if params.colors.len() >= 2 {
            scale3(rgb_f(params.colors[1]), b255)
        } else {
            scale3(rgb_f(params.hot_color), b255)
        };
        let white_hot = [b255, 0.97 * b255, 0.92 * b255];
        let base_rate = speed_hz(params.speed, 0.24, 1.85) as f64;

        let mut meteors = [(0.0f32, 0.0f32); 5];
        for (m, slot) in meteors.iter_mut().enumerate() {
            let mf = m as f64;
            let lane = -0.30 + 0.22 * m as f32;
            let rate = base_rate * (0.82 + 0.12 * mf);
            let head = ((t * rate + mf * 0.41).rem_euclid(1.85) as f32 - 0.25) * dir_sign;
            *slot = (head, lane);
        }

        let star_lut = meteor_star_lut();
        let lut18 = pow01_18_lut();
        let t22 = t * 2.2;
        let glint_scale = 0.35 * b255;

        let bg_r = _mm256_set1_ps(bg[0]);
        let bg_g = _mm256_set1_ps(bg[1]);
        let bg_b = _mm256_set1_ps(bg[2]);
        let dxs_v = _mm256_set1_ps(dxs);
        let dys_v = _mm256_set1_ps(dys);
        let px_v = _mm256_set1_ps(px);
        let py_v = _mm256_set1_ps(py);
        let width_v = _mm256_set1_ps(width);
        let inv_width_v = _mm256_set1_ps(inv_width);
        let neg_005 = _mm256_set1_ps(-0.05);
        let tail_len_v = _mm256_set1_ps(tail_len);
        let inv_tail_v = _mm256_set1_ps(inv_tail_len);
        let zero = _mm256_setzero_ps();
        let half = _mm256_set1_ps(0.5);
        let one = _mm256_set1_ps(1.0);
        let k20 = _mm256_set1_ps(20.0);
        let k125 = _mm256_set1_ps(12.5);
        let k085 = _mm256_set1_ps(0.85);
        let k095 = _mm256_set1_ps(0.95);
        let b255_v = _mm256_set1_ps(b255);
        let tail_r = _mm256_set1_ps(tail_col[0]);
        let tail_g = _mm256_set1_ps(tail_col[1]);
        let tail_b = _mm256_set1_ps(tail_col[2]);
        let ht_dr = _mm256_set1_ps(head_col[0] - tail_col[0]);
        let ht_dg = _mm256_set1_ps(head_col[1] - tail_col[1]);
        let ht_db = _mm256_set1_ps(head_col[2] - tail_col[2]);
        let wh_r = _mm256_set1_ps(white_hot[0]);
        let wh_g = _mm256_set1_ps(white_hot[1]);
        let wh_b = _mm256_set1_ps(white_hot[2]);
        let glint_scale_v = _mm256_set1_ps(glint_scale);
        let t22_d = _mm256_set1_pd(t22);
        let d07 = _mm256_set1_pd(0.7);
        let ramp_lo = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);
        let ramp_hi = _mm256_setr_pd(4.0, 5.0, 6.0, 7.0);

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let mut r = bg_r;
            let mut g = bg_g;
            let mut b = bg_b;
            let proj = _mm256_fmadd_ps(ys, dys_v, _mm256_mul_ps(xs, dxs_v));
            let perp = _mm256_fmadd_ps(ys, py_v, _mm256_mul_ps(xs, px_v));

            for &(head, lane) in &meteors {
                let perp_d = abs8(_mm256_sub_ps(perp, _mm256_set1_ps(lane)));
                let behind = _mm256_sub_ps(_mm256_set1_ps(head), proj);
                let hit = _mm256_and_ps(
                    _mm256_cmp_ps::<_CMP_LT_OQ>(perp_d, width_v),
                    _mm256_and_ps(
                        _mm256_cmp_ps::<_CMP_GE_OQ>(behind, neg_005),
                        _mm256_cmp_ps::<_CMP_LE_OQ>(behind, tail_len_v),
                    ),
                );
                if _mm256_movemask_ps(hit) != 0 {
                    let along_neg = clamp01_8(_mm256_fmadd_ps(behind, k20, one));
                    let along_pos = pow01_lut8(lut18, _mm256_fnmadd_ps(behind, inv_tail_v, one));
                    let along_k =
                        _mm256_blendv_ps(along_pos, along_neg, _mm256_cmp_ps::<_CMP_LT_OQ>(behind, zero));
                    let pk = _mm256_fnmadd_ps(perp_d, inv_width_v, one);
                    let intensity = _mm256_and_ps(_mm256_mul_ps(along_k, _mm256_mul_ps(pk, pk)), hit);
                    let c0 = _mm256_max_ps(
                        _mm256_sub_ps(one, _mm256_min_ps(_mm256_mul_ps(abs8(behind), k125), one)),
                        zero,
                    );
                    let core85 = _mm256_mul_ps(_mm256_mul_ps(c0, c0), k085);
                    let er = _mm256_fmadd_ps(ht_dr, along_k, tail_r);
                    let eg = _mm256_fmadd_ps(ht_dg, along_k, tail_g);
                    let eb = _mm256_fmadd_ps(ht_db, along_k, tail_b);
                    let sr = _mm256_fmadd_ps(_mm256_sub_ps(wh_r, er), core85, er);
                    let sg = _mm256_fmadd_ps(_mm256_sub_ps(wh_g, eg), core85, eg);
                    let sb = _mm256_fmadd_ps(_mm256_sub_ps(wh_b, eb), core85, eb);
                    r = _mm256_min_ps(_mm256_fmadd_ps(sr, intensity, r), b255_v);
                    g = _mm256_min_ps(_mm256_fmadd_ps(sg, intensity, g), b255_v);
                    b = _mm256_min_ps(_mm256_fmadd_ps(sb, intensity, b), b255_v);
                }
            }

            let star_mask = if i + 8 <= STAR_LUT_LEN {
                _mm256_castsi256_ps(unsafe {
                    _mm256_loadu_si256(star_lut[i..].as_ptr() as *const __m256i)
                })
            } else {
                let mut smask_arr = [0i32; 8];
                for (k, slot) in smask_arr.iter_mut().enumerate() {
                    let idx = i + k;
                    *slot = if idx < STAR_LUT_LEN {
                        star_lut[idx]
                    } else if ((idx as f32 * 19.31 + 31.7).sin() * 14753.17).fract().abs() > 0.84 {
                        -1
                    } else {
                        0
                    };
                }
                _mm256_castsi256_ps(unsafe {
                    _mm256_loadu_si256(smask_arr.as_ptr() as *const __m256i)
                })
            };
            if _mm256_movemask_ps(star_mask) != 0 {
                let base_d = _mm256_set1_pd(i as f64);
                let ph_lo = _mm256_fmadd_pd(_mm256_add_pd(base_d, ramp_lo), d07, t22_d);
                let ph_hi = _mm256_fmadd_pd(_mm256_add_pd(base_d, ramp_hi), d07, t22_d);
                let gph = wrap_tau_f64x8(ph_lo, ph_hi);
                let s = _mm256_fmadd_ps(half, sin8(gph), half);
                let s2 = _mm256_mul_ps(s, s);
                let glint = _mm256_and_ps(_mm256_mul_ps(_mm256_mul_ps(s2, s2), glint_scale_v), star_mask);
                r = _mm256_min_ps(_mm256_add_ps(r, glint), b255_v);
                g = _mm256_min_ps(_mm256_fmadd_ps(glint, k095, g), b255_v);
                b = _mm256_min_ps(_mm256_add_ps(b, glint), b255_v);
            }

            store_rgb8_prescaled(&mut out[i..i + 8], r, g, b);
        }

        for (offset, (dst, &pos)) in out[chunks..n]
            .iter_mut()
            .zip(&geom.norm_pos[chunks..n])
            .enumerate()
        {
            let i = chunks + offset;
            let mut r = bg[0];
            let mut g = bg[1];
            let mut b = bg[2];
            let proj = pos[0] * dxs + pos[1] * dys;
            let perp = pos[0] * px + pos[1] * py;
            for &(head, lane) in &meteors {
                let perp_d = (perp - lane).abs();
                if perp_d >= width {
                    continue;
                }
                let behind = head - proj;
                if behind >= -0.05 && behind <= tail_len {
                    let along_k = if behind < 0.0 {
                        (1.0 + behind * 20.0).clamp(0.0, 1.0)
                    } else {
                        pow01_lut(lut18, 1.0 - behind * inv_tail_len)
                    };
                    let pk = 1.0 - perp_d * inv_width;
                    let intensity = along_k * pk * pk;
                    let c0 = (1.0 - (behind.abs() * 12.5).min(1.0)).max(0.0);
                    let core = c0 * c0;
                    let ember = lerp3_unclamped(tail_col, head_col, along_k);
                    let streak_col = lerp3_unclamped(ember, white_hot, core * 0.85);
                    r = (r + streak_col[0] * intensity).min(b255);
                    g = (g + streak_col[1] * intensity).min(b255);
                    b = (b + streak_col[2] * intensity).min(b255);
                }
            }
            let is_star = if i < STAR_LUT_LEN {
                star_lut[i] != 0
            } else {
                ((i as f32 * 19.31 + 31.7).sin() * 14753.17).fract().abs() > 0.84
            };
            if is_star {
                let glint_phase = wrap_tau_f64(t22 + i as f64 * 0.7);
                let s = 0.5 + 0.5 * fast_sin(glint_phase);
                let s2 = s * s;
                let glint = s2 * s2 * glint_scale;
                r = (r + glint).min(b255);
                g = (g + glint * 0.95).min(b255);
                b = (b + glint).min(b255);
            }
            *dst = [(r + 0.5) as u8, (g + 0.5) as u8, (b + 0.5) as u8];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_heatmap_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        sensors: &SensorSnapshot,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let cpu_t = sensors.cpu_temp.unwrap_or(46.0);
        let gpu_t = sensors.gpu_temp.unwrap_or(42.0);
        let temp_delta = gpu_t - cpu_t;
        let lo = params.cool_temp as f32;
        let hi = (params.hot_temp as f32).max(lo + 1.0);
        let inv_span = 1.0 / (hi - lo);
        let wave_sp = wrap_tau_f64(speed_hz(params.speed, 0.08, 0.75) as f64 * t);
        let is_hot = cpu_t >= hi || gpu_t >= hi;
        let hot_scale = if is_hot {
            let hot_phase = wrap_tau_f64(TAU64 * 1.1 * t);
            0.78 + 0.22 * fast_cos(hot_phase)
        } else {
            1.0
        };
        let stops: [[f32; 3]; 4] = [
            scale3([0.36, 0.88, 0.78], b255),
            scale3([0.38, 0.70, 1.00], b255),
            scale3([1.00, 0.75, 0.46], b255),
            scale3([1.00, 0.33, 0.31], b255),
        ];

        let wave_sp_v = _mm256_set1_ps(wave_sp);
        let k32 = _mm256_set1_ps(3.2);
        let k24 = _mm256_set1_ps(2.4);
        let k007 = _mm256_set1_ps(0.07);
        let k045 = _mm256_set1_ps(0.45);
        let k055 = _mm256_set1_ps(0.55);
        let cpu_v = _mm256_set1_ps(cpu_t);
        let delta_v = _mm256_set1_ps(temp_delta);
        let lo_v = _mm256_set1_ps(lo);
        let hi_v = _mm256_set1_ps(hi);
        let inv_span_v = _mm256_set1_ps(inv_span);
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let three = _mm256_set1_ps(3.0);
        let hot_scale_v = _mm256_set1_ps(hot_scale);

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let wave = sin8(_mm256_fnmadd_ps(ys, k24, _mm256_fmadd_ps(xs, k32, wave_sp_v)));
            let w_gpu = clamp01_8(_mm256_fmadd_ps(
                wave,
                k007,
                _mm256_fmadd_ps(ys, k055, _mm256_mul_ps(xs, k045)),
            ));
            let local_temp = _mm256_fmadd_ps(w_gpu, delta_v, cpu_v);
            let frac = clamp01_8(_mm256_mul_ps(_mm256_sub_ps(local_temp, lo_v), inv_span_v));
            let x = _mm256_mul_ps(frac, three);
            let ge1 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, one);
            let ge2 = _mm256_cmp_ps::<_CMP_GE_OQ>(x, two);
            let f = _mm256_blendv_ps(
                _mm256_blendv_ps(x, _mm256_sub_ps(x, one), ge1),
                _mm256_sub_ps(x, two),
                ge2,
            );
            let interp = |ch: usize| {
                let a = _mm256_blendv_ps(
                    _mm256_blendv_ps(_mm256_set1_ps(stops[0][ch]), _mm256_set1_ps(stops[1][ch]), ge1),
                    _mm256_set1_ps(stops[2][ch]),
                    ge2,
                );
                let b = _mm256_blendv_ps(
                    _mm256_blendv_ps(_mm256_set1_ps(stops[1][ch]), _mm256_set1_ps(stops[2][ch]), ge1),
                    _mm256_set1_ps(stops[3][ch]),
                    ge2,
                );
                _mm256_fmadd_ps(_mm256_sub_ps(b, a), f, a)
            };
            let mut r = interp(0);
            let mut g = interp(1);
            let mut b = interp(2);
            if is_hot {
                let hot_mask = _mm256_cmp_ps::<_CMP_GE_OQ>(local_temp, hi_v);
                let sc = _mm256_blendv_ps(one, hot_scale_v, hot_mask);
                r = _mm256_mul_ps(r, sc);
                g = _mm256_mul_ps(g, sc);
                b = _mm256_mul_ps(b, sc);
            }
            store_rgb8_prescaled(&mut out[i..i + 8], r, g, b);
        }

        for (dst, &pos) in out[chunks..n].iter_mut().zip(&geom.norm_pos[chunks..n]) {
            let w_gpu = (pos[0] * 0.45
                + pos[1] * 0.55
                + 0.07 * (wave_sp + pos[0] * 3.2 - pos[1] * 2.4).sin())
            .clamp(0.0, 1.0);
            let local_temp = cpu_t + temp_delta * w_gpu;
            let frac = ((local_temp - lo) * inv_span).clamp(0.0, 1.0);
            let x = frac * 3.0;
            let idx = (x as usize).min(2);
            let mut col = lerp3_unclamped(stops[idx], stops[idx + 1], x - idx as f32);
            if local_temp >= hi {
                col = scale3(col, hot_scale);
            }
            *dst = [
                (col[0] + 0.5) as u8,
                (col[1] + 0.5) as u8,
                (col[2] + 0.5) as u8,
            ];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_screen_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        b255: f32,
        inputs: &InputContext,
        out: &mut [[u8; 3]],
    ) {
        let Some(screen) = inputs.screen.as_ref() else {
            out.fill([0, 0, 0]);
            return;
        };
        let w = screen.width();
        let h = screen.height();
        let pixels = screen.pixels();
        if w == 0 || h == 0 || pixels.len() < w * h {
            out.fill([0, 0, 0]);
            return;
        }
        let n = geom.len();
        let chunks = n & !7;
        let max_x = w - 1;
        let max_y = h - 1;
        let fx_scale = max_x as f32;
        let fy_scale = max_y as f32;
        let (x_scale, x_bias) = if params.mirror {
            (-fx_scale, fx_scale + 0.5)
        } else {
            (fx_scale, 0.5)
        };
        let boost = 1.0 + (params.saturation.min(100) as f32) * 0.02;
        const INV_3: f32 = 1.0 / 3.0;
        let c_k = boost * b255;
        let grey_k = (1.0 - boost) * INV_3 * b255;

        let x_scale_v = _mm256_set1_ps(x_scale);
        let x_bias_v = _mm256_set1_ps(x_bias);
        let fy_scale_v = _mm256_set1_ps(fy_scale);
        let half = _mm256_set1_ps(0.5);
        let max_x_i = _mm256_set1_epi32(max_x as i32);
        let max_y_i = _mm256_set1_epi32(max_y as i32);
        let w_i = _mm256_set1_epi32(w as i32);
        let zero = _mm256_setzero_ps();
        let b255_v = _mm256_set1_ps(b255);
        let c_k_v = _mm256_set1_ps(c_k);
        let grey_k_v = _mm256_set1_ps(grey_k);
        let pix_ptr = pixels.as_ptr() as *const f32;

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let x = clamp01_8(xs);
            let y = clamp01_8(ys);
            let xi = _mm256_min_epi32(
                _mm256_cvttps_epi32(_mm256_fmadd_ps(x, x_scale_v, x_bias_v)),
                max_x_i,
            );
            let yi = _mm256_min_epi32(
                _mm256_cvttps_epi32(_mm256_fmadd_ps(y, fy_scale_v, half)),
                max_y_i,
            );
            let pidx = _mm256_add_epi32(_mm256_mullo_epi32(yi, w_i), xi);
            let fidx = _mm256_add_epi32(_mm256_add_epi32(pidx, pidx), pidx);
            let (pr, pg, pb) = unsafe {
                (
                    _mm256_i32gather_ps::<4>(pix_ptr, fidx),
                    _mm256_i32gather_ps::<4>(pix_ptr.add(1), fidx),
                    _mm256_i32gather_ps::<4>(pix_ptr.add(2), fidx),
                )
            };
            let g_off = _mm256_mul_ps(_mm256_add_ps(_mm256_add_ps(pr, pg), pb), grey_k_v);
            let r = _mm256_min_ps(_mm256_max_ps(_mm256_fmadd_ps(pr, c_k_v, g_off), zero), b255_v);
            let g = _mm256_min_ps(_mm256_max_ps(_mm256_fmadd_ps(pg, c_k_v, g_off), zero), b255_v);
            let b = _mm256_min_ps(_mm256_max_ps(_mm256_fmadd_ps(pb, c_k_v, g_off), zero), b255_v);
            store_rgb8_prescaled(&mut out[i..i + 8], r, g, b);
        }

        for (dst, &pos) in out[chunks..n].iter_mut().zip(&geom.norm_pos[chunks..n]) {
            let x = pos[0].clamp(0.0, 1.0);
            let y = pos[1].clamp(0.0, 1.0);
            let xi = ((x * x_scale + x_bias) as usize).min(max_x);
            let yi = ((y * fy_scale + 0.5) as usize).min(max_y);
            let rgb = pixels[yi * w + xi];
            let g_off = (rgb[0] + rgb[1] + rgb[2]) * grey_k;
            *dst = [
                ((rgb[0] * c_k + g_off).clamp(0.0, b255) + 0.5) as u8,
                ((rgb[1] * c_k + g_off).clamp(0.0, b255) + 0.5) as u8,
                ((rgb[2] * c_k + g_off).clamp(0.0, b255) + 0.5) as u8,
            ];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_spectrum_avx2(
        params: &SceneParams,
        geom: &ZoneGeometry,
        b255: f32,
        inputs: &InputContext,
        out: &mut [[u8; 3]],
    ) {
        let Some(aud) = inputs.audio else {
            out.fill([0, 0, 0]);
            return;
        };
        let n = geom.len();
        let chunks = n & !7;
        let gain = 0.4 + 1.6 * (params.sensitivity as f32 * 0.01);
        let hue_base = params.hue_shift as f32 * (1.0 / 360.0) + 0.66;
        let proj = AlongProj::new(params.angle, 1.0);
        let mut band_vals = [0.0f32; crate::inputs::AUDIO_BANDS];
        for (dst, &b) in band_vals.iter_mut().zip(aud.bands.iter()) {
            let lvl = (b * gain).clamp(0.0, 1.0);
            *dst = if lvl > 0.0 { lvl.powf(1.4) * b255 } else { 0.0 };
        }
        let bands_f = crate::inputs::AUDIO_BANDS as f32;
        let max_band = crate::inputs::AUDIO_BANDS - 1;

        let cx = _mm256_set1_ps(proj.cx);
        let cy = _mm256_set1_ps(proj.cy);
        let one = _mm256_set1_ps(1.0);
        let almost_one = _mm256_set1_ps(1.0 - 1e-6);
        let bands_v = _mm256_set1_ps(bands_f);
        let max_band_i = _mm256_set1_epi32(max_band as i32);
        let hue_base_v = _mm256_set1_ps(hue_base);
        let k066 = _mm256_set1_ps(0.66);
        let zero = _mm256_setzero_ps();

        for i in (0..chunks).step_by(8) {
            let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
            let x0 = _mm256_fmadd_ps(ys, cy, _mm256_mul_ps(xs, cx));
            let x1 = _mm256_blendv_ps(x0, almost_one, _mm256_cmp_ps::<_CMP_GE_OQ>(x0, one));
            let x = wrap01_8(x1);
            let bidx = _mm256_min_epi32(_mm256_cvttps_epi32(_mm256_mul_ps(x, bands_v)), max_band_i);
            let v255 = unsafe { _mm256_i32gather_ps::<4>(band_vals.as_ptr(), bidx) };
            let hue = _mm256_fnmadd_ps(x, k066, hue_base_v);
            hsv_to_u8_prescaled8(hue, zero, v255, &mut out[i..i + 8]);
        }

        for (dst, &pos) in out[chunks..n].iter_mut().zip(&geom.norm_pos[chunks..n]) {
            let mut x = proj.project(pos);
            if x >= 1.0 {
                x = 1.0 - 1e-6;
            }
            x = wrap01(x);
            let v255 = band_vals[((x * bands_f) as usize).min(max_band)];
            *dst = if v255 <= 0.0 {
                [0, 0, 0]
            } else {
                hsv_to_u8_prescaled(hue_base - x * 0.66, 0.0, v255)
            };
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    fn blend_uniform_planar8(
        rp: &mut [f32],
        gp: &mut [f32],
        bp: &mut [f32],
        src: [f32; 3],
        mode: BlendMode,
        alpha: f32,
        overwrite: bool,
    ) {
        let n = rp.len();
        let chunks = n & !7;
        if overwrite {
            let sr = _mm256_set1_ps(src[0]);
            let sg = _mm256_set1_ps(src[1]);
            let sb = _mm256_set1_ps(src[2]);
            for i in (0..chunks).step_by(8) {
                unsafe {
                    _mm256_storeu_ps(rp[i..].as_mut_ptr(), sr);
                    _mm256_storeu_ps(gp[i..].as_mut_ptr(), sg);
                    _mm256_storeu_ps(bp[i..].as_mut_ptr(), sb);
                }
            }
            for i in chunks..n {
                rp[i] = src[0];
                gp[i] = src[1];
                bp[i] = src[2];
            }
            return;
        }
        match mode {
            BlendMode::Normal => {
                let inv = 1.0 - alpha;
                let sr = src[0] * alpha;
                let sg = src[1] * alpha;
                let sb = src[2] * alpha;
                let inv_v = _mm256_set1_ps(inv);
                let sr_v = _mm256_set1_ps(sr);
                let sg_v = _mm256_set1_ps(sg);
                let sb_v = _mm256_set1_ps(sb);
                for i in (0..chunks).step_by(8) {
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), _mm256_fmadd_ps(dr, inv_v, sr_v));
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), _mm256_fmadd_ps(dg, inv_v, sg_v));
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), _mm256_fmadd_ps(db, inv_v, sb_v));
                    }
                }
                for i in chunks..n {
                    rp[i] = rp[i] * inv + sr;
                    gp[i] = gp[i] * inv + sg;
                    bp[i] = bp[i] * inv + sb;
                }
            }
            BlendMode::Add => {
                let one = _mm256_set1_ps(1.0);
                let av = _mm256_set1_ps(alpha);
                let sr_v = _mm256_set1_ps(src[0]);
                let sg_v = _mm256_set1_ps(src[1]);
                let sb_v = _mm256_set1_ps(src[2]);
                for i in (0..chunks).step_by(8) {
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        let nr = _mm256_fmadd_ps(_mm256_sub_ps(_mm256_min_ps(_mm256_add_ps(dr, sr_v), one), dr), av, dr);
                        let ng = _mm256_fmadd_ps(_mm256_sub_ps(_mm256_min_ps(_mm256_add_ps(dg, sg_v), one), dg), av, dg);
                        let nb = _mm256_fmadd_ps(_mm256_sub_ps(_mm256_min_ps(_mm256_add_ps(db, sb_v), one), db), av, db);
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), nr);
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), ng);
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), nb);
                    }
                }
                for i in chunks..n {
                    rp[i] += ((rp[i] + src[0]).min(1.0) - rp[i]) * alpha;
                    gp[i] += ((gp[i] + src[1]).min(1.0) - gp[i]) * alpha;
                    bp[i] += ((bp[i] + src[2]).min(1.0) - bp[i]) * alpha;
                }
            }
            BlendMode::Screen => {
                let k0 = src[0] * alpha;
                let k1 = src[1] * alpha;
                let k2 = src[2] * alpha;
                let one = _mm256_set1_ps(1.0);
                let k0_v = _mm256_set1_ps(k0);
                let k1_v = _mm256_set1_ps(k1);
                let k2_v = _mm256_set1_ps(k2);
                for i in (0..chunks).step_by(8) {
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), _mm256_fmadd_ps(_mm256_sub_ps(one, dr), k0_v, dr));
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), _mm256_fmadd_ps(_mm256_sub_ps(one, dg), k1_v, dg));
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), _mm256_fmadd_ps(_mm256_sub_ps(one, db), k2_v, db));
                    }
                }
                for i in chunks..n {
                    rp[i] += (1.0 - rp[i]) * k0;
                    gp[i] += (1.0 - gp[i]) * k1;
                    bp[i] += (1.0 - bp[i]) * k2;
                }
            }
            BlendMode::Multiply => {
                let m0 = 1.0 + (src[0] - 1.0) * alpha;
                let m1 = 1.0 + (src[1] - 1.0) * alpha;
                let m2 = 1.0 + (src[2] - 1.0) * alpha;
                let m0_v = _mm256_set1_ps(m0);
                let m1_v = _mm256_set1_ps(m1);
                let m2_v = _mm256_set1_ps(m2);
                for i in (0..chunks).step_by(8) {
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), _mm256_mul_ps(dr, m0_v));
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), _mm256_mul_ps(dg, m1_v));
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), _mm256_mul_ps(db, m2_v));
                    }
                }
                for i in chunks..n {
                    rp[i] *= m0;
                    gp[i] *= m1;
                    bp[i] *= m2;
                }
            }
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn blend_all_planar8(
        rp: &mut [f32],
        gp: &mut [f32],
        bp: &mut [f32],
        geom: &ZoneGeometry,
        mode: BlendMode,
        alpha: f32,
        overwrite: bool,
        mut eval8: impl FnMut(usize, __m256, __m256, __m256) -> Rgb8,
        mut eval1: impl FnMut(usize, [f32; 2], f32) -> [f32; 3],
    ) {
        let n = rp.len().min(geom.norm_pos.len()).min(geom.local.len());
        let chunks = n & !7;
        if overwrite {
            for i in (0..chunks).step_by(8) {
                let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                let src = eval8(i, xs, ys, loc);
                unsafe {
                    _mm256_storeu_ps(rp[i..].as_mut_ptr(), src.r);
                    _mm256_storeu_ps(gp[i..].as_mut_ptr(), src.g);
                    _mm256_storeu_ps(bp[i..].as_mut_ptr(), src.b);
                }
            }
            for i in chunks..n {
                let src = eval1(i, geom.norm_pos[i], geom.local[i]);
                rp[i] = src[0];
                gp[i] = src[1];
                bp[i] = src[2];
            }
            return;
        }
        let av = _mm256_set1_ps(alpha);
        let one = _mm256_set1_ps(1.0);
        match mode {
            BlendMode::Normal => {
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    let src = eval8(i, xs, ys, loc);
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), _mm256_fmadd_ps(_mm256_sub_ps(src.r, dr), av, dr));
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), _mm256_fmadd_ps(_mm256_sub_ps(src.g, dg), av, dg));
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), _mm256_fmadd_ps(_mm256_sub_ps(src.b, db), av, db));
                    }
                }
                for i in chunks..n {
                    let src = eval1(i, geom.norm_pos[i], geom.local[i]);
                    rp[i] += (src[0] - rp[i]) * alpha;
                    gp[i] += (src[1] - gp[i]) * alpha;
                    bp[i] += (src[2] - bp[i]) * alpha;
                }
            }
            BlendMode::Add => {
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    let src = eval8(i, xs, ys, loc);
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        let nr = _mm256_fmadd_ps(_mm256_sub_ps(_mm256_min_ps(_mm256_add_ps(dr, src.r), one), dr), av, dr);
                        let ng = _mm256_fmadd_ps(_mm256_sub_ps(_mm256_min_ps(_mm256_add_ps(dg, src.g), one), dg), av, dg);
                        let nb = _mm256_fmadd_ps(_mm256_sub_ps(_mm256_min_ps(_mm256_add_ps(db, src.b), one), db), av, db);
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), nr);
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), ng);
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), nb);
                    }
                }
                for i in chunks..n {
                    let src = eval1(i, geom.norm_pos[i], geom.local[i]);
                    rp[i] += ((rp[i] + src[0]).min(1.0) - rp[i]) * alpha;
                    gp[i] += ((gp[i] + src[1]).min(1.0) - gp[i]) * alpha;
                    bp[i] += ((bp[i] + src[2]).min(1.0) - bp[i]) * alpha;
                }
            }
            BlendMode::Screen => {
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    let src = eval8(i, xs, ys, loc);
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        let nr = _mm256_fmadd_ps(_mm256_mul_ps(_mm256_sub_ps(one, dr), src.r), av, dr);
                        let ng = _mm256_fmadd_ps(_mm256_mul_ps(_mm256_sub_ps(one, dg), src.g), av, dg);
                        let nb = _mm256_fmadd_ps(_mm256_mul_ps(_mm256_sub_ps(one, db), src.b), av, db);
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), nr);
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), ng);
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), nb);
                    }
                }
                for i in chunks..n {
                    let src = eval1(i, geom.norm_pos[i], geom.local[i]);
                    rp[i] += (1.0 - rp[i]) * src[0] * alpha;
                    gp[i] += (1.0 - gp[i]) * src[1] * alpha;
                    bp[i] += (1.0 - bp[i]) * src[2] * alpha;
                }
            }
            BlendMode::Multiply => {
                for i in (0..chunks).step_by(8) {
                    let (xs, ys) = load_xy8(&geom.norm_pos[i..i + 8]);
                    let loc = unsafe { _mm256_loadu_ps(geom.local[i..].as_ptr()) };
                    let src = eval8(i, xs, ys, loc);
                    unsafe {
                        let dr = _mm256_loadu_ps(rp[i..].as_ptr());
                        let dg = _mm256_loadu_ps(gp[i..].as_ptr());
                        let db = _mm256_loadu_ps(bp[i..].as_ptr());
                        let nr = _mm256_fmadd_ps(_mm256_mul_ps(dr, _mm256_sub_ps(src.r, one)), av, dr);
                        let ng = _mm256_fmadd_ps(_mm256_mul_ps(dg, _mm256_sub_ps(src.g, one)), av, dg);
                        let nb = _mm256_fmadd_ps(_mm256_mul_ps(db, _mm256_sub_ps(src.b, one)), av, db);
                        _mm256_storeu_ps(rp[i..].as_mut_ptr(), nr);
                        _mm256_storeu_ps(gp[i..].as_mut_ptr(), ng);
                        _mm256_storeu_ps(bp[i..].as_mut_ptr(), nb);
                    }
                }
                for i in chunks..n {
                    let src = eval1(i, geom.norm_pos[i], geom.local[i]);
                    rp[i] += rp[i] * (src[0] - 1.0) * alpha;
                    gp[i] += gp[i] * (src[1] - 1.0) * alpha;
                    bp[i] += bp[i] * (src[2] - 1.0) * alpha;
                }
            }
        }
    }

    #[target_feature(enable = "avx2,fma")]
    fn render_studio_avx2(
        studio: &LayerStack,
        geom: &ZoneGeometry,
        t: f64,
        b255: f32,
        inputs: &InputContext,
        scratch: &mut EffectScratch,
        out: &mut [[u8; 3]],
    ) {
        let n = geom.len();
        let chunks = n & !7;
        let master_rate = studio.master_speed as f64 * 0.01;
        let st = t * master_rate;
        let aud = inputs.audio_frame();
        if scratch.studio_buf.len() != n {
            scratch.studio_buf.resize(n, [0.0f32; 3]);
        }
        // Reinterpret the existing [f32; 3] scratch buffer as 3 contiguous f32 planes
        // (zero extra allocations, preserves studio_buf.as_ptr()).
        let flat = scratch.studio_buf[..n].as_flattened_mut();
        let (rp, rest) = flat.split_at_mut(n);
        let (gp, bp) = rest.split_at_mut(n);

        let mut is_first_layer = true;
        let mut zeroed = false;
        for layer in &studio.layers {
            if !layer.enabled || layer.opacity == 0 {
                continue;
            }
            let base_alpha = layer.opacity as f32 * 0.01;
            let alpha = if layer.react > 0 {
                let r_mod = layer.react as f32 * 0.01;
                let energy = if aud.beat {
                    1.0
                } else {
                    (aud.bass * 1.4).clamp(0.0, 1.0)
                };
                (base_alpha * ((1.0 - 0.65 * r_mod) + 0.65 * r_mod * energy)).clamp(0.0, 1.0)
            } else {
                base_alpha
            };
            let overwrite =
                is_first_layer && layer.blend == BlendMode::Normal && alpha >= 1.0 - 1e-6;
            if is_first_layer && !overwrite {
                rp.fill(0.0);
                gp.fill(0.0);
                bp.fill(0.0);
                zeroed = true;
            }
            is_first_layer = false;
            apply_studio_layer_avx2(layer, geom, st, &aud, alpha, overwrite, rp, gp, bp);
        }

        if is_first_layer && !zeroed {
            out.fill([0, 0, 0]);
            return;
        }

        let b255_v = _mm256_set1_ps(b255);
        for i in (0..chunks).step_by(8) {
            let (r, g, b) = unsafe {
                (
                    _mm256_loadu_ps(rp[i..].as_ptr()),
                    _mm256_loadu_ps(gp[i..].as_ptr()),
                    _mm256_loadu_ps(bp[i..].as_ptr()),
                )
            };
            store_rgb8_prescaled(
                &mut out[i..i + 8],
                _mm256_mul_ps(clamp01_8(r), b255_v),
                _mm256_mul_ps(clamp01_8(g), b255_v),
                _mm256_mul_ps(clamp01_8(b), b255_v),
            );
        }
        for (offset, dst) in out[chunks..n].iter_mut().enumerate() {
            let i = chunks + offset;
            *dst = [
                (rp[i].clamp(0.0, 1.0) * b255 + 0.5) as u8,
                (gp[i].clamp(0.0, 1.0) * b255 + 0.5) as u8,
                (bp[i].clamp(0.0, 1.0) * b255 + 0.5) as u8,
            ];
        }
    }

    #[target_feature(enable = "avx2,fma")]
    #[allow(clippy::too_many_arguments)]
    fn apply_studio_layer_avx2(
        layer: &Layer,
        geom: &ZoneGeometry,
        t: f64,
        audio: &AudioFrame,
        alpha: f32,
        overwrite: bool,
        rp: &mut [f32],
        gp: &mut [f32],
        bp: &mut [f32],
    ) {
        let fg = rgb_f(layer.color);
        let bg = rgb_f(layer.secondary);
        let blend = layer.blend;
        let fgr = _mm256_set1_ps(fg[0]);
        let fgg = _mm256_set1_ps(fg[1]);
        let fgb = _mm256_set1_ps(fg[2]);
        let bgr = _mm256_set1_ps(bg[0]);
        let bgg = _mm256_set1_ps(bg[1]);
        let bgb = _mm256_set1_ps(bg[2]);
        let zero = _mm256_setzero_ps();
        let half = _mm256_set1_ps(0.5);
        let one = _mm256_set1_ps(1.0);
        let two = _mm256_set1_ps(2.0);
        let neg_one = _mm256_set1_ps(-1.0);

        match layer.kind {
            LayerKind::Solid => {
                blend_uniform_planar8(rp, gp, bp, fg, blend, alpha, overwrite);
            }
            LayerKind::Gradient => {
                let scale = 0.3 + 1.4 * (layer.scale as f32 * 0.01);
                let drift = wrap01_f64(speed_hz(layer.speed, 0.005, 0.25) as f64 * t) as f32;
                let proj = AlongProj::new(layer.angle, scale);
                let cx = _mm256_set1_ps(proj.cx);
                let cy = _mm256_set1_ps(proj.cy);
                let drift_v = _mm256_set1_ps(drift);
                let dr = _mm256_set1_ps(bg[0] - fg[0]);
                let dg = _mm256_set1_ps(bg[1] - fg[1]);
                let db = _mm256_set1_ps(bg[2] - fg[2]);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let w = wrap01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, drift_v)));
                        let s = _mm256_sub_ps(one, abs8(_mm256_fmadd_ps(two, w, neg_one)));
                        Rgb8 {
                            r: _mm256_fmadd_ps(dr, s, fgr),
                            g: _mm256_fmadd_ps(dg, s, fgg),
                            b: _mm256_fmadd_ps(db, s, fgb),
                        }
                    },
                    |_, pos, _| {
                        let mut s = wrap01(proj.project(pos) + drift);
                        s = 1.0 - (2.0 * s - 1.0).abs();
                        lerp3_unclamped(fg, bg, s)
                    },
                );
            }
            LayerKind::Rainbow => {
                let scale = 0.4 + 2.4 * (1.0 - layer.scale as f32 * 0.01);
                let shift = wrap01_f64(speed_hz(layer.speed, 0.02, 0.8) as f64 * t) as f32;
                let proj = AlongProj::new(layer.angle, scale);
                let cx = _mm256_set1_ps(proj.cx);
                let cy = _mm256_set1_ps(proj.cy);
                let neg_shift = _mm256_set1_ps(-shift);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let h = _mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, neg_shift));
                        hsv_full_sat8(h, one)
                    },
                    |_, pos, _| hsv_full_sat(proj.project(pos) - shift, 1.0),
                );
            }
            LayerKind::Plasma => {
                let sp64 = speed_hz(layer.speed, 0.2, 1.8) as f64 * t;
                let sp1 = wrap_tau_f64(sp64);
                let sp2 = wrap_tau_f64(sp64 * 0.7);
                let sp3 = wrap_tau_f64(sp64 * 1.1);
                let sc = 2.0 + 6.0 * (layer.scale as f32 * 0.01);
                let sc07 = sc * 0.7;
                const INV_6: f32 = 1.0 / 6.0;
                let sc_v = _mm256_set1_ps(sc);
                let sc07_v = _mm256_set1_ps(sc07);
                let sp1_v = _mm256_set1_ps(sp1);
                let neg_sp2_v = _mm256_set1_ps(-sp2);
                let sp3_v = _mm256_set1_ps(sp3);
                let inv6_v = _mm256_set1_ps(INV_6);
                let dr = _mm256_set1_ps(bg[0] - fg[0]);
                let dg = _mm256_set1_ps(bg[1] - fg[1]);
                let db = _mm256_set1_ps(bg[2] - fg[2]);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let v1 = sin8(_mm256_fmadd_ps(xs, sc_v, sp1_v));
                        let v2 = cos8(_mm256_fmadd_ps(ys, sc_v, neg_sp2_v));
                        let v3 = sin8(_mm256_fmadd_ps(_mm256_add_ps(xs, ys), sc07_v, sp3_v));
                        let mix = clamp01_8(_mm256_fmadd_ps(
                            _mm256_add_ps(_mm256_add_ps(v1, v2), v3),
                            inv6_v,
                            half,
                        ));
                        Rgb8 {
                            r: _mm256_fmadd_ps(dr, mix, fgr),
                            g: _mm256_fmadd_ps(dg, mix, fgg),
                            b: _mm256_fmadd_ps(db, mix, fgb),
                        }
                    },
                    |_, pos, _| {
                        let v1 = fast_sin(pos[0] * sc + sp1);
                        let v2 = fast_cos(pos[1] * sc - sp2);
                        let v3 = fast_sin((pos[0] + pos[1]) * sc07 + sp3);
                        let mix = (v1 + v2 + v3) * INV_6 + 0.5;
                        lerp3_unclamped(fg, bg, mix.clamp(0.0, 1.0))
                    },
                );
            }
            LayerKind::Wave => {
                let freq = 2.0 + 10.0 * (1.0 - layer.scale as f32 * 0.01);
                let shift_tau = wrap01_f64(speed_hz(layer.speed, 0.2, 2.5) as f64 * t) as f32 * TAU;
                let proj = AlongProj::new(layer.angle, freq * TAU);
                let cx = _mm256_set1_ps(proj.cx);
                let cy = _mm256_set1_ps(proj.cy);
                let neg_shift = _mm256_set1_ps(-shift_tau);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let w = _mm256_fmadd_ps(
                            half,
                            sin8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, neg_shift))),
                            half,
                        );
                        let w2 = _mm256_mul_ps(w, w);
                        Rgb8 {
                            r: _mm256_mul_ps(fgr, w2),
                            g: _mm256_mul_ps(fgg, w2),
                            b: _mm256_mul_ps(fgb, w2),
                        }
                    },
                    |_, pos, _| {
                        let w = 0.5 + 0.5 * fast_sin(proj.project(pos) - shift_tau);
                        scale3(fg, w * w)
                    },
                );
            }
            LayerKind::Scanner => {
                let p = wrap01_f64(speed_hz(layer.speed, 0.1, 1.0) as f64 * t) as f32;
                let bar = 1.0 - (2.0 * p - 1.0).abs();
                let inv_width = 1.0 / (layer.scale as f32 * 0.01).clamp(0.05, 0.6);
                let proj = AlongNormProj::new(layer.angle);
                let cx = _mm256_set1_ps(proj.cx);
                let cy = _mm256_set1_ps(proj.cy);
                let bias = _mm256_set1_ps(proj.bias);
                let bar_v = _mm256_set1_ps(bar);
                let inv_w_v = _mm256_set1_ps(inv_width);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let pr = clamp01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, bias)));
                        let dist = abs8(_mm256_sub_ps(pr, bar_v));
                        let u = _mm256_max_ps(_mm256_fnmadd_ps(dist, inv_w_v, one), zero);
                        let u2 = _mm256_mul_ps(u, u);
                        Rgb8 {
                            r: _mm256_mul_ps(fgr, u2),
                            g: _mm256_mul_ps(fgg, u2),
                            b: _mm256_mul_ps(fgb, u2),
                        }
                    },
                    |_, pos, _| {
                        let dist = (proj.project(pos) - bar).abs();
                        let u = (1.0 - dist * inv_width).max(0.0);
                        scale3(fg, u * u)
                    },
                );
            }
            LayerKind::Comet => {
                let head = wrap01_f64(speed_hz(layer.speed, 0.08, 2.0) as f64 * t) as f32;
                let inv_tail = 1.0 / (0.06 + 0.8 * (layer.scale as f32 * 0.01));
                let head_v = _mm256_set1_ps(head);
                let inv_tail_v = _mm256_set1_ps(inv_tail);
                let dr = _mm256_set1_ps(fg[0] - bg[0]);
                let dg = _mm256_set1_ps(fg[1] - bg[1]);
                let db = _mm256_set1_ps(fg[2] - bg[2]);
                if layer.reverse {
                    blend_all_planar8(
                        rp,
                        gp,
                        bp,
                        geom,
                        blend,
                        alpha,
                        overwrite,
                        |_, _, _, loc| {
                            let d0 = _mm256_sub_ps(loc, head_v);
                            let d = _mm256_add_ps(d0, _mm256_and_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(d0, zero), one));
                            let u = _mm256_max_ps(_mm256_fnmadd_ps(d, inv_tail_v, one), zero);
                            let u2 = _mm256_mul_ps(u, u);
                            Rgb8 {
                                r: _mm256_fmadd_ps(dr, u2, bgr),
                                g: _mm256_fmadd_ps(dg, u2, bgg),
                                b: _mm256_fmadd_ps(db, u2, bgb),
                            }
                        },
                        |_, _, local| {
                            let mut d = local - head;
                            if d < 0.0 {
                                d += 1.0;
                            }
                            let u = (1.0 - d * inv_tail).max(0.0);
                            lerp3_unclamped(bg, fg, u * u)
                        },
                    );
                } else {
                    blend_all_planar8(
                        rp,
                        gp,
                        bp,
                        geom,
                        blend,
                        alpha,
                        overwrite,
                        |_, _, _, loc| {
                            let d0 = _mm256_sub_ps(head_v, loc);
                            let d = _mm256_add_ps(d0, _mm256_and_ps(_mm256_cmp_ps::<_CMP_LT_OQ>(d0, zero), one));
                            let u = _mm256_max_ps(_mm256_fnmadd_ps(d, inv_tail_v, one), zero);
                            let u2 = _mm256_mul_ps(u, u);
                            Rgb8 {
                                r: _mm256_fmadd_ps(dr, u2, bgr),
                                g: _mm256_fmadd_ps(dg, u2, bgg),
                                b: _mm256_fmadd_ps(db, u2, bgb),
                            }
                        },
                        |_, _, local| {
                            let mut d = head - local;
                            if d < 0.0 {
                                d += 1.0;
                            }
                            let u = (1.0 - d * inv_tail).max(0.0);
                            lerp3_unclamped(bg, fg, u * u)
                        },
                    );
                }
            }
            LayerKind::Chase => {
                let head = wrap01_f64(speed_hz(layer.speed, 0.08, 1.8) as f64 * t) as f32;
                let sign = if layer.reverse { 1.0 } else { -1.0 };
                let head_rad = head * sign * (3.0 * TAU);
                const THREE_TAU: f32 = 3.0 * TAU;
                let tt_v = _mm256_set1_ps(THREE_TAU);
                let hr_v = _mm256_set1_ps(head_rad);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, _, _, loc| {
                        let k = _mm256_fmadd_ps(half, cos8(_mm256_fmadd_ps(loc, tt_v, hr_v)), half);
                        let k2 = _mm256_mul_ps(k, k);
                        Rgb8 {
                            r: _mm256_mul_ps(fgr, k2),
                            g: _mm256_mul_ps(fgg, k2),
                            b: _mm256_mul_ps(fgb, k2),
                        }
                    },
                    |_, _, local| {
                        let k = 0.5 + 0.5 * fast_cos(local * THREE_TAU + head_rad);
                        scale3(fg, k * k)
                    },
                );
            }
            LayerKind::Sparkles => {
                let rate = speed_hz(layer.speed, 0.5, 5.0) as f64;
                let t_rate = t * rate;
                let threshold = 1.0 - (layer.scale as f32 / 120.0).clamp(0.05, 0.75);
                let t_floor = floor_i64(t_rate);
                let t_floor_d = _mm256_set1_pd(t_floor as f64);
                let t_floor_i = _mm256_set1_epi32(t_floor as i32);
                let t_rate_d = _mm256_set1_pd(t_rate);
                let d037 = _mm256_set1_pd(0.37);
                let ramp_lo = _mm256_setr_pd(0.0, 1.0, 2.0, 3.0);
                let ramp_hi = _mm256_setr_pd(4.0, 5.0, 6.0, 7.0);
                let idx_ramp = _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7);
                let k1 = _mm256_set1_epi32(0x9E37_79B9_u32 as i32);
                let k2 = _mm256_set1_epi32(0x85EB_CA6B_u32 as i32);
                let k3 = _mm256_set1_epi32(0xC2B2_AE35_u32 as i32);
                let exp_bits = _mm256_set1_epi32(0x3F80_0000_u32 as i32);
                let thresh_v = _mm256_set1_ps(threshold);

                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |base_i, _, _, _| {
                        let base_d = _mm256_set1_pd(base_i as f64);
                        let ph_lo = _mm256_fmadd_pd(_mm256_add_pd(base_d, ramp_lo), d037, t_rate_d);
                        let ph_hi = _mm256_fmadd_pd(_mm256_add_pd(base_d, ramp_hi), d037, t_rate_d);
                        let fl_lo = _mm256_floor_pd(ph_lo);
                        let fl_hi = _mm256_floor_pd(ph_hi);
                        let frac_lo = _mm256_cvtpd_ps(_mm256_sub_pd(ph_lo, fl_lo));
                        let frac_hi = _mm256_cvtpd_ps(_mm256_sub_pd(ph_hi, fl_hi));
                        let frac = _mm256_insertf128_ps::<1>(_mm256_castps128_ps256(frac_lo), frac_hi);

                        let d_lo = _mm256_cvttpd_epi32(_mm256_sub_pd(fl_lo, t_floor_d));
                        let d_hi = _mm256_cvttpd_epi32(_mm256_sub_pd(fl_hi, t_floor_d));
                        let delta = _mm256_inserti128_si256::<1>(_mm256_castsi128_si256(d_lo), d_hi);
                        let buckets = _mm256_add_epi32(t_floor_i, delta);
                        let idxs = _mm256_add_epi32(_mm256_set1_epi32(base_i as i32), idx_ramp);

                        let mut x = _mm256_xor_si256(
                            _mm256_mullo_epi32(idxs, k1),
                            _mm256_mullo_epi32(buckets, k2),
                        );
                        x = _mm256_mullo_epi32(_mm256_xor_si256(x, _mm256_srli_epi32::<13>(x)), k3);
                        let u_hash = _mm256_xor_si256(x, _mm256_srli_epi32::<16>(x));
                        let hash = _mm256_sub_ps(
                            _mm256_castsi256_ps(_mm256_or_si256(exp_bits, _mm256_srli_epi32::<9>(u_hash))),
                            one,
                        );
                        let mask = _mm256_cmp_ps::<_CMP_GT_OQ>(hash, thresh_v);
                        let u = _mm256_sub_ps(one, frac);
                        let w = _mm256_and_ps(_mm256_mul_ps(u, u), mask);
                        Rgb8 {
                            r: _mm256_mul_ps(fgr, w),
                            g: _mm256_mul_ps(fgg, w),
                            b: _mm256_mul_ps(fgb, w),
                        }
                    },
                    |idx, _, _| {
                        let phase = t_rate + (idx as f64) * 0.37;
                        let p_floor = floor_i64(phase);
                        let frac = (phase - p_floor as f64) as f32;
                        let hash = sparkle_hash(idx as u32, p_floor as u32);
                        if hash > threshold {
                            let u = 1.0 - frac;
                            scale3(fg, u * u)
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    },
                );
            }
            LayerKind::Breathing => {
                let phase = wrap_tau_f64(TAU64 * speed_hz(layer.speed, 0.05, 0.7) as f64 * t);
                let k = 0.5 - 0.5 * fast_cos(phase);
                let src = scale3(fg, 0.1 + 0.9 * k * k);
                blend_uniform_planar8(rp, gp, bp, src, blend, alpha, overwrite);
            }
            LayerKind::Beat => {
                let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
                let hit = if audio.beat {
                    1.0
                } else {
                    (audio.bass * gain).clamp(0.0, 1.0)
                };
                let src = scale3(fg, hit);
                blend_uniform_planar8(rp, gp, bp, src, blend, alpha, overwrite);
            }
            LayerKind::Spectrum => {
                let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
                let proj = AlongNormProj::new(layer.angle);
                let hue_base = layer.scale as f32 * 0.01 + 0.66;
                let mut band_vals = [0.0f32; crate::inputs::AUDIO_BANDS];
                for (dst, &b) in band_vals.iter_mut().zip(audio.bands.iter()) {
                    let lvl = (b * gain).clamp(0.0, 1.0);
                    *dst = if lvl > 0.0 { lvl.powf(1.4) } else { 0.0 };
                }
                let bands_f = crate::inputs::AUDIO_BANDS as f32;
                let max_band = crate::inputs::AUDIO_BANDS - 1;
                let cx = _mm256_set1_ps(proj.cx);
                let cy = _mm256_set1_ps(proj.cy);
                let bias = _mm256_set1_ps(proj.bias);
                let cap = _mm256_set1_ps(0.999_999);
                let bands_v = _mm256_set1_ps(bands_f);
                let max_band_i = _mm256_set1_epi32(max_band as i32);
                let hue_base_v = _mm256_set1_ps(hue_base);
                let k066 = _mm256_set1_ps(0.66);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let s = _mm256_min_ps(
                            clamp01_8(_mm256_fmadd_ps(ys, cy, _mm256_fmadd_ps(xs, cx, bias))),
                            cap,
                        );
                        let bidx = _mm256_min_epi32(_mm256_cvttps_epi32(_mm256_mul_ps(s, bands_v)), max_band_i);
                        let v = unsafe { _mm256_i32gather_ps::<4>(band_vals.as_ptr(), bidx) };
                        hsv_full_sat8(_mm256_fnmadd_ps(s, k066, hue_base_v), v)
                    },
                    |_, pos, _| {
                        let s = proj.project(pos).min(0.999_999);
                        let v = band_vals[((s * bands_f) as usize).min(max_band)];
                        if v <= 0.0 {
                            [0.0, 0.0, 0.0]
                        } else {
                            hsv_full_sat(hue_base - s * 0.66, v)
                        }
                    },
                );
            }
            LayerKind::Bass => {
                let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
                let r = (0.05
                    + (layer.scale as f32 * 0.01) * 0.9 * (audio.bass * gain).clamp(0.0, 1.0))
                .max(0.01);
                let r_sq = r * r;
                let inv_r = 1.0 / r;
                let k16 = _mm256_set1_ps(1.6);
                let r_sq_v = _mm256_set1_ps(r_sq);
                let inv_r_v = _mm256_set1_ps(inv_r);
                blend_all_planar8(
                    rp,
                    gp,
                    bp,
                    geom,
                    blend,
                    alpha,
                    overwrite,
                    |_, xs, ys, _| {
                        let dx = _mm256_mul_ps(_mm256_sub_ps(xs, half), k16);
                        let dy = _mm256_sub_ps(ys, half);
                        let d2 = _mm256_fmadd_ps(dy, dy, _mm256_mul_ps(dx, dx));
                        let hit = _mm256_cmp_ps::<_CMP_LT_OQ>(d2, r_sq_v);
                        if _mm256_movemask_ps(hit) == 0 {
                            Rgb8 { r: zero, g: zero, b: zero }
                        } else {
                            let u = _mm256_max_ps(_mm256_fnmadd_ps(_mm256_sqrt_ps(d2), inv_r_v, one), zero);
                            let w = _mm256_and_ps(_mm256_mul_ps(u, _mm256_sqrt_ps(u)), hit);
                            Rgb8 {
                                r: _mm256_mul_ps(fgr, w),
                                g: _mm256_mul_ps(fgg, w),
                                b: _mm256_mul_ps(fgb, w),
                            }
                        }
                    },
                    |_, pos, _| {
                        let dx = (pos[0] - 0.5) * 1.6;
                        let dy = pos[1] - 0.5;
                        let d2 = dx * dx + dy * dy;
                        if d2 < r_sq {
                            let u = 1.0 - d2.sqrt() * inv_r;
                            scale3(fg, u * u.sqrt())
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{ZoneGeometry, sample_case_zones};
    use crate::inputs::{ScreenFrame, synthetic_test_beat};

    #[test]
    fn studio_layers_compose_without_webview() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let stack = LayerStack::default();
        let sensors = SensorSnapshot::default();
        let frame = render_zone(
            EffectId::Studio,
            &SceneParams::default(),
            &stack,
            &geom,
            1.25,
            100,
            true,
            &sensors,
        );
        assert_eq!(frame.len(), geom.len());
        assert!(frame.iter().any(|rgb| rgb[0] > 0 || rgb[1] > 0 || rgb[2] > 0));
    }

    #[test]
    fn off_or_zero_brightness_renders_black() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let frame = render_zone(
            EffectId::Rainbow,
            &SceneParams::default(),
            &LayerStack::default(),
            &geom,
            2.0,
            100,
            false,
            &SensorSnapshot::default(),
        );
        assert!(frame.iter().all(|&c| c == [0, 0, 0]));
    }

    #[test]
    fn screen_spectrum_pulse_and_music_layers_render() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[3]);
        let screen = ScreenFrame::from_grid(2, 2, vec![[1.0, 0.2, 0.0], [0.0, 0.4, 1.0], [0.2, 0.8, 0.2], [0.9, 0.1, 0.9]]);
        let audio = synthetic_test_beat(0.02);
        let ctx = InputContext::new(Some(screen), Some(audio));
        let sensors = SensorSnapshot::default();

        let screen_frame = render_zone_with_inputs(
            EffectId::Screen,
            &SceneParams {
                saturation: 40,
                mirror: true,
                ..SceneParams::default()
            },
            &LayerStack::default(),
            &geom,
            0.5,
            100,
            true,
            &sensors,
            &ctx,
        );
        assert!(screen_frame.iter().any(|c| c[0] > 0 || c[2] > 0));

        let spec_frame = render_zone_with_inputs(
            EffectId::Spectrum,
            &SceneParams::default(),
            &LayerStack::default(),
            &geom,
            0.5,
            100,
            true,
            &sensors,
            &ctx,
        );
        assert!(spec_frame.iter().any(|c| c[0] > 0 || c[1] > 0 || c[2] > 0));

        let pulse_frame = render_zone_with_inputs(
            EffectId::Pulse,
            &SceneParams::default(),
            &LayerStack::default(),
            &geom,
            0.5,
            100,
            true,
            &sensors,
            &ctx,
        );
        assert!(pulse_frame.iter().any(|c| c[2] > 50));

        let surprise = surprise_me_stack(42);
        assert!(surprise.layers.len() >= 2);
        let st_frame = render_zone_with_inputs(
            EffectId::Studio,
            &SceneParams::default(),
            &surprise,
            &geom,
            1.0,
            100,
            true,
            &sensors,
            &ctx,
        );
        assert_eq!(st_frame.len(), geom.len());
    }

    #[test]
    fn four_new_effects_and_ten_harmonies_render_vividly() {
        assert_eq!(EffectId::ALL.len(), 20);
        assert_eq!(HARMONIES.len(), 10);
        for h in HARMONIES {
            assert!(!h.name.is_empty());
        }

        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let params = SceneParams {
            colors: HARMONIES[0].colors.to_vec(),
            ..SceneParams::default()
        };
        let cool_sensors = SensorSnapshot {
            cpu_temp: Some(38.0),
            gpu_temp: Some(36.0),
            ..SensorSnapshot::default()
        };
        let hot_sensors = SensorSnapshot {
            cpu_temp: Some(84.0),
            gpu_temp: Some(82.0),
            ..SensorSnapshot::default()
        };

        for eff in [
            EffectId::Aurora,
            EffectId::FireflySwarm,
            EffectId::MeteorShower,
            EffectId::Heatmap,
        ] {
            assert!(eff.is_animated());
            assert!(!eff.needs_screen());
            assert!(!eff.needs_audio());
            let f1 = render_zone(eff, &params, &LayerStack::default(), &geom, 0.5, 100, true, &cool_sensors);
            let f2 = render_zone(eff, &params, &LayerStack::default(), &geom, 2.7, 100, true, &cool_sensors);
            assert_eq!(f1.len(), geom.len());
            assert!(f1.iter().any(|c| c[0] > 10 || c[1] > 10 || c[2] > 10));
            if eff != EffectId::Heatmap {
                assert_ne!(f1, f2, "effect {:?} should animate over time", eff);
            }
        }

        // Heatmap shifts significantly redder when CPU/GPU temps rise
        let cool_hm = render_zone(
            EffectId::Heatmap,
            &params,
            &LayerStack::default(),
            &geom,
            1.0,
            100,
            true,
            &cool_sensors,
        );
        let hot_hm = render_zone(
            EffectId::Heatmap,
            &params,
            &LayerStack::default(),
            &geom,
            1.0,
            100,
            true,
            &hot_sensors,
        );
        let cool_r: u32 = cool_hm.iter().map(|c| c[0] as u32).sum();
        let hot_r: u32 = hot_hm.iter().map(|c| c[0] as u32).sum();
        assert!(hot_r > cool_r + 1000, "hot heatmap should be much warmer than cool");
    }

    #[test]
    fn render_effect_into_reuses_buffers_across_all_effects_without_reallocating() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let params = SceneParams {
            colors: HARMONIES[0].colors.to_vec(),
            ..SceneParams::default()
        };
        let stack = LayerStack::default();
        let sensors = SensorSnapshot::default();
        let inputs = InputContext::empty();
        let mut scratch = EffectScratch::new();
        let mut out = Vec::with_capacity(geom.len());

        // Warm up Gradient, Studio, and output buffer
        render_effect_into(
            EffectId::Gradient,
            &params,
            &stack,
            &geom,
            0.25,
            100,
            true,
            &sensors,
            &inputs,
            &mut scratch,
            &mut out,
        );
        render_effect_into(
            EffectId::Studio,
            &params,
            &stack,
            &geom,
            0.25,
            100,
            true,
            &sensors,
            &inputs,
            &mut scratch,
            &mut out,
        );

        let out_ptr = out.as_ptr();
        let out_cap = out.capacity();
        let stops_ptr = scratch.stops.as_ptr();
        let studio_ptr = scratch.studio_buf.as_ptr();

        for eff in EffectId::ALL {
            render_effect_into(
                eff,
                &params,
                &stack,
                &geom,
                1.5,
                100,
                true,
                &sensors,
                &inputs,
                &mut scratch,
                &mut out,
            );
            assert_eq!(out.len(), geom.len(), "{eff:?} must always emit geom.len() colors");
            assert_eq!(out.as_ptr(), out_ptr, "{eff:?} reallocated out buffer");
            assert_eq!(out.capacity(), out_cap);
        }
        assert_eq!(scratch.stops.as_ptr(), stops_ptr);
        assert_eq!(scratch.studio_buf.as_ptr(), studio_ptr);
    }

    #[test]
    fn render_effect_into_retains_sub_frame_precision_after_ten_days() {
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let params = SceneParams {
            speed: 80,
            ..SceneParams::default()
        };
        let stack = LayerStack::default();
        let sensors = SensorSnapshot::default();
        let inputs = InputContext::empty();
        let mut scratch = EffectScratch::new();
        let mut f1 = Vec::with_capacity(geom.len());
        let mut f2 = Vec::with_capacity(geom.len());

        let ten_days_s = 864_000.0_f64;
        for eff in [EffectId::Rainbow, EffectId::Comet, EffectId::Studio] {
            render_effect_into(
                eff,
                &params,
                &stack,
                &geom,
                ten_days_s,
                100,
                true,
                &sensors,
                &inputs,
                &mut scratch,
                &mut f1,
            );
            render_effect_into(
                eff,
                &params,
                &stack,
                &geom,
                ten_days_s + 0.033,
                100,
                true,
                &sensors,
                &inputs,
                &mut scratch,
                &mut f2,
            );
            assert_ne!(
                f1, f2,
                "{eff:?} should still advance smoothly across a 33ms frame at 10 days uptime"
            );
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_effects_match_scalar_within_one_lsb() {
        if !has_avx2_fma() {
            return;
        }
        let geoms: Vec<ZoneGeometry> = sample_case_zones()
            .iter()
            .map(ZoneGeometry::from_layout)
            .collect();
        let screen = ScreenFrame::from_grid(
            4,
            3,
            (0..12)
                .map(|i| {
                    let f = i as f32 / 11.0;
                    [f, 1.0 - f * 0.7, (f * 2.0).fract()]
                })
                .collect(),
        );
        let audio = synthetic_test_beat(0.18);
        let inputs = InputContext::new(Some(screen), Some(audio));
        let hot_sensors = SensorSnapshot {
            cpu_temp: Some(85.0),
            gpu_temp: Some(74.0),
            ..SensorSnapshot::default()
        };
        let cool_sensors = SensorSnapshot {
            cpu_temp: Some(48.0),
            gpu_temp: Some(61.0),
            ..SensorSnapshot::default()
        };

        let mut s_scratch = EffectScratch::new();
        let mut v_scratch = EffectScratch::new();
        let mut s_out = Vec::new();
        let mut v_out = Vec::new();

        let param_variants = [
            SceneParams {
                colors: vec![[255, 47, 180], [47, 91, 255]],
                angle: 27,
                reverse: false,
                mirror: false,
                saturation: 85,
                ..SceneParams::default()
            },
            SceneParams {
                colors: HARMONIES[0].colors.to_vec(),
                angle: 135,
                reverse: true,
                mirror: true,
                saturation: 60,
                ..SceneParams::default()
            },
            SceneParams {
                colors: vec![[255, 0, 80], [255, 180, 0], [0, 220, 180], [40, 80, 255]],
                angle: 310,
                ..SceneParams::default()
            },
        ];

        let vectorized_effects = [
            EffectId::Rainbow,
            EffectId::Gradient,
            EffectId::Comet,
            EffectId::Aurora,
            EffectId::FireflySwarm,
            EffectId::MeteorShower,
            EffectId::Heatmap,
            EffectId::Screen,
            EffectId::Spectrum,
        ];

        for (pi, params) in param_variants.iter().enumerate() {
            let sensors = if pi % 2 == 0 { &cool_sensors } else { &hot_sensors };
            for &eff in &vectorized_effects {
                for g in &geoms {
                    for &t in &[0.35_f64, 14.82_f64, 864_000.42_f64] {
                        s_out.resize(g.len(), [0, 0, 0]);
                        v_out.resize(g.len(), [0, 0, 0]);
                        render_effect_into_scalar(
                            eff, params, &LayerStack::default(), g, t, 88, sensors, &inputs,
                            &mut s_scratch, &mut s_out,
                        );
                        assert!(unsafe {
                            avx2_effects::render_effect_into_avx2(
                                eff, params, &LayerStack::default(), g, t, 88, sensors, &inputs,
                                &mut v_scratch, &mut v_out,
                            )
                        });
                        for (idx, (&s, &v)) in s_out.iter().zip(v_out.iter()).enumerate() {
                            for ch in 0..3 {
                                let diff = (s[ch] as i16 - v[ch] as i16).abs();
                                assert!(
                                    diff <= 1,
                                    "{eff:?} params#{pi} t={t} led#{idx} ch={ch}: scalar={s:?} avx2={v:?}"
                                );
                            }
                        }
                    }
                }
            }
        }

        // Test Studio across all default presets AND a full stack covering all 13 LayerKinds × 4 BlendModes
        let mut stacks: Vec<LayerStack> = default_studio_effects()
            .into_iter()
            .map(|e| e.stack)
            .collect();
        stacks.push(LayerStack::default());
        stacks.push(surprise_me_stack(99));
        let all_kinds_layers: Vec<Layer> = LayerKind::ALL
            .iter()
            .enumerate()
            .map(|(idx, &kind)| {
                let mut l = Layer::preset((idx + 1) as u64, kind);
                l.blend = BlendMode::ALL[idx % BlendMode::ALL.len()];
                l.opacity = if idx == 0 { 100 } else { 65 };
                l.angle = (idx as u16 * 37) % 360;
                l.reverse = idx % 2 == 1;
                l.react = if idx % 3 == 0 { 50 } else { 0 };
                l
            })
            .collect();
        stacks.push(LayerStack {
            name: "AllKinds".to_string(),
            master_speed: 100,
            layers: all_kinds_layers,
            next_id: 20,
        });

        for stack in &stacks {
            for g in &geoms {
                for &t in &[0.75_f64, 12.34_f64, 864_000.75_f64] {
                    s_out.resize(g.len(), [0, 0, 0]);
                    v_out.resize(g.len(), [0, 0, 0]);
                    render_effect_into_scalar(
                        EffectId::Studio, &SceneParams::default(), stack, g, t, 92, &cool_sensors,
                        &inputs, &mut s_scratch, &mut s_out,
                    );
                    assert!(unsafe {
                        avx2_effects::render_effect_into_avx2(
                            EffectId::Studio, &SceneParams::default(), stack, g, t, 92, &cool_sensors,
                            &inputs, &mut v_scratch, &mut v_out,
                        )
                    });
                    for (idx, (&s, &v)) in s_out.iter().zip(v_out.iter()).enumerate() {
                        for ch in 0..3 {
                            let diff = (s[ch] as i16 - v[ch] as i16).abs();
                            assert!(
                                diff <= 1,
                                "Studio '{}' t={t} led#{idx} ch={ch}: scalar={s:?} avx2={v:?}",
                                stack.name
                            );
                        }
                    }
                }
            }
        }
    }
}
