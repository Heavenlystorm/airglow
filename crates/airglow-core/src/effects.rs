//! Built-in lighting effects and pure-Rust Studio Layer Mode compositor.

use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::f64::consts::TAU as TAU64;

use crate::config::TempSource;
use crate::fans;
use crate::geometry::ZoneGeometry;
use crate::inputs::InputContext;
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

pub fn speed_hz(speed: u8, lo: f32, hi: f32) -> f32 {
    lo * (hi / lo).powf(speed as f32 / 100.0)
}

#[inline(always)]
fn rgb_f(c: [u8; 3]) -> [f32; 3] {
    const INV_255: f32 = 1.0 / 255.0;
    [c[0] as f32 * INV_255, c[1] as f32 * INV_255, c[2] as f32 * INV_255]
}

#[inline(always)]
fn to_u8_bright(c: [f32; 3], bright_255: f32) -> [u8; 3] {
    [
        (c[0].clamp(0.0, 1.0) * bright_255 + 0.5) as u8,
        (c[1].clamp(0.0, 1.0) * bright_255 + 0.5) as u8,
        (c[2].clamp(0.0, 1.0) * bright_255 + 0.5) as u8,
    ]
}

#[inline(always)]
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let f = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

#[inline(always)]
fn scale3(a: [f32; 3], k: f32) -> [f32; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

/// Fast branchless floor to `i32` for bounded values `|x| < 2e9` (avoids `floorf` libcalls).
#[inline(always)]
pub(crate) fn fast_floor_i32(x: f32) -> i32 {
    let i = x as i32;
    i.saturating_sub((x < i as f32) as i32)
}

/// Fast Euclidean fractional part in `[0.0, 1.0)` for bounded values `|x| < 2e9`.
#[inline(always)]
pub(crate) fn fract01(x: f32) -> f32 {
    let f = x - fast_floor_i32(x) as f32;
    if f >= 1.0 { 0.0 } else { f }
}

/// High-accuracy (~5e-8 max error) branchless inline minimax sine avoiding `sinf` libcalls.
#[inline(always)]
pub(crate) fn fast_sin(x: f32) -> f32 {
    const INV_TAU: f32 = 1.0 / std::f32::consts::TAU;
    let turns = x * INV_TAU;
    let k = (turns + (0.5_f32).copysign(turns)) as i32 as f32;
    let u = turns - k;
    let au = u.abs();
    let v = au.min(0.5 - au).copysign(u);
    let z = v * std::f32::consts::TAU;
    let z2 = z * z;
    z * (1.0
        + z2 * (-0.166_666_55
            + z2 * (0.008_333_026 + z2 * (-0.000_198_074_18 + z2 * 0.000_002_601_887))))
}

/// High-accuracy (~5e-8 max error) inline minimax cosine avoiding `cosf` libcalls.
#[inline(always)]
pub(crate) fn fast_cos(x: f32) -> f32 {
    fast_sin(x + std::f32::consts::FRAC_PI_2)
}

/// Fast branchless inline exponential (`< 5e-5` max relative error, avoids MSVC `expf` libcalls).
#[inline(always)]
pub(crate) fn fast_exp(x: f32) -> f32 {
    if x <= -87.0 {
        return 0.0;
    }
    let xc = x.min(88.0);
    let t = xc * std::f32::consts::LOG2_E;
    let ni = (t + (0.5_f32).copysign(t)) as i32;
    let f = (t - ni as f32) * std::f32::consts::LN_2;
    let p = 1.0 + f * (1.0 + f * (0.5 + f * (0.166_666_67 + f * 0.041_666_668)));
    let scale = f32::from_bits(((ni + 127) as u32) << 23);
    p * scale
}

/// Fast polynomial approximation of `x^p` on `[0, 1]` using `s = sqrt(x)` (`< 0.03 LSB` error).
#[inline(always)]
pub(crate) fn fast_pow_01(x: f32, c: [f32; 4]) -> f32 {
    let xc = x.clamp(0.0, 1.0);
    let s = xc.sqrt();
    (xc * (c[0] + s * (c[1] + s * (c[2] + s * c[3])))).clamp(0.0, 1.0)
}

pub(crate) const POW_COEF_16: [f32; 4] = [-0.026_200_0, 0.785_981_1, 0.308_770_6, -0.068_614_0];
pub(crate) const POW_COEF_18: [f32; 4] = [-0.025_462_3, 0.339_489_2, 0.800_204_5, -0.114_312_1];
pub(crate) const POW_COEF_21: [f32; 4] = [0.011_228_9, -0.102_928_7, 0.970_446, 0.121_302_7];
pub(crate) const POW_COEF_28: [f32; 4] = [-0.084_588_0, 0.585_594_3, -1.495_319_6, 1.993_709_6];

pub(crate) mod simd {
    use super::*;

    #[inline(always)]
    pub(crate) fn has_avx2_fma() -> bool {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        {
            static DETECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            *DETECTED.get_or_init(|| {
                std::arch::is_x86_feature_detected!("avx2")
                    && std::arch::is_x86_feature_detected!("fma")
            })
        }
        #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
        {
            false
        }
    }

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    #[allow(clippy::too_many_arguments)]
    mod avx2 {
        use super::*;
        #[cfg(target_arch = "x86")]
        use std::arch::x86::*;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::*;

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn load_xy8(ptr: *const [f32; 2]) -> (__m256, __m256) {
            unsafe {
                let fp = ptr as *const f32;
                let a = _mm256_loadu_ps(fp); // [x0,y0,x1,y1 | x2,y2,x3,y3]
                let b = _mm256_loadu_ps(fp.add(8)); // [x4,y4,x5,y5 | x6,y6,x7,y7]
                let lo = _mm256_permute2f128_ps(a, b, 0x20); // [x0,y0,x1,y1 | x4,y4,x5,y5]
                let hi = _mm256_permute2f128_ps(a, b, 0x31); // [x2,y2,x3,y3 | x6,y6,x7,y7]
                let xs = _mm256_shuffle_ps(lo, hi, 0b10_00_10_00); // [x0,x1,x2,x3 | x4,x5,x6,x7]
                let ys = _mm256_shuffle_ps(lo, hi, 0b11_01_11_01); // [y0,y1,y2,y3 | y4,y5,y6,y7]
                (xs, ys)
            }
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fast_sin_avx2(x: __m256) -> __m256 {
            let inv_tau = _mm256_set1_ps(1.0 / std::f32::consts::TAU);
            let tau = _mm256_set1_ps(std::f32::consts::TAU);
            let half = _mm256_set1_ps(0.5);
            let sign_mask = _mm256_set1_ps(-0.0);

            let turns = _mm256_mul_ps(x, inv_tau);
            let k = _mm256_round_ps(turns, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let u = _mm256_sub_ps(turns, k);
            let sign = _mm256_and_ps(u, sign_mask);
            let au = _mm256_andnot_ps(sign_mask, u);
            let v = _mm256_min_ps(au, _mm256_sub_ps(half, au));
            let z = _mm256_mul_ps(v, tau);
            let z2 = _mm256_mul_ps(z, z);

            let mut p = _mm256_set1_ps(0.000_002_601_887);
            p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(-0.000_198_074_18));
            p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(0.008_333_026));
            p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(-0.166_666_55));
            p = _mm256_fmadd_ps(p, z2, _mm256_set1_ps(1.0));
            _mm256_or_ps(_mm256_mul_ps(z, p), sign)
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fast_cos_avx2(x: __m256) -> __m256 {
            unsafe { fast_sin_avx2(_mm256_add_ps(x, _mm256_set1_ps(std::f32::consts::FRAC_PI_2))) }
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fast_exp_avx2(x: __m256) -> __m256 {
            let xc = _mm256_max_ps(_mm256_set1_ps(-87.0), _mm256_min_ps(_mm256_set1_ps(88.0), x));
            let t = _mm256_mul_ps(xc, _mm256_set1_ps(std::f32::consts::LOG2_E));
            let n = _mm256_round_ps(t, _MM_FROUND_TO_NEAREST_INT | _MM_FROUND_NO_EXC);
            let f = _mm256_mul_ps(_mm256_sub_ps(t, n), _mm256_set1_ps(std::f32::consts::LN_2));
            let mut p = _mm256_set1_ps(0.041_666_668);
            p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(0.166_666_67));
            p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(0.5));
            p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(1.0));
            p = _mm256_fmadd_ps(p, f, _mm256_set1_ps(1.0));
            let ni = _mm256_cvtps_epi32(n);
            let scale = _mm256_castsi256_ps(_mm256_slli_epi32(
                _mm256_add_epi32(ni, _mm256_set1_epi32(127)),
                23,
            ));
            _mm256_mul_ps(p, scale)
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fast_pow_01_avx2(x: __m256, c: [f32; 4]) -> __m256 {
            let zero = _mm256_setzero_ps();
            let one = _mm256_set1_ps(1.0);
            let xc = _mm256_max_ps(zero, _mm256_min_ps(one, x));
            let s = _mm256_sqrt_ps(xc);
            let mut p = _mm256_set1_ps(c[3]);
            p = _mm256_fmadd_ps(p, s, _mm256_set1_ps(c[2]));
            p = _mm256_fmadd_ps(p, s, _mm256_set1_ps(c[1]));
            p = _mm256_fmadd_ps(p, s, _mm256_set1_ps(c[0]));
            _mm256_max_ps(zero, _mm256_min_ps(one, _mm256_mul_ps(xc, p)))
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        unsafe fn hash2_corner(
            ix_c1: __m256i,
            ix_c3: __m256i,
            iy_c2: __m256i,
            c3: __m256i,
            mask24: __m256i,
            inv_24: __m256,
        ) -> __m256 {
            let n = _mm256_xor_si256(_mm256_add_epi32(ix_c1, iy_c2), ix_c3);
            let m = _mm256_mullo_epi32(_mm256_xor_si256(n, _mm256_srai_epi32(n, 13)), c3);
            let u = _mm256_and_si256(_mm256_xor_si256(m, _mm256_srai_epi32(m, 16)), mask24);
            _mm256_mul_ps(_mm256_cvtepi32_ps(u), inv_24)
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn noise2_avx2(x: __m256, y: __m256) -> __m256 {
            unsafe {
                let flx = _mm256_floor_ps(x);
                let fly = _mm256_floor_ps(y);
                let ix = _mm256_cvtps_epi32(flx);
                let iy = _mm256_cvtps_epi32(fly);
                let fx = _mm256_sub_ps(x, flx);
                let fy = _mm256_sub_ps(y, fly);
                let three = _mm256_set1_ps(3.0);
                let neg_two = _mm256_set1_ps(-2.0);
                let ux = _mm256_mul_ps(_mm256_mul_ps(fx, fx), _mm256_fmadd_ps(neg_two, fx, three));
                let uy = _mm256_mul_ps(_mm256_mul_ps(fy, fy), _mm256_fmadd_ps(neg_two, fy, three));

                let c1 = _mm256_set1_epi32(374_761_393);
                let c2 = _mm256_set1_epi32(668_265_263);
                let c3 = _mm256_set1_epi32(1_274_126_177);
                let mask24 = _mm256_set1_epi32(0x00FF_FFFF);
                let inv_24 = _mm256_set1_ps(1.0 / 16_777_215.0);

                let ix0_c1 = _mm256_mullo_epi32(ix, c1);
                let ix0_c3 = _mm256_mullo_epi32(ix, c3);
                let ix1_c1 = _mm256_add_epi32(ix0_c1, c1);
                let ix1_c3 = _mm256_add_epi32(ix0_c3, c3);
                let iy0_c2 = _mm256_mullo_epi32(iy, c2);
                let iy1_c2 = _mm256_add_epi32(iy0_c2, c2);

                let a = hash2_corner(ix0_c1, ix0_c3, iy0_c2, c3, mask24, inv_24);
                let b = hash2_corner(ix1_c1, ix1_c3, iy0_c2, c3, mask24, inv_24);
                let c = hash2_corner(ix0_c1, ix0_c3, iy1_c2, c3, mask24, inv_24);
                let d = hash2_corner(ix1_c1, ix1_c3, iy1_c2, c3, mask24, inv_24);

                let ab = _mm256_fmadd_ps(_mm256_sub_ps(b, a), ux, a);
                let cd = _mm256_fmadd_ps(_mm256_sub_ps(d, c), ux, c);
                _mm256_fmadd_ps(_mm256_sub_ps(cd, ab), uy, ab)
            }
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fbm2_avx2(x: __m256, y: __m256) -> __m256 {
            unsafe {
                let n1 = noise2_avx2(x, y);
                let s2 = _mm256_set1_ps(2.03);
                let n2 = noise2_avx2(
                    _mm256_fmadd_ps(x, s2, _mm256_set1_ps(17.3)),
                    _mm256_fmadd_ps(y, s2, _mm256_set1_ps(-9.1)),
                );
                let s3 = _mm256_set1_ps(4.07);
                let n3 = noise2_avx2(
                    _mm256_fmadd_ps(x, s3, _mm256_set1_ps(-5.4)),
                    _mm256_fmadd_ps(y, s3, _mm256_set1_ps(23.8)),
                );
                let acc = _mm256_fmadd_ps(
                    n3,
                    _mm256_set1_ps(0.14),
                    _mm256_fmadd_ps(n2, _mm256_set1_ps(0.30), _mm256_mul_ps(n1, _mm256_set1_ps(0.56))),
                );
                _mm256_max_ps(_mm256_setzero_ps(), _mm256_min_ps(_mm256_set1_ps(1.0), acc))
            }
        }

        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fbm2_batch_avx2(xs: &[f32], ys: &[f32], out: &mut [f32]) {
            let n = xs.len().min(ys.len()).min(out.len());
            let mut i = 0usize;
            while i + 8 <= n {
                unsafe {
                    let vx = _mm256_loadu_ps(xs.as_ptr().add(i));
                    let vy = _mm256_loadu_ps(ys.as_ptr().add(i));
                    let vr = fbm2_avx2(vx, vy);
                    _mm256_storeu_ps(out.as_mut_ptr().add(i), vr);
                }
                i += 8;
            }
            if i < n {
                let mut tx = [0.0f32; 8];
                let mut ty = [0.0f32; 8];
                let rem = n - i;
                tx[..rem].copy_from_slice(&xs[i..n]);
                ty[..rem].copy_from_slice(&ys[i..n]);
                let mut tr = [0.0f32; 8];
                unsafe {
                    let vr = fbm2_avx2(_mm256_loadu_ps(tx.as_ptr()), _mm256_loadu_ps(ty.as_ptr()));
                    _mm256_storeu_ps(tr.as_mut_ptr(), vr);
                }
                out[i..n].copy_from_slice(&tr[..rem]);
            }
        }

        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn fbm2_batch_affine_avx2(
            px: &[f32],
            py: &[f32],
            sxx: f32,
            sxy: f32,
            ox: f32,
            sy: f32,
            oy: f32,
            out: &mut [f32],
        ) {
            let n = px.len().min(py.len()).min(out.len());
            let vsxx = _mm256_set1_ps(sxx);
            let vsxy = _mm256_set1_ps(sxy);
            let vox = _mm256_set1_ps(ox);
            let vsy = _mm256_set1_ps(sy);
            let voy = _mm256_set1_ps(oy);
            let mut i = 0usize;
            while i + 8 <= n {
                unsafe {
                    let x0 = _mm256_loadu_ps(px.as_ptr().add(i));
                    let y0 = _mm256_loadu_ps(py.as_ptr().add(i));
                    let vx = _mm256_fmadd_ps(y0, vsxy, _mm256_fmadd_ps(x0, vsxx, vox));
                    let vy = _mm256_fmadd_ps(y0, vsy, voy);
                    let vr = fbm2_avx2(vx, vy);
                    _mm256_storeu_ps(out.as_mut_ptr().add(i), vr);
                }
                i += 8;
            }
            if i < n {
                let mut tx = [0.0f32; 8];
                let mut ty = [0.0f32; 8];
                let rem = n - i;
                tx[..rem].copy_from_slice(&px[i..n]);
                ty[..rem].copy_from_slice(&py[i..n]);
                let mut tr = [0.0f32; 8];
                unsafe {
                    let x0 = _mm256_loadu_ps(tx.as_ptr());
                    let y0 = _mm256_loadu_ps(ty.as_ptr());
                    let vx = _mm256_fmadd_ps(y0, vsxy, _mm256_fmadd_ps(x0, vsxx, vox));
                    let vy = _mm256_fmadd_ps(y0, vsy, voy);
                    _mm256_storeu_ps(tr.as_mut_ptr(), fbm2_avx2(vx, vy));
                }
                out[i..n].copy_from_slice(&tr[..rem]);
            }
        }

        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn abyssal_act1_batch_avx2(
            px: &[f32],
            py: &[f32],
            ca1: f32,
            ca2: f32,
            ca3: f32,
            ca4: f32,
            ca_beam: f32,
            w0: f32,
            acc_r: &mut [f32],
            acc_g: &mut [f32],
            acc_b: &mut [f32],
        ) {
            let n = px.len().min(py.len()).min(acc_r.len());
            let zero = _mm256_setzero_ps();
            let one = _mm256_set1_ps(1.0);
            let half = _mm256_set1_ps(0.5);
            let vw0 = _mm256_set1_ps(w0);
            let vca1 = _mm256_set1_ps(ca1);
            let vca2 = _mm256_set1_ps(ca2);
            let vca3 = _mm256_set1_ps(ca3);
            let vca4 = _mm256_set1_ps(ca4);
            let vcabeam = _mm256_set1_ps(ca_beam);
            let mut i = 0usize;
            while i < n {
                let rem = (n - i).min(8);
                let (vx, vy) = if rem == 8 {
                    unsafe {
                        (
                            _mm256_loadu_ps(px.as_ptr().add(i)),
                            _mm256_loadu_ps(py.as_ptr().add(i)),
                        )
                    }
                } else {
                    let mut tx = [0.0f32; 8];
                    let mut ty = [0.0f32; 8];
                    tx[..rem].copy_from_slice(&px[i..i + rem]);
                    ty[..rem].copy_from_slice(&py[i..i + rem]);
                    unsafe { (_mm256_loadu_ps(tx.as_ptr()), _mm256_loadu_ps(ty.as_ptr())) }
                };
                unsafe {
                    let depth = _mm256_max_ps(zero, _mm256_min_ps(one, vy));
                    let wr = _mm256_fmadd_ps(depth, _mm256_set1_ps(-0.04), _mm256_set1_ps(0.06));
                    let wg = _mm256_fmadd_ps(depth, _mm256_set1_ps(-0.38), _mm256_set1_ps(0.52));
                    let wb = _mm256_fmadd_ps(depth, _mm256_set1_ps(-0.34), _mm256_set1_ps(0.68));

                    let c1 = fast_sin_avx2(_mm256_fmadd_ps(
                        vy,
                        _mm256_set1_ps(6.0),
                        _mm256_fmadd_ps(vx, _mm256_set1_ps(11.0), vca1),
                    ));
                    let c2 = fast_cos_avx2(_mm256_sub_ps(
                        _mm256_fmadd_ps(vx, _mm256_set1_ps(8.5), _mm256_mul_ps(vy, _mm256_set1_ps(-9.5))),
                        vca2,
                    ));
                    let c3 = fast_sin_avx2(_mm256_fmadd_ps(
                        vy,
                        _mm256_set1_ps(12.5),
                        _mm256_fmadd_ps(vx, _mm256_set1_ps(6.0), vca3),
                    ));
                    let c4 = fast_cos_avx2(_mm256_fmadd_ps(
                        vx,
                        _mm256_set1_ps(13.0),
                        _mm256_fmadd_ps(vy, _mm256_set1_ps(-4.5), vca4),
                    ));
                    let csum = _mm256_add_ps(_mm256_add_ps(c1, c2), _mm256_add_ps(c3, c4));
                    let caustic = fast_pow_01_avx2(
                        _mm256_fmadd_ps(csum, _mm256_set1_ps(0.125), half),
                        POW_COEF_28,
                    );
                    let surface_k = _mm256_max_ps(
                        _mm256_set1_ps(0.18),
                        _mm256_min_ps(one, _mm256_fmadd_ps(depth, _mm256_set1_ps(-0.72), one)),
                    );
                    let ck = _mm256_mul_ps(_mm256_mul_ps(caustic, surface_k), _mm256_set1_ps(0.95));

                    let beam_x = _mm256_fmadd_ps(vy, _mm256_set1_ps(-0.28), vx);
                    let bs = _mm256_fmadd_ps(
                        fast_sin_avx2(_mm256_fmadd_ps(beam_x, _mm256_set1_ps(9.0), vcabeam)),
                        half,
                        half,
                    );
                    let bs2 = _mm256_mul_ps(bs, bs);
                    let bk = _mm256_mul_ps(
                        _mm256_mul_ps(bs2, bs2),
                        _mm256_mul_ps(
                            _mm256_fmadd_ps(depth, _mm256_set1_ps(-0.65), one),
                            _mm256_set1_ps(0.48),
                        ),
                    );

                    let ar = _mm256_fmadd_ps(
                        bk,
                        one,
                        _mm256_fmadd_ps(ck, _mm256_set1_ps(0.36), wr),
                    );
                    let ag = _mm256_fmadd_ps(
                        bk,
                        _mm256_set1_ps(0.94),
                        _mm256_fmadd_ps(ck, _mm256_set1_ps(0.98), wg),
                    );
                    let ab = _mm256_fmadd_ps(
                        bk,
                        _mm256_set1_ps(0.72),
                        _mm256_fmadd_ps(ck, _mm256_set1_ps(0.94), wb),
                    );

                    if rem == 8 {
                        let rr = _mm256_fmadd_ps(ar, vw0, _mm256_loadu_ps(acc_r.as_ptr().add(i)));
                        let rg = _mm256_fmadd_ps(ag, vw0, _mm256_loadu_ps(acc_g.as_ptr().add(i)));
                        let rb = _mm256_fmadd_ps(ab, vw0, _mm256_loadu_ps(acc_b.as_ptr().add(i)));
                        _mm256_storeu_ps(acc_r.as_mut_ptr().add(i), rr);
                        _mm256_storeu_ps(acc_g.as_mut_ptr().add(i), rg);
                        _mm256_storeu_ps(acc_b.as_mut_ptr().add(i), rb);
                    } else {
                        let mut tr = [0.0f32; 8];
                        let mut tg = [0.0f32; 8];
                        let mut tb = [0.0f32; 8];
                        _mm256_storeu_ps(tr.as_mut_ptr(), _mm256_mul_ps(ar, vw0));
                        _mm256_storeu_ps(tg.as_mut_ptr(), _mm256_mul_ps(ag, vw0));
                        _mm256_storeu_ps(tb.as_mut_ptr(), _mm256_mul_ps(ab, vw0));
                        for k in 0..rem {
                            acc_r[i + k] += tr[k];
                            acc_g[i + k] += tg[k];
                            acc_b[i + k] += tb[k];
                        }
                    }
                }
                i += rem;
            }
        }

        #[inline]
        #[target_feature(enable = "avx2,fma")]
        unsafe fn cvt_clamped_u8_avx2(v: __m256, zero: __m256, max255: __m256) -> __m256i {
            _mm256_cvttps_epi32(_mm256_min_ps(_mm256_max_ps(v, zero), max255))
        }

        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn finalize_journey_chunk_avx2(
            r: &[f32],
            g: &[f32],
            b: &[f32],
            hue_active: bool,
            m00: f32,
            m01: f32,
            m02: f32,
            bright_255: f32,
            out: &mut Vec<[u8; 3]>,
        ) {
            let n = r.len().min(g.len()).min(b.len());
            let zero = _mm256_setzero_ps();
            let one = _mm256_set1_ps(1.0);
            let max255 = _mm256_set1_ps(255.0);
            let knee = _mm256_set1_ps(0.85);
            let head = _mm256_set1_ps(0.15);
            let bleed_k = _mm256_set1_ps(0.24);
            let bleed_cap = _mm256_set1_ps(0.45);
            let neg_26 = _mm256_set1_ps(-2.6);
            let vb = _mm256_set1_ps(bright_255);
            let half = _mm256_set1_ps(0.5);
            let vm00 = _mm256_set1_ps(m00);
            let vm01 = _mm256_set1_ps(m01);
            let vm02 = _mm256_set1_ps(m02);

            let mut i = 0usize;
            while i < n {
                let rem = (n - i).min(8);
                let (mut vr, mut vg, mut vb0) = if rem == 8 {
                    unsafe {
                        (
                            _mm256_loadu_ps(r.as_ptr().add(i)),
                            _mm256_loadu_ps(g.as_ptr().add(i)),
                            _mm256_loadu_ps(b.as_ptr().add(i)),
                        )
                    }
                } else {
                    let mut tr = [0.0f32; 8];
                    let mut tg = [0.0f32; 8];
                    let mut tb = [0.0f32; 8];
                    tr[..rem].copy_from_slice(&r[i..i + rem]);
                    tg[..rem].copy_from_slice(&g[i..i + rem]);
                    tb[..rem].copy_from_slice(&b[i..i + rem]);
                    unsafe {
                        (
                            _mm256_loadu_ps(tr.as_ptr()),
                            _mm256_loadu_ps(tg.as_ptr()),
                            _mm256_loadu_ps(tb.as_ptr()),
                        )
                    }
                };

                vr = _mm256_max_ps(vr, zero);
                vg = _mm256_max_ps(vg, zero);
                vb0 = _mm256_max_ps(vb0, zero);

                let peak = _mm256_max_ps(_mm256_max_ps(vr, vg), vb0);
                let over_mask = _mm256_cmp_ps(peak, knee, _CMP_GT_OQ);
                if _mm256_movemask_ps(over_mask) != 0 {
                    let excess = _mm256_max_ps(_mm256_sub_ps(peak, knee), zero);
                    let bleed = _mm256_min_ps(_mm256_mul_ps(excess, bleed_k), bleed_cap);
                    let comp = |v: __m256| -> __m256 {
                        let boosted = _mm256_add_ps(v, bleed);
                        let over = _mm256_max_ps(_mm256_sub_ps(boosted, knee), zero);
                        let e = unsafe { fast_exp_avx2(_mm256_mul_ps(over, neg_26)) };
                        let rolled = _mm256_fmadd_ps(_mm256_sub_ps(one, e), head, knee);
                        let m = _mm256_cmp_ps(boosted, knee, _CMP_GT_OQ);
                        _mm256_min_ps(one, _mm256_blendv_ps(boosted, rolled, m))
                    };
                    vr = _mm256_blendv_ps(vr, comp(vr), over_mask);
                    vg = _mm256_blendv_ps(vg, comp(vg), over_mask);
                    vb0 = _mm256_blendv_ps(vb0, comp(vb0), over_mask);
                }

                if hue_active {
                    let nr = _mm256_fmadd_ps(
                        vr,
                        vm00,
                        _mm256_fmadd_ps(vg, vm01, _mm256_mul_ps(vb0, vm02)),
                    );
                    let ng = _mm256_fmadd_ps(
                        vr,
                        vm02,
                        _mm256_fmadd_ps(vg, vm00, _mm256_mul_ps(vb0, vm01)),
                    );
                    let nb = _mm256_fmadd_ps(
                        vr,
                        vm01,
                        _mm256_fmadd_ps(vg, vm02, _mm256_mul_ps(vb0, vm00)),
                    );
                    vr = _mm256_max_ps(zero, _mm256_min_ps(one, nr));
                    vg = _mm256_max_ps(zero, _mm256_min_ps(one, ng));
                    vb0 = _mm256_max_ps(zero, _mm256_min_ps(one, nb));
                }

                let ir = unsafe { cvt_clamped_u8_avx2(_mm256_fmadd_ps(vr, vb, half), zero, max255) };
                let ig = unsafe { cvt_clamped_u8_avx2(_mm256_fmadd_ps(vg, vb, half), zero, max255) };
                let ib = unsafe { cvt_clamped_u8_avx2(_mm256_fmadd_ps(vb0, vb, half), zero, max255) };

                let mut sr = [0i32; 8];
                let mut sg = [0i32; 8];
                let mut sb = [0i32; 8];
                unsafe {
                    _mm256_storeu_si256(sr.as_mut_ptr() as *mut __m256i, ir);
                    _mm256_storeu_si256(sg.as_mut_ptr() as *mut __m256i, ig);
                    _mm256_storeu_si256(sb.as_mut_ptr() as *mut __m256i, ib);
                }
                for k in 0..rem {
                    out.push([sr[k] as u8, sg[k] as u8, sb[k] as u8]);
                }
                i += rem;
            }
        }

        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn render_aurora_avx2(
            positions: &[[f32; 2]],
            proj: AngleNormProj,
            c0: [f32; 3],
            c1: [f32; 3],
            sky: [f32; 3],
            sp_11: f32,
            sp_06: f32,
            sp_085: f32,
            sp_05: f32,
            sp_04: f32,
            t: f64,
            bright_255: f32,
            stars: &[f32; STAR_HASH_CACHE_LEN],
            out: &mut Vec<[u8; 3]>,
        ) {
            const INV_TAU64: f64 = 1.0 / TAU64;
            let n = positions.len();
            let zero = _mm256_setzero_ps();
            let one = _mm256_set1_ps(1.0);
            let max255 = _mm256_set1_ps(255.0);
            let half = _mm256_set1_ps(0.5);
            let sign_mask = _mm256_set1_ps(-0.0);

            let vcx = _mm256_set1_ps(proj.cx);
            let vcy = _mm256_set1_ps(proj.cy);
            let vbias = _mm256_set1_ps(proj.bias);
            let vsp11 = _mm256_set1_ps(sp_11);
            let vsp06 = _mm256_set1_ps(sp_06);
            let vsp085 = _mm256_set1_ps(sp_085);
            let vsp05 = _mm256_set1_ps(sp_05);
            let vsp04 = _mm256_set1_ps(sp_04);

            let vc0r = _mm256_set1_ps(c0[0]);
            let vc0g = _mm256_set1_ps(c0[1]);
            let vc0b = _mm256_set1_ps(c0[2]);
            let vc1r = _mm256_set1_ps(c1[0]);
            let vc1g = _mm256_set1_ps(c1[1]);
            let vc1b = _mm256_set1_ps(c1[2]);
            let vskyr = _mm256_set1_ps(sky[0]);
            let vskyg = _mm256_set1_ps(sky[1]);
            let vskyb = _mm256_set1_ps(sky[2]);
            let vbright = _mm256_set1_ps(bright_255);

            let mut i = 0usize;
            while i < n {
                let rem = (n - i).min(8);
                let (px, py) = if rem == 8 {
                    unsafe { load_xy8(positions.as_ptr().add(i)) }
                } else {
                    let mut tmp = [[0.0f32; 2]; 8];
                    tmp[..rem].copy_from_slice(&positions[i..i + rem]);
                    unsafe { load_xy8(tmp.as_ptr()) }
                };

                unsafe {
                    let u = _mm256_max_ps(
                        zero,
                        _mm256_min_ps(one, _mm256_fmadd_ps(py, vcy, _mm256_fmadd_ps(px, vcx, vbias))),
                    );
                    let inner1 = fast_sin_avx2(_mm256_sub_ps(_mm256_mul_ps(py, _mm256_set1_ps(3.1)), vsp06));
                    let arg1 = _mm256_fmadd_ps(
                        inner1,
                        _mm256_set1_ps(1.4),
                        _mm256_fmadd_ps(u, _mm256_set1_ps(4.2), vsp11),
                    );
                    let w1 = _mm256_fmadd_ps(fast_sin_avx2(arg1), half, half);

                    let inner2 = fast_cos_avx2(_mm256_fmadd_ps(
                        py,
                        _mm256_set1_ps(4.0),
                        _mm256_fmadd_ps(px, _mm256_set1_ps(2.7), vsp05),
                    ));
                    let arg2 = _mm256_fmadd_ps(
                        inner2,
                        _mm256_set1_ps(1.2),
                        _mm256_sub_ps(_mm256_mul_ps(u, _mm256_set1_ps(6.5)), vsp085),
                    );
                    let w2 = _mm256_fmadd_ps(fast_sin_avx2(arg2), half, half);

                    let ridge = _mm256_fmadd_ps(
                        fast_sin_avx2(_mm256_fmadd_ps(u, _mm256_set1_ps(3.0), vsp04)),
                        _mm256_set1_ps(0.24),
                        _mm256_set1_ps(0.36),
                    );
                    let diff = _mm256_andnot_ps(sign_mask, _mm256_sub_ps(py, ridge));
                    let c_clamped = _mm256_max_ps(
                        zero,
                        _mm256_min_ps(one, _mm256_fmadd_ps(diff, _mm256_set1_ps(-1.35), one)),
                    );
                    let curtain = _mm256_fmadd_ps(c_clamped, _mm256_set1_ps(0.68), _mm256_set1_ps(0.32));

                    let a1 = _mm256_mul_ps(fast_pow_01_avx2(w1, POW_COEF_16), curtain);
                    let a2 = _mm256_mul_ps(fast_pow_01_avx2(w2, POW_COEF_18), _mm256_set1_ps(0.82));

                    let rr = _mm256_min_ps(one, _mm256_fmadd_ps(vc1r, a2, _mm256_fmadd_ps(vc0r, a1, vskyr)));
                    let rg = _mm256_min_ps(one, _mm256_fmadd_ps(vc1g, a2, _mm256_fmadd_ps(vc0g, a1, vskyg)));
                    let rb = _mm256_min_ps(one, _mm256_fmadd_ps(vc1b, a2, _mm256_fmadd_ps(vc0b, a1, vskyb)));

                    let mut sr = [0.0f32; 8];
                    let mut sg = [0.0f32; 8];
                    let mut sb = [0.0f32; 8];
                    _mm256_storeu_ps(sr.as_mut_ptr(), rr);
                    _mm256_storeu_ps(sg.as_mut_ptr(), rg);
                    _mm256_storeu_ps(sb.as_mut_ptr(), rb);

                    let mut any_star = false;
                    for k in 0..rem {
                        let idx = i + k;
                        let star_hash = if idx < STAR_HASH_CACHE_LEN {
                            stars[idx]
                        } else {
                            ((idx as f32 * 12.9898 + 78.233).sin() * 43758.547)
                                .fract()
                                .abs()
                        };
                        if star_hash > 0.78 {
                            any_star = true;
                            let turns = (t * (1.2 + star_hash as f64 * 2.4) + idx as f64) * INV_TAU64;
                            let tw_phase = ((turns - turns.floor()) as f32) * std::f32::consts::TAU;
                            let s2 = 0.5 + 0.5 * fast_sin(tw_phase);
                            let s4 = s2 * s2;
                            let twinkle = s4 * s4 * 0.65;
                            sr[k] = (sr[k] + twinkle).min(1.0);
                            sg[k] = (sg[k] + twinkle * 0.96).min(1.0);
                            sb[k] = (sb[k] + twinkle * 0.90).min(1.0);
                        }
                    }

                    let (ir, ig, ib) = if any_star {
                        (
                            cvt_clamped_u8_avx2(
                                _mm256_fmadd_ps(_mm256_loadu_ps(sr.as_ptr()), vbright, half),
                                zero,
                                max255,
                            ),
                            cvt_clamped_u8_avx2(
                                _mm256_fmadd_ps(_mm256_loadu_ps(sg.as_ptr()), vbright, half),
                                zero,
                                max255,
                            ),
                            cvt_clamped_u8_avx2(
                                _mm256_fmadd_ps(_mm256_loadu_ps(sb.as_ptr()), vbright, half),
                                zero,
                                max255,
                            ),
                        )
                    } else {
                        (
                            cvt_clamped_u8_avx2(_mm256_fmadd_ps(rr, vbright, half), zero, max255),
                            cvt_clamped_u8_avx2(_mm256_fmadd_ps(rg, vbright, half), zero, max255),
                            cvt_clamped_u8_avx2(_mm256_fmadd_ps(rb, vbright, half), zero, max255),
                        )
                    };
                    let mut ur = [0i32; 8];
                    let mut ug = [0i32; 8];
                    let mut ub = [0i32; 8];
                    _mm256_storeu_si256(ur.as_mut_ptr() as *mut __m256i, ir);
                    _mm256_storeu_si256(ug.as_mut_ptr() as *mut __m256i, ig);
                    _mm256_storeu_si256(ub.as_mut_ptr() as *mut __m256i, ib);
                    for k in 0..rem {
                        out.push([ur[k] as u8, ug[k] as u8, ub[k] as u8]);
                    }
                }
                i += rem;
            }
        }

        #[target_feature(enable = "avx2,fma")]
        pub(super) unsafe fn render_heatmap_avx2(
            positions: &[[f32; 2]],
            cpu_t: f32,
            d_temp: f32,
            lo: f32,
            hi: f32,
            inv_range: f32,
            wave_sp: f32,
            bright_255: f32,
            hot_scale: f32,
            can_hit_hot: bool,
            out: &mut Vec<[u8; 3]>,
        ) {
            let n = positions.len();
            let zero = _mm256_setzero_ps();
            let one = _mm256_set1_ps(1.0);
            let two = _mm256_set1_ps(2.0);
            let three = _mm256_set1_ps(3.0);
            let max255 = _mm256_set1_ps(255.0);
            let half = _mm256_set1_ps(0.5);
            let vcpu = _mm256_set1_ps(cpu_t);
            let vdtemp = _mm256_set1_ps(d_temp);
            let vlo = _mm256_set1_ps(lo);
            let vhi = _mm256_set1_ps(hi);
            let vinv = _mm256_set1_ps(inv_range);
            let vwsp = _mm256_set1_ps(wave_sp);
            let vb255 = _mm256_set1_ps(bright_255);
            let vhot = _mm256_set1_ps(hot_scale);

            // 4 stops: [0.36,0.88,0.78], [0.38,0.70,1.00], [1.00,0.75,0.46], [1.00,0.33,0.31]
            let s0r = _mm256_set1_ps(0.36);
            let s0g = _mm256_set1_ps(0.88);
            let s0b = _mm256_set1_ps(0.78);
            let s1r = _mm256_set1_ps(0.38);
            let s1g = _mm256_set1_ps(0.70);
            let s1b = _mm256_set1_ps(1.00);
            let s2r = _mm256_set1_ps(1.00);
            let s2g = _mm256_set1_ps(0.75);
            let s2b = _mm256_set1_ps(0.46);
            let d01r = _mm256_set1_ps(0.38 - 0.36);
            let d01g = _mm256_set1_ps(0.70 - 0.88);
            let d01b = _mm256_set1_ps(1.00 - 0.78);
            let d12r = _mm256_set1_ps(1.00 - 0.38);
            let d12g = _mm256_set1_ps(0.75 - 0.70);
            let d12b = _mm256_set1_ps(0.46 - 1.00);
            let d23r = _mm256_set1_ps(0.0);
            let d23g = _mm256_set1_ps(0.33 - 0.75);
            let d23b = _mm256_set1_ps(0.31 - 0.46);

            let mut i = 0usize;
            while i < n {
                let rem = (n - i).min(8);
                let (px, py) = if rem == 8 {
                    unsafe { load_xy8(positions.as_ptr().add(i)) }
                } else {
                    let mut tmp = [[0.0f32; 2]; 8];
                    tmp[..rem].copy_from_slice(&positions[i..i + rem]);
                    unsafe { load_xy8(tmp.as_ptr()) }
                };
                unsafe {
                    let arg = _mm256_fmadd_ps(
                        py,
                        _mm256_set1_ps(-2.4),
                        _mm256_fmadd_ps(px, _mm256_set1_ps(3.2), vwsp),
                    );
                    let w_gpu = _mm256_max_ps(
                        zero,
                        _mm256_min_ps(
                            one,
                            _mm256_fmadd_ps(
                                fast_sin_avx2(arg),
                                _mm256_set1_ps(0.07),
                                _mm256_fmadd_ps(py, _mm256_set1_ps(0.55), _mm256_mul_ps(px, _mm256_set1_ps(0.45))),
                            ),
                        ),
                    );
                    let local_t = _mm256_fmadd_ps(vdtemp, w_gpu, vcpu);
                    let frac = _mm256_max_ps(
                        zero,
                        _mm256_min_ps(one, _mm256_mul_ps(_mm256_sub_ps(local_t, vlo), vinv)),
                    );
                    let x = _mm256_mul_ps(frac, three);
                    let m_ge1 = _mm256_cmp_ps(x, one, _CMP_GE_OQ);
                    let m_ge2 = _mm256_cmp_ps(x, two, _CMP_GE_OQ);
                    let f0 = x;
                    let f1 = _mm256_sub_ps(x, one);
                    let f2 = _mm256_sub_ps(x, two);

                    let r0 = _mm256_fmadd_ps(d01r, f0, s0r);
                    let g0 = _mm256_fmadd_ps(d01g, f0, s0g);
                    let b0 = _mm256_fmadd_ps(d01b, f0, s0b);

                    let r1 = _mm256_fmadd_ps(d12r, f1, s1r);
                    let g1 = _mm256_fmadd_ps(d12g, f1, s1g);
                    let b1 = _mm256_fmadd_ps(d12b, f1, s1b);

                    let r2 = _mm256_fmadd_ps(d23r, f2, s2r);
                    let g2 = _mm256_fmadd_ps(d23g, f2, s2g);
                    let b2 = _mm256_fmadd_ps(d23b, f2, s2b);

                    let rr = _mm256_blendv_ps(_mm256_blendv_ps(r0, r1, m_ge1), r2, m_ge2);
                    let rg = _mm256_blendv_ps(_mm256_blendv_ps(g0, g1, m_ge1), g2, m_ge2);
                    let rb = _mm256_blendv_ps(_mm256_blendv_ps(b0, b1, m_ge1), b2, m_ge2);

                    let scale = if can_hit_hot {
                        _mm256_blendv_ps(vb255, vhot, _mm256_cmp_ps(local_t, vhi, _CMP_GE_OQ))
                    } else {
                        vb255
                    };

                    let ir = cvt_clamped_u8_avx2(_mm256_fmadd_ps(rr, scale, half), zero, max255);
                    let ig = cvt_clamped_u8_avx2(_mm256_fmadd_ps(rg, scale, half), zero, max255);
                    let ib = cvt_clamped_u8_avx2(_mm256_fmadd_ps(rb, scale, half), zero, max255);
                    let mut ur = [0i32; 8];
                    let mut ug = [0i32; 8];
                    let mut ub = [0i32; 8];
                    _mm256_storeu_si256(ur.as_mut_ptr() as *mut __m256i, ir);
                    _mm256_storeu_si256(ug.as_mut_ptr() as *mut __m256i, ig);
                    _mm256_storeu_si256(ub.as_mut_ptr() as *mut __m256i, ib);
                    for k in 0..rem {
                        out.push([ur[k] as u8, ug[k] as u8, ub[k] as u8]);
                    }
                }
                i += rem;
            }
        }
    }

    #[inline(always)]
    fn hash2_scalar(ix: i32, iy: i32) -> f32 {
        let n = (ix.wrapping_mul(374_761_393))
            .wrapping_add(iy.wrapping_mul(668_265_263))
            ^ (ix.wrapping_mul(1_274_126_177));
        let m = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
        let u = (m ^ (m >> 16)) as u32;
        (u & 0x00FF_FFFF) as f32 * (1.0 / 16_777_215.0)
    }

    #[inline(always)]
    fn noise2_scalar(x: f32, y: f32) -> f32 {
        let ix = fast_floor_i32(x);
        let iy = fast_floor_i32(y);
        let fx = x - ix as f32;
        let fy = y - iy as f32;
        let ux = fx * fx * (3.0 - 2.0 * fx);
        let uy = fy * fy * (3.0 - 2.0 * fy);
        let a = hash2_scalar(ix, iy);
        let b = hash2_scalar(ix + 1, iy);
        let c = hash2_scalar(ix, iy + 1);
        let d = hash2_scalar(ix + 1, iy + 1);
        let ab = a + (b - a) * ux;
        let cd = c + (d - c) * ux;
        ab + (cd - ab) * uy
    }

    #[inline(always)]
    fn fbm2_scalar(x: f32, y: f32) -> f32 {
        let n1 = noise2_scalar(x, y);
        let n2 = noise2_scalar(x * 2.03 + 17.3, y * 2.03 - 9.1);
        let n3 = noise2_scalar(x * 4.07 - 5.4, y * 4.07 + 23.8);
        (n1 * 0.56 + n2 * 0.30 + n3 * 0.14).clamp(0.0, 1.0)
    }

    #[inline]
    pub(crate) fn fbm2_batch(xs: &[f32], ys: &[f32], out: &mut [f32]) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if has_avx2_fma() {
            unsafe { avx2::fbm2_batch_avx2(xs, ys, out) };
            return;
        }
        for ((&x, &y), dst) in xs.iter().zip(ys.iter()).zip(out.iter_mut()) {
            *dst = fbm2_scalar(x, y);
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn fbm2_batch_affine(
        px: &[f32],
        py: &[f32],
        sxx: f32,
        sxy: f32,
        ox: f32,
        sy: f32,
        oy: f32,
        out: &mut [f32],
    ) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if has_avx2_fma() {
            unsafe { avx2::fbm2_batch_affine_avx2(px, py, sxx, sxy, ox, sy, oy, out) };
            return;
        }
        for ((&x, &y), dst) in px.iter().zip(py.iter()).zip(out.iter_mut()) {
            *dst = fbm2_scalar(x * sxx + y * sxy + ox, y * sy + oy);
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn abyssal_act1_batch(
        px: &[f32],
        py: &[f32],
        ca1: f32,
        ca2: f32,
        ca3: f32,
        ca4: f32,
        ca_beam: f32,
        w0: f32,
        acc_r: &mut [f32],
        acc_g: &mut [f32],
        acc_b: &mut [f32],
    ) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if has_avx2_fma() {
            unsafe {
                avx2::abyssal_act1_batch_avx2(
                    px, py, ca1, ca2, ca3, ca4, ca_beam, w0, acc_r, acc_g, acc_b,
                );
            }
            return;
        }
        for i in 0..px.len() {
            let x = px[i];
            let y = py[i];
            let depth = y.clamp(0.0, 1.0);
            let wr = 0.06 - 0.04 * depth;
            let wg = 0.52 - 0.38 * depth;
            let wb = 0.68 - 0.34 * depth;
            let c1 = fast_sin(x * 11.0 + y * 6.0 + ca1);
            let c2 = fast_cos(x * 8.5 - y * 9.5 - ca2);
            let c3 = fast_sin(x * 6.0 + y * 12.5 + ca3);
            let c4 = fast_cos(x * 13.0 - y * 4.5 + ca4);
            let caustic = fast_pow_01((c1 + c2 + c3 + c4) * 0.125 + 0.5, POW_COEF_28);
            let surface_k = (1.0 - depth * 0.72).clamp(0.18, 1.0);
            let ck = caustic * surface_k * 0.95;
            let beam_x = x - y * 0.28;
            let bs = 0.5 + 0.5 * fast_sin(beam_x * 9.0 + ca_beam);
            let bs2 = bs * bs;
            let bk = bs2 * bs2 * (1.0 - depth * 0.65) * 0.48;
            acc_r[i] += (wr + 0.36 * ck + bk) * w0;
            acc_g[i] += (wg + 0.98 * ck + 0.94 * bk) * w0;
            acc_b[i] += (wb + 0.94 * ck + 0.72 * bk) * w0;
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finalize_journey_chunk(
        r: &[f32],
        g: &[f32],
        b: &[f32],
        hue_active: bool,
        m00: f32,
        m01: f32,
        m02: f32,
        bright_255: f32,
        out: &mut Vec<[u8; 3]>,
    ) {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if has_avx2_fma() {
            unsafe {
                avx2::finalize_journey_chunk_avx2(
                    r, g, b, hue_active, m00, m01, m02, bright_255, out,
                );
            }
            return;
        }
        for i in 0..r.len() {
            let mut cr = r[i].max(0.0);
            let mut cg = g[i].max(0.0);
            let mut cb = b[i].max(0.0);
            let peak = cr.max(cg).max(cb);
            if peak > 0.85 {
                let bleed = ((peak - 0.85) * 0.24).min(0.45);
                let comp = |v: f32| {
                    let boosted = v + bleed;
                    if boosted <= 0.85 {
                        boosted
                    } else {
                        0.85 + 0.15 * (1.0 - fast_exp(-(boosted - 0.85) * 2.6))
                    }
                };
                cr = comp(cr).clamp(0.0, 1.0);
                cg = comp(cg).clamp(0.0, 1.0);
                cb = comp(cb).clamp(0.0, 1.0);
            }
            if hue_active {
                let nr = (cr * m00 + cg * m01 + cb * m02).clamp(0.0, 1.0);
                let ng = (cr * m02 + cg * m00 + cb * m01).clamp(0.0, 1.0);
                let nb = (cr * m01 + cg * m02 + cb * m00).clamp(0.0, 1.0);
                cr = nr;
                cg = ng;
                cb = nb;
            }
            out.push([
                (cr.clamp(0.0, 1.0) * bright_255 + 0.5).clamp(0.0, 255.0) as u8,
                (cg.clamp(0.0, 1.0) * bright_255 + 0.5).clamp(0.0, 255.0) as u8,
                (cb.clamp(0.0, 1.0) * bright_255 + 0.5).clamp(0.0, 255.0) as u8,
            ]);
        }
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_render_aurora_avx2(
        positions: &[[f32; 2]],
        proj: AngleNormProj,
        c0: [f32; 3],
        c1: [f32; 3],
        sky: [f32; 3],
        sp_11: f32,
        sp_06: f32,
        sp_085: f32,
        sp_05: f32,
        sp_04: f32,
        t: f64,
        bright_255: f32,
        stars: &[f32; STAR_HASH_CACHE_LEN],
        out: &mut Vec<[u8; 3]>,
    ) -> bool {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if has_avx2_fma() {
            unsafe {
                avx2::render_aurora_avx2(
                    positions, proj, c0, c1, sky, sp_11, sp_06, sp_085, sp_05, sp_04, t,
                    bright_255, stars, out,
                );
            }
            return true;
        }
        let _ = (
            positions, proj, c0, c1, sky, sp_11, sp_06, sp_085, sp_05, sp_04, t, bright_255, stars,
            out,
        );
        false
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_render_heatmap_avx2(
        positions: &[[f32; 2]],
        cpu_t: f32,
        d_temp: f32,
        lo: f32,
        hi: f32,
        inv_range: f32,
        wave_sp: f32,
        bright_255: f32,
        hot_scale: f32,
        can_hit_hot: bool,
        out: &mut Vec<[u8; 3]>,
    ) -> bool {
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        if has_avx2_fma() {
            unsafe {
                avx2::render_heatmap_avx2(
                    positions,
                    cpu_t,
                    d_temp,
                    lo,
                    hi,
                    inv_range,
                    wave_sp,
                    bright_255,
                    hot_scale,
                    can_hit_hot,
                    out,
                );
            }
            return true;
        }
        let _ = (
            positions,
            cpu_t,
            d_temp,
            lo,
            hi,
            inv_range,
            wave_sp,
            bright_255,
            hot_scale,
            can_hit_hot,
            out,
        );
        false
    }
}

fn build_pow_lut(exp: f32) -> [f32; 257] {
    let mut lut = [0.0f32; 257];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = (i as f32 / 256.0).powf(exp);
    }
    lut
}

#[inline(always)]
pub(crate) fn eval_pow_lut(x: f32, lut: &[f32; 257]) -> f32 {
    let clamped = x.clamp(0.0, 1.0);
    let scaled = clamped * 256.0;
    let idx = (scaled as usize).min(255);
    let frac = scaled - idx as f32;
    let a = lut[idx];
    a + (lut[idx + 1] - a) * frac
}

pub(crate) struct PowLuts {
    pub p18: [f32; 257],
    pub p19: [f32; 257],
    pub p22: [f32; 257],
    pub p24: [f32; 257],
}

pub(crate) fn pow_luts() -> &'static PowLuts {
    static LUTS: std::sync::OnceLock<PowLuts> = std::sync::OnceLock::new();
    LUTS.get_or_init(|| PowLuts {
        p18: build_pow_lut(1.8),
        p19: build_pow_lut(1.9),
        p22: build_pow_lut(2.2),
        p24: build_pow_lut(2.4),
    })
}

const STAR_HASH_CACHE_LEN: usize = 1024;

struct StarHashTables {
    aurora: [f32; STAR_HASH_CACHE_LEN],
    meteor: [f32; STAR_HASH_CACHE_LEN],
}

fn star_hash_tables() -> &'static StarHashTables {
    static TABLES: std::sync::OnceLock<StarHashTables> = std::sync::OnceLock::new();
    TABLES.get_or_init(|| {
        let mut aurora = [0.0f32; STAR_HASH_CACHE_LEN];
        let mut meteor = [0.0f32; STAR_HASH_CACHE_LEN];
        for i in 0..STAR_HASH_CACHE_LEN {
            aurora[i] = ((i as f32 * 12.9898 + 78.233).sin() * 43758.547)
                .fract()
                .abs();
            meteor[i] = ((i as f32 * 19.31 + 31.7).sin() * 14753.17)
                .fract()
                .abs();
        }
        StarHashTables { aurora, meteor }
    })
}

/// Precomputed 2D directional projection for `along()` (computed once per frame/layer).
#[derive(Clone, Copy)]
struct AngleProj {
    c: f32,
    s: f32,
}

impl AngleProj {
    #[inline(always)]
    fn new(angle_deg: u16) -> Self {
        let (s, c) = (angle_deg as f32).to_radians().sin_cos();
        Self { c, s }
    }
}

/// Precomputed normalized `[0, 1]` directional projection for `along_norm()`.
#[derive(Clone, Copy)]
struct AngleNormProj {
    cx: f32,
    cy: f32,
    bias: f32,
}

impl AngleNormProj {
    #[inline(always)]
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

#[inline(always)]
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = fract01(h) * 6.0;
    let sector = h6 as u32;
    let f = h6 - sector as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    match sector {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Applies a per-LED source generator `eval_src(i)` across `buf` with `blend` hoisted outside
/// the inner LED loop (so LLVM eliminates per-LED `match blend` branching and vectorizes cleanly).
#[inline(always)]
fn composite_layer_into(
    buf: &mut [[f32; 3]],
    blend: BlendMode,
    alpha: f32,
    first_layer: bool,
    mut eval_src: impl FnMut(usize) -> [f32; 3],
) {
    if first_layer && matches!(blend, BlendMode::Normal | BlendMode::Add | BlendMode::Screen) {
        if (alpha - 1.0).abs() < 1e-6 {
            for (i, dst) in buf.iter_mut().enumerate() {
                *dst = eval_src(i);
            }
        } else {
            for (i, dst) in buf.iter_mut().enumerate() {
                let s = eval_src(i);
                *dst = [s[0] * alpha, s[1] * alpha, s[2] * alpha];
            }
        }
        return;
    }
    match blend {
        BlendMode::Normal => {
            let inv = 1.0 - alpha;
            for (i, dst) in buf.iter_mut().enumerate() {
                let s = eval_src(i);
                dst[0] = dst[0] * inv + s[0] * alpha;
                dst[1] = dst[1] * inv + s[1] * alpha;
                dst[2] = dst[2] * inv + s[2] * alpha;
            }
        }
        BlendMode::Add => {
            for (i, dst) in buf.iter_mut().enumerate() {
                let s = eval_src(i);
                let d0 = dst[0];
                let d1 = dst[1];
                let d2 = dst[2];
                dst[0] = d0 + ((d0 + s[0]).min(1.0) - d0) * alpha;
                dst[1] = d1 + ((d1 + s[1]).min(1.0) - d1) * alpha;
                dst[2] = d2 + ((d2 + s[2]).min(1.0) - d2) * alpha;
            }
        }
        BlendMode::Screen => {
            for (i, dst) in buf.iter_mut().enumerate() {
                let s = eval_src(i);
                let d0 = dst[0];
                let d1 = dst[1];
                let d2 = dst[2];
                let m0 = 1.0 - (1.0 - d0) * (1.0 - s[0]);
                let m1 = 1.0 - (1.0 - d1) * (1.0 - s[1]);
                let m2 = 1.0 - (1.0 - d2) * (1.0 - s[2]);
                dst[0] = d0 + (m0 - d0) * alpha;
                dst[1] = d1 + (m1 - d1) * alpha;
                dst[2] = d2 + (m2 - d2) * alpha;
            }
        }
        BlendMode::Multiply => {
            for (i, dst) in buf.iter_mut().enumerate() {
                let s = eval_src(i);
                let d0 = dst[0];
                let d1 = dst[1];
                let d2 = dst[2];
                dst[0] = d0 + (d0 * s[0] - d0) * alpha;
                dst[1] = d1 + (d1 * s[1] - d1) * alpha;
                dst[2] = d2 + (d2 * s[2] - d2) * alpha;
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
    out.clear();
    let brightness = brightness.min(100);
    if !on || brightness == 0 || effect == EffectId::Off {
        out.resize(n, [0, 0, 0]);
        return;
    }

    let bright = brightness as f32 * 0.01;
    let bright_255 = bright * 255.0;
    let sat_pct = params.saturation.min(100);
    out.reserve(n);

    match effect {
        EffectId::Off => {
            out.resize(n, [0, 0, 0]);
        }
        EffectId::Solid => {
            out.resize(n, to_u8_bright(rgb_f(params.color), bright_255));
        }
        EffectId::Breathing => {
            let phase =
                (TAU64 * speed_hz(params.speed, 0.05, 0.6) as f64 * t).rem_euclid(TAU64) as f32;
            let k = 0.5 - 0.5 * phase.cos();
            let factor = (0.06 + 0.94 * k * k) * bright_255;
            out.resize(n, to_u8_bright(rgb_f(params.color), factor));
        }
        EffectId::Cycle => {
            let h = (speed_hz(params.speed, 0.005, 0.25) as f64 * t).rem_euclid(1.0) as f32;
            let c = hsv_to_rgb(h, sat_pct as f32 * 0.01, 1.0);
            out.resize(n, to_u8_bright(c, bright_255));
        }
        EffectId::Rainbow => {
            let scale = 0.4 + 2.6 * (1.0 - params.size.min(100) as f32 * 0.01);
            let sat = sat_pct as f32 * 0.01;
            let shift = (speed_hz(params.speed, 0.02, 0.8) as f64 * t).rem_euclid(1.0) as f32;
            let proj = AngleProj::new(params.angle);
            let cx = proj.c * scale;
            let cy = proj.s * scale;
            let v_hi = bright_255;
            let v_lo = v_hi * (1.0 - sat);
            let v_sat = v_hi * sat;
            for &pos in &geom.norm_pos {
                let h6 = fract01(pos[0] * cx + pos[1] * cy - shift) * 6.0;
                let sector = h6 as u32;
                let f = h6 - sector as f32;
                let rgb = match sector {
                    0 => [v_hi, v_hi - (1.0 - f) * v_sat, v_lo],
                    1 => [v_hi - f * v_sat, v_hi, v_lo],
                    2 => [v_lo, v_hi, v_hi - (1.0 - f) * v_sat],
                    3 => [v_lo, v_hi - f * v_sat, v_hi],
                    4 => [v_hi - (1.0 - f) * v_sat, v_lo, v_hi],
                    _ => [v_hi, v_lo, v_hi - f * v_sat],
                };
                out.push([
                    (rgb[0] + 0.5).clamp(0.0, 255.0) as u8,
                    (rgb[1] + 0.5).clamp(0.0, 255.0) as u8,
                    (rgb[2] + 0.5).clamp(0.0, 255.0) as u8,
                ]);
            }
        }
        EffectId::Gradient => {
            scratch.stops.clear();
            if params.colors.len() >= 2 {
                scratch.stops.extend(
                    params
                        .colors
                        .iter()
                        .copied()
                        .map(|c| scale3(rgb_f(c), bright_255)),
                );
            } else {
                scratch.stops.push(scale3(rgb_f(params.color), bright_255));
                scratch
                    .stops
                    .push(scale3(rgb_f(params.secondary), bright_255));
            }
            let stops = &scratch.stops;
            let last_seg = stops.len() - 2;
            let seg_scale = (stops.len() - 1) as f32;
            let drift = (speed_hz(params.speed, 0.005, 0.2) as f64 * t).rem_euclid(1.0) as f32;
            let proj = AngleProj::new(params.angle);
            let cx = proj.c * 0.8;
            let cy = proj.s * 0.8;
            for &pos in &geom.norm_pos {
                let mut s = fract01(pos[0] * cx + pos[1] * cy + drift);
                s = 1.0 - (2.0 * s - 1.0).abs();
                let x = s * seg_scale;
                let idx = (x as usize).min(last_seg);
                let frac = x - idx as f32;
                let a = stops[idx];
                let b = stops[idx + 1];
                out.push([
                    (a[0] + (b[0] - a[0]) * frac + 0.5) as u8,
                    (a[1] + (b[1] - a[1]) * frac + 0.5) as u8,
                    (a[2] + (b[2] - a[2]) * frac + 0.5) as u8,
                ]);
            }
        }
        EffectId::Comet => {
            let head = (speed_hz(params.speed, 0.08, 2.0) as f64 * t).rem_euclid(1.0) as f32;
            let inv_tail = 1.0 / (0.04 + 0.9 * (params.tail as f32 * 0.01));
            let fg = scale3(rgb_f(params.color), bright_255);
            let bg = scale3(rgb_f(params.secondary), bright_255);
            let dr = fg[0] - bg[0];
            let dg = fg[1] - bg[1];
            let db = fg[2] - bg[2];
            if params.reverse {
                for &loc in &geom.local {
                    let mut d = loc - head;
                    if d < 0.0 {
                        d += 1.0;
                    }
                    let u = (1.0 - d * inv_tail).max(0.0);
                    let k = u * u;
                    out.push([
                        (bg[0] + dr * k + 0.5) as u8,
                        (bg[1] + dg * k + 0.5) as u8,
                        (bg[2] + db * k + 0.5) as u8,
                    ]);
                }
            } else {
                for &loc in &geom.local {
                    let mut d = head - loc;
                    if d < 0.0 {
                        d += 1.0;
                    }
                    let u = (1.0 - d * inv_tail).max(0.0);
                    let k = u * u;
                    out.push([
                        (bg[0] + dr * k + 0.5) as u8,
                        (bg[1] + dg * k + 0.5) as u8,
                        (bg[2] + db * k + 0.5) as u8,
                    ]);
                }
            }
        }
        EffectId::Aurora => {
            let (c0, c1, c2) = if params.colors.len() >= 3 {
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
            let sp64 = speed_hz(params.speed, 0.08, 0.95) as f64 * t;
            let sp_11 = (sp64 * 1.1).rem_euclid(TAU64) as f32;
            let sp_06 = (sp64 * 0.6).rem_euclid(TAU64) as f32;
            let sp_085 = (sp64 * 0.85).rem_euclid(TAU64) as f32;
            let sp_05 = (sp64 * 0.5).rem_euclid(TAU64) as f32;
            let sp_04 = (sp64 * 0.4).rem_euclid(TAU64) as f32;
            let sky = scale3(c2, 0.14);
            let proj = AngleNormProj::new(params.angle);
            let stars = &star_hash_tables().aurora;
            if simd::try_render_aurora_avx2(
                &geom.norm_pos,
                proj,
                c0,
                c1,
                sky,
                sp_11,
                sp_06,
                sp_085,
                sp_05,
                sp_04,
                t,
                bright_255,
                stars,
                out,
            ) {
                return;
            }
            const INV_TAU64: f64 = 1.0 / TAU64;
            for (i, &pos) in geom.norm_pos.iter().enumerate() {
                let u = proj.project(pos);
                let v = pos[1];
                let w1 = 0.5 + 0.5 * fast_sin(u * 4.2 + sp_11 + fast_sin(v * 3.1 - sp_06) * 1.4);
                let w2 = 0.5
                    + 0.5
                        * fast_sin(
                            u * 6.5 - sp_085 + fast_cos(pos[0] * 2.7 + v * 4.0 + sp_05) * 1.2,
                        );
                let ridge = 0.36 + 0.24 * fast_sin(u * 3.0 + sp_04);
                let curtain = 0.32 + 0.68 * (1.0 - (v - ridge).abs() * 1.35).clamp(0.0, 1.0);
                let a1 = fast_pow_01(w1, POW_COEF_16) * curtain;
                let a2 = fast_pow_01(w2, POW_COEF_18) * 0.82;
                let mut col = [
                    (sky[0] + c0[0] * a1 + c1[0] * a2).min(1.0),
                    (sky[1] + c0[1] * a1 + c1[1] * a2).min(1.0),
                    (sky[2] + c0[2] * a1 + c1[2] * a2).min(1.0),
                ];
                let star_hash = if i < STAR_HASH_CACHE_LEN {
                    stars[i]
                } else {
                    ((i as f32 * 12.9898 + 78.233).sin() * 43758.547)
                        .fract()
                        .abs()
                };
                if star_hash > 0.78 {
                    let turns = (t * (1.2 + star_hash as f64 * 2.4) + i as f64) * INV_TAU64;
                    let tw_phase = ((turns - turns.floor()) as f32) * std::f32::consts::TAU;
                    let s2 = 0.5 + 0.5 * fast_sin(tw_phase);
                    let s4 = s2 * s2;
                    let twinkle = s4 * s4 * 0.65;
                    col[0] = (col[0] + twinkle).min(1.0);
                    col[1] = (col[1] + twinkle * 0.96).min(1.0);
                    col[2] = (col[2] + twinkle * 0.90).min(1.0);
                }
                out.push(to_u8_bright(col, bright_255));
            }
        }
        EffectId::FireflySwarm => {
            let base_raw = rgb_f(params.secondary);
            let base = [
                (base_raw[0] * 0.25).max(0.06),
                (base_raw[1] * 0.22).max(0.04),
                (base_raw[2] * 0.30).max(0.10),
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
                let px = (t * rate * (0.62 + kf * 0.13) + kf * 1.73).rem_euclid(TAU64) as f32;
                let py = (t * rate * (0.49 + kf * 0.17) + kf * 2.41).rem_euclid(TAU64) as f32;
                let pp = (t * (0.85 + kf * 0.27) + kf * 1.15).rem_euclid(TAU64) as f32;
                let fx = 0.5 + 0.44 * px.sin();
                let fy = 0.5 + 0.42 * py.cos();
                let ps = 0.5 + 0.5 * pp.sin();
                let pulse = 0.24 + 0.76 * ps * ps;
                *slot = ([fx, fy], scale3(palette[k % 3], pulse));
            }
            for &pos in &geom.norm_pos {
                let mut col = base;
                for &(fpos, fcol) in &flies {
                    let dx = pos[0] - fpos[0];
                    let dy = pos[1] - fpos[1];
                    let dist_sq = dx * dx + dy * dy;
                    if dist_sq < rad_sq {
                        let dist = dist_sq.sqrt();
                        let glow = fast_pow_01(1.0 - dist * inv_rad, POW_COEF_21);
                        col[0] = (col[0] + fcol[0] * glow).min(1.0);
                        col[1] = (col[1] + fcol[1] * glow).min(1.0);
                        col[2] = (col[2] + fcol[2] * glow).min(1.0);
                    }
                }
                out.push(to_u8_bright(col, bright_255));
            }
        }
        EffectId::CelestialOdyssey
        | EffectId::AbyssalReef
        | EffectId::TempestNocturne
        | EffectId::SolarGenesis => {
            if !crate::journeys::render_journey_into(effect, params, geom, t, bright, out) {
                out.clear();
                out.resize(n, [0, 0, 0]);
            }
        }
        EffectId::MeteorShower => {
            let eff_angle = if params.angle == 0 { 35 } else { params.angle };
            let (dy, dx) = (eff_angle as f32).to_radians().sin_cos();
            let (px, py) = (-dy, dx);
            let tail_len = 0.20 + 0.55 * (params.tail as f32 * 0.01);
            let inv_tail = 1.0 / tail_len;
            let width = 0.10 + 0.14 * (params.size as f32 * 0.01);
            let inv_width = 1.0 / width;
            let base_raw = rgb_f(params.secondary);
            let bg = [
                (base_raw[0] * 0.20).max(0.03),
                (base_raw[1] * 0.18).max(0.03),
                (base_raw[2] * 0.26).max(0.07),
            ];
            let head_col = if params.colors.len() >= 2 {
                rgb_f(params.colors[0])
            } else {
                rgb_f(params.color)
            };
            let tail_col = if params.colors.len() >= 2 {
                rgb_f(params.colors[1])
            } else {
                rgb_f(params.hot_color)
            };
            let base_rate = speed_hz(params.speed, 0.24, 1.85) as f64;
            let luts = pow_luts();
            let stars = &star_hash_tables().meteor;
            let rev = params.reverse;

            // Precompute 5 diagonal meteor streaks for this frame centered around (0.5, 0.5).
            let mut meteors = [(0.0f32, 0.0f32); 5];
            for (m, slot) in meteors.iter_mut().enumerate() {
                let mf = m as f64;
                let lane = (m as f32 - 2.0) * 0.22;
                let rate = base_rate * (0.82 + 0.12 * mf);
                let progress = (t * rate + mf * 0.41).rem_euclid(1.90) as f32;
                let head = if rev {
                    0.95 - progress
                } else {
                    progress - 0.95
                };
                *slot = (head, lane);
            }

            let t_glint = (t * 2.2).rem_euclid(TAU64) as f32;
            for (i, &pos) in geom.norm_pos.iter().enumerate() {
                let mut col = bg;
                let cx = pos[0] - 0.5;
                let cy = pos[1] - 0.5;
                let proj = cx * dx + cy * dy;
                let perp = cx * px + cy * py;
                for &(head, lane) in &meteors {
                    let perp_d = (perp - lane).abs();
                    if perp_d >= width {
                        continue;
                    }
                    let behind = if rev { proj - head } else { head - proj };
                    if behind >= -0.05 && behind <= tail_len {
                        let along_k = if behind < 0.0 {
                            (1.0 + behind * 20.0).clamp(0.0, 1.0)
                        } else {
                            eval_pow_lut(1.0 - behind * inv_tail, &luts.p18)
                        };
                        let pk = 1.0 - perp_d * inv_width;
                        let intensity = along_k * pk * pk;
                        let ck = 1.0 - (behind.abs() * 12.5).min(1.0);
                        let core = ck * ck * 0.85;
                        let ember = lerp3(tail_col, head_col, along_k);
                        let streak_col = lerp3(ember, [1.0, 0.97, 0.92], core);
                        col[0] = (col[0] + streak_col[0] * intensity).min(1.0);
                        col[1] = (col[1] + streak_col[1] * intensity).min(1.0);
                        col[2] = (col[2] + streak_col[2] * intensity).min(1.0);
                    }
                }
                let star_hash = if i < STAR_HASH_CACHE_LEN {
                    stars[i]
                } else {
                    ((i as f32 * 19.31 + 31.7).sin() * 14753.17).fract().abs()
                };
                if star_hash > 0.84 {
                    let g2 = 0.5 + 0.5 * fast_sin(t_glint + i as f32 * 0.7);
                    let g4 = g2 * g2;
                    let glint = g4 * g4 * 0.35;
                    col[0] = (col[0] + glint).min(1.0);
                    col[1] = (col[1] + glint * 0.95).min(1.0);
                    col[2] = (col[2] + glint).min(1.0);
                }
                out.push(to_u8_bright(col, bright_255));
            }
        }
        EffectId::Heatmap => {
            let cpu_t = sensors.cpu_temp.unwrap_or(46.0);
            let gpu_t = sensors.gpu_temp.unwrap_or(42.0);
            let d_temp = gpu_t - cpu_t;
            let lo = params.cool_temp as f32;
            let hi = (params.hot_temp as f32).max(lo + 1.0);
            let inv_range = 1.0 / (hi - lo);
            let wave_sp =
                (speed_hz(params.speed, 0.08, 0.75) as f64 * t).rem_euclid(TAU64) as f32;
            let hot_phase = (TAU64 * 1.1 * t).rem_euclid(TAU64) as f32;
            let hot_scale = (0.78 + 0.22 * hot_phase.cos()) * bright_255;
            const STOPS: [[f32; 3]; 4] = [
                [0.36, 0.88, 0.78], // cool mint
                [0.38, 0.70, 1.00], // cool sky blue
                [1.00, 0.75, 0.46], // warm apricot
                [1.00, 0.33, 0.31], // hot coral-crimson
            ];
            let can_hit_hot = cpu_t >= hi || gpu_t >= hi;
            if simd::try_render_heatmap_avx2(
                &geom.norm_pos,
                cpu_t,
                d_temp,
                lo,
                hi,
                inv_range,
                wave_sp,
                bright_255,
                hot_scale,
                can_hit_hot,
                out,
            ) {
                return;
            }
            for &pos in &geom.norm_pos {
                let w_gpu = (pos[0] * 0.45
                    + pos[1] * 0.55
                    + 0.07 * fast_sin(wave_sp + pos[0] * 3.2 - pos[1] * 2.4))
                .clamp(0.0, 1.0);
                let local_temp = cpu_t + d_temp * w_gpu;
                let frac = ((local_temp - lo) * inv_range).clamp(0.0, 1.0);
                let x = frac * 3.0;
                let idx = (x as usize).min(2);
                let f = x - idx as f32;
                let a = STOPS[idx];
                let b = STOPS[idx + 1];
                let scale = if can_hit_hot && local_temp >= hi {
                    hot_scale
                } else {
                    bright_255
                };
                out.push([
                    ((a[0] + (b[0] - a[0]) * f) * scale + 0.5) as u8,
                    ((a[1] + (b[1] - a[1]) * f) * scale + 0.5) as u8,
                    ((a[2] + (b[2] - a[2]) * f) * scale + 0.5) as u8,
                ]);
            }
        }
        EffectId::Temperature => {
            let temp = fans::source_temp(sensors, params.temp_source);
            let lo = params.cool_temp as f32;
            let hi = (params.hot_temp as f32).max(lo + 1.0);
            let frac = temp
                .map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let mut c = lerp3(rgb_f(params.color), rgb_f(params.hot_color), frac);
            if temp.is_some_and(|v| v >= hi) {
                let hot_phase = (TAU64 * 1.2 * t).rem_euclid(TAU64) as f32;
                c = scale3(c, 0.75 + 0.25 * hot_phase.cos());
            }
            out.resize(n, to_u8_bright(c, bright_255));
        }
        EffectId::Screen => {
            if let Some(ref sf) = inputs.screen {
                let w = sf.width();
                let h = sf.height();
                let pixels = sf.pixels();
                if w == 0 || h == 0 || pixels.is_empty() {
                    out.resize(n, [0, 0, 0]);
                } else {
                    const INV_3: f32 = 1.0 / 3.0;
                    let max_x = w - 1;
                    let max_y = h - 1;
                    let max_xf = max_x as f32;
                    let max_yf = max_y as f32;
                    let boost = 1.0 + (params.saturation.min(100) as f32) * 0.02;
                    let mirror = params.mirror;
                    for &pos in &geom.norm_pos {
                        let x0 = pos[0].clamp(0.0, 1.0);
                        let x = if mirror { 1.0 - x0 } else { x0 };
                        let y = pos[1].clamp(0.0, 1.0);
                        let xi = ((x * max_xf + 0.5) as usize).min(max_x);
                        let yi = ((y * max_yf + 0.5) as usize).min(max_y);
                        let rgb = pixels[yi * w + xi];
                        let grey = (rgb[0] + rgb[1] + rgb[2]) * INV_3;
                        out.push([
                            ((grey + (rgb[0] - grey) * boost).clamp(0.0, 1.0) * bright_255 + 0.5)
                                as u8,
                            ((grey + (rgb[1] - grey) * boost).clamp(0.0, 1.0) * bright_255 + 0.5)
                                as u8,
                            ((grey + (rgb[2] - grey) * boost).clamp(0.0, 1.0) * bright_255 + 0.5)
                                as u8,
                        ]);
                    }
                }
            } else {
                out.resize(n, [0, 0, 0]);
            }
        }
        EffectId::Spectrum => {
            let gain = 0.4 + 1.6 * params.sensitivity as f32 * 0.01;
            let hue_off = params.hue_shift as f32 * (1.0 / 360.0);
            let proj = AngleNormProj::new(params.angle);
            let aud = inputs.audio_frame();
            // Precompute the 24 audio band levels^1.4 * bright_255 once per frame instead of per LED!
            let mut band_v = [0.0f32; crate::inputs::AUDIO_BANDS];
            for (dst, &b) in band_v.iter_mut().zip(aud.bands.iter()) {
                let lvl = (b * gain).clamp(0.0, 1.0);
                *dst = if lvl > 0.0 {
                    lvl.powf(1.4) * bright_255
                } else {
                    0.0
                };
            }
            for &pos in &geom.norm_pos {
                let x = proj.project(pos).min(0.999_999);
                let b_idx = ((x * crate::inputs::AUDIO_BANDS as f32) as usize)
                    .min(crate::inputs::AUDIO_BANDS - 1);
                let v = band_v[b_idx];
                if v <= 0.0 {
                    out.push([0, 0, 0]);
                    continue;
                }
                let h6 = fract01(hue_off + 0.66 - x * 0.66) * 6.0;
                let sector = h6 as u32;
                let f = h6 - sector as f32;
                let rgb = match sector {
                    0 => [v, v * f, 0.0],
                    1 => [v * (1.0 - f), v, 0.0],
                    2 => [0.0, v, v * f],
                    3 => [0.0, v * (1.0 - f), v],
                    4 => [v * f, 0.0, v],
                    _ => [v, 0.0, v * (1.0 - f)],
                };
                out.push([
                    (rgb[0] + 0.5) as u8,
                    (rgb[1] + 0.5) as u8,
                    (rgb[2] + 0.5) as u8,
                ]);
            }
        }
        EffectId::Pulse => {
            let bass = inputs.audio_bass();
            let gain = 0.4 + 1.6 * params.sensitivity as f32 * 0.01;
            let k = (bass * gain).clamp(0.0, 1.0);
            let floor = params.floor as f32 * 0.01;
            let factor = (floor + (1.0 - floor) * k) * bright_255;
            out.resize(n, to_u8_bright(rgb_f(params.color), factor));
        }
        EffectId::Studio => {
            let master_rate = studio.master_speed as f64 * 0.01;
            let st = t * master_rate;
            let aud = inputs.audio_frame();
            scratch.studio_buf.clear();
            scratch.studio_buf.resize(n, [0.0f32; 3]);
            let buf = &mut scratch.studio_buf;
            let positions = &geom.norm_pos;
            let locals = &geom.local;
            let mut is_first_layer = true;

            for layer in &studio.layers {
                let opacity = layer.opacity.min(100);
                if !layer.enabled || opacity == 0 {
                    continue;
                }
                let base_alpha = opacity as f32 * 0.01;
                let alpha = if layer.react > 0 {
                    let r_mod = layer.react.min(100) as f32 * 0.01;
                    let energy = if aud.beat {
                        1.0
                    } else {
                        (aud.bass * 1.4).clamp(0.0, 1.0)
                    };
                    (base_alpha * ((1.0 - 0.65 * r_mod) + 0.65 * r_mod * energy)).clamp(0.0, 1.0)
                } else {
                    base_alpha
                };
                if alpha <= 0.0 {
                    continue;
                }
                let fg = rgb_f(layer.color);
                let bg = rgb_f(layer.secondary);
                let blend = layer.blend;

                match layer.kind {
                    LayerKind::Solid => {
                        composite_layer_into(buf, blend, alpha, is_first_layer, |_| fg);
                    }
                    LayerKind::Breathing => {
                        let phase = (TAU64 * speed_hz(layer.speed, 0.05, 0.7) as f64 * st)
                            .rem_euclid(TAU64) as f32;
                        let k = 0.5 - 0.5 * phase.cos();
                        let c = scale3(fg, 0.1 + 0.9 * k * k);
                        composite_layer_into(buf, blend, alpha, is_first_layer, |_| c);
                    }
                    LayerKind::Beat => {
                        let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
                        let hit = if aud.beat {
                            1.0
                        } else {
                            (aud.bass * gain).clamp(0.0, 1.0)
                        };
                        let c = scale3(fg, hit);
                        composite_layer_into(buf, blend, alpha, is_first_layer, |_| c);
                    }
                    LayerKind::Gradient => {
                        let scale = 0.3 + 1.4 * (layer.scale as f32 * 0.01);
                        let drift = (speed_hz(layer.speed, 0.005, 0.25) as f64 * st)
                            .rem_euclid(1.0) as f32;
                        let proj = AngleProj::new(layer.angle);
                        let cx = proj.c * scale;
                        let cy = proj.s * scale;
                        let dr = bg[0] - fg[0];
                        let dg = bg[1] - fg[1];
                        let db = bg[2] - fg[2];
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let p = positions[i];
                            let mut s = fract01(p[0] * cx + p[1] * cy + drift);
                            s = 1.0 - (2.0 * s - 1.0).abs();
                            [fg[0] + dr * s, fg[1] + dg * s, fg[2] + db * s]
                        });
                    }
                    LayerKind::Rainbow => {
                        let scale = 0.4 + 2.4 * (1.0 - layer.scale as f32 * 0.01);
                        let shift = (speed_hz(layer.speed, 0.02, 0.8) as f64 * st).rem_euclid(1.0)
                            as f32;
                        let proj = AngleProj::new(layer.angle);
                        let cx = proj.c * scale;
                        let cy = proj.s * scale;
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let p = positions[i];
                            hsv_to_rgb(p[0] * cx + p[1] * cy - shift, 1.0, 1.0)
                        });
                    }
                    LayerKind::Plasma => {
                        let sp64 = speed_hz(layer.speed, 0.2, 1.8) as f64 * st;
                        let sp1 = sp64.rem_euclid(TAU64) as f32;
                        let sp2 = (sp64 * 0.7).rem_euclid(TAU64) as f32;
                        let sp3 = (sp64 * 1.1).rem_euclid(TAU64) as f32;
                        let sc = 2.0 + 6.0 * (layer.scale as f32 * 0.01);
                        let sc07 = sc * 0.7;
                        let dr = bg[0] - fg[0];
                        let dg = bg[1] - fg[1];
                        let db = bg[2] - fg[2];
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let p = positions[i];
                            let v1 = fast_sin(p[0] * sc + sp1);
                            let v2 = fast_cos(p[1] * sc - sp2);
                            let v3 = fast_sin((p[0] + p[1]) * sc07 + sp3);
                            let mix = ((v1 + v2 + v3) * (1.0 / 6.0) + 0.5).clamp(0.0, 1.0);
                            [fg[0] + dr * mix, fg[1] + dg * mix, fg[2] + db * mix]
                        });
                    }
                    LayerKind::Wave => {
                        let freq = 2.0 + 10.0 * (1.0 - layer.scale as f32 * 0.01);
                        let shift = (speed_hz(layer.speed, 0.2, 2.5) as f64 * st).rem_euclid(1.0)
                            as f32;
                        let proj = AngleProj::new(layer.angle);
                        let cx = proj.c * freq * (2.0 * PI);
                        let cy = proj.s * freq * (2.0 * PI);
                        let shift_rad = shift * (2.0 * PI);
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let p = positions[i];
                            let s = 0.5 + 0.5 * fast_sin(p[0] * cx + p[1] * cy - shift_rad);
                            scale3(fg, s * s)
                        });
                    }
                    LayerKind::Scanner => {
                        let p = (speed_hz(layer.speed, 0.1, 1.0) as f64 * st).rem_euclid(1.0)
                            as f32;
                        let bar = 1.0 - (2.0 * p - 1.0).abs();
                        let inv_width = 1.0 / (layer.scale as f32 * 0.01).clamp(0.05, 0.6);
                        let proj = AngleNormProj::new(layer.angle);
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let dist = (proj.project(positions[i]) - bar).abs();
                            let u = (1.0 - dist * inv_width).max(0.0);
                            scale3(fg, u * u)
                        });
                    }
                    LayerKind::Comet => {
                        let head = (speed_hz(layer.speed, 0.08, 2.0) as f64 * st).rem_euclid(1.0)
                            as f32;
                        let inv_tail = 1.0 / (0.06 + 0.8 * (layer.scale as f32 * 0.01));
                        let dr = fg[0] - bg[0];
                        let dg = fg[1] - bg[1];
                        let db = fg[2] - bg[2];
                        let rev = layer.reverse;
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let loc = locals[i];
                            let mut d = if rev { loc - head } else { head - loc };
                            if d < 0.0 {
                                d += 1.0;
                            }
                            let u = (1.0 - d * inv_tail).max(0.0);
                            let k = u * u;
                            [bg[0] + dr * k, bg[1] + dg * k, bg[2] + db * k]
                        });
                    }
                    LayerKind::Chase => {
                        let head = (speed_hz(layer.speed, 0.08, 1.8) as f64 * st).rem_euclid(1.0)
                            as f32;
                        let rev = layer.reverse;
                        let head_rad = head * (6.0 * PI);
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let loc_rad = locals[i] * (6.0 * PI);
                            let ang = if rev {
                                loc_rad + head_rad
                            } else {
                                loc_rad - head_rad
                            };
                            let u = 0.5 + 0.5 * fast_cos(ang);
                            scale3(fg, u * u)
                        });
                    }
                    LayerKind::Sparkles => {
                        let rate = speed_hz(layer.speed, 0.5, 5.0) as f64;
                        let base_phase = st * rate;
                        let threshold = 1.0 - (layer.scale as f32 / 120.0).clamp(0.05, 0.75);
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let phase = base_phase + (i as f64) * 0.37;
                            let fl = phase.floor();
                            let bucket = fl.rem_euclid(10_000.0) as f32;
                            let frac = (phase - fl) as f32;
                            let hash = (fast_sin(i as f32 * 12.9898 + bucket * 78.233) * 43758.547)
                                .fract()
                                .abs();
                            if hash > threshold {
                                let u = 1.0 - frac;
                                scale3(fg, u * u)
                            } else {
                                [0.0, 0.0, 0.0]
                            }
                        });
                    }
                    LayerKind::Spectrum => {
                        let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
                        let proj = AngleNormProj::new(layer.angle);
                        let hue_base = layer.scale as f32 * 0.01 + 0.66;
                        let mut band_v = [0.0f32; crate::inputs::AUDIO_BANDS];
                        for (dst, &b) in band_v.iter_mut().zip(aud.bands.iter()) {
                            let lvl = (b * gain).clamp(0.0, 1.0);
                            *dst = if lvl > 0.0 { lvl.powf(1.4) } else { 0.0 };
                        }
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let s = proj.project(positions[i]).min(0.999_999);
                            let b_idx = ((s * crate::inputs::AUDIO_BANDS as f32) as usize)
                                .min(crate::inputs::AUDIO_BANDS - 1);
                            let v = band_v[b_idx];
                            if v <= 0.0 {
                                [0.0, 0.0, 0.0]
                            } else {
                                hsv_to_rgb(hue_base - s * 0.66, 1.0, v)
                            }
                        });
                    }
                    LayerKind::Bass => {
                        let gain = 0.4 + 1.6 * (layer.speed as f32 * 0.01);
                        let r = (0.05
                            + (layer.scale as f32 * 0.01) * 0.9 * (aud.bass * gain).clamp(0.0, 1.0))
                        .max(0.01);
                        let r_sq = r * r;
                        let inv_r = 1.0 / r;
                        composite_layer_into(buf, blend, alpha, is_first_layer, |i| {
                            let p = positions[i];
                            let dx = (p[0] - 0.5) * 1.6;
                            let dy = p[1] - 0.5;
                            let dist_sq = dx * dx + dy * dy;
                            if dist_sq < r_sq {
                                let u = 1.0 - dist_sq.sqrt() * inv_r;
                                scale3(fg, u * u.sqrt())
                            } else {
                                [0.0, 0.0, 0.0]
                            }
                        });
                    }
                }
                is_first_layer = false;
            }
            for &c in buf.iter() {
                out.push(to_u8_bright(c, bright_255));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inputs::AudioFrame;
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

    #[test]
    fn meteor_shower_reverse_moves_head_in_opposite_direction_with_trailing_tail() {
        use crate::config::{ColorOrder, ZoneConfig};
        use crate::geometry::ZoneLayout;

        // Horizontal strip along y=0.5 (x from 0..1) at angle=360 (Wait: 0 maps to 35°, use 1° -> ~horizontal)
        let strip = ZoneConfig {
            id: "test-strip".to_string(),
            name: "Strip".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 40,
                x: 0.8,
                y: 0.72,
                angle: 0.0,
                length: 1.5,
                reverse: false,
            },
        };
        let geom = ZoneGeometry::from_layout(&strip);
        let sensors = SensorSnapshot::default();
        let stack = LayerStack::default();

        let luma = |c: [u8; 3]| -> f32 { c[0] as f32 + c[1] as f32 + c[2] as f32 };
        let peak_idx = |frame: &[[u8; 3]]| -> usize {
            frame
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| luma(**a).total_cmp(&luma(**b)))
                .map(|(i, _)| i)
                .unwrap_or(0)
        };

        // Place the strip directly on centered meteor lane 3 (0.5 + 0.22 = 0.72) with size=0
        // (width=0.10) so only lane 3 hits the strip at full intensity (neighbor lanes are 0.22 away).
        let fwd_params = SceneParams {
            angle: 1,
            speed: 50,
            tail: 40,
            size: 0,
            reverse: false,
            ..SceneParams::default()
        };
        let rev_params = SceneParams {
            reverse: true,
            ..fwd_params.clone()
        };

        // At t=1.75 -> 2.00, lane 3 sweeps mid-strip in both forward (-0.24 -> -0.05) and reverse (+0.24 -> +0.05).
        let f_a = render_zone(EffectId::MeteorShower, &fwd_params, &stack, &geom, 1.75, 100, true, &sensors);
        let f_b = render_zone(EffectId::MeteorShower, &fwd_params, &stack, &geom, 2.00, 100, true, &sensors);
        let r_a = render_zone(EffectId::MeteorShower, &rev_params, &stack, &geom, 1.75, 100, true, &sensors);
        let r_b = render_zone(EffectId::MeteorShower, &rev_params, &stack, &geom, 2.00, 100, true, &sensors);

        let f_peak_a = peak_idx(&f_a);
        let f_peak_b = peak_idx(&f_b);
        let r_peak_a = peak_idx(&r_a);
        let r_peak_b = peak_idx(&r_b);

        assert_ne!(f_a, r_a, "reverse meteor shower must differ from forward");
        assert!(
            f_peak_b > f_peak_a + 3,
            "forward meteor head should advance right: {f_peak_a} -> {f_peak_b}"
        );
        assert!(
            r_peak_b + 3 < r_peak_a,
            "reversed meteor head should advance left: {r_peak_a} -> {r_peak_b}"
        );
        // Trailing tail: forward tail sits to the left of the head; reverse tail sits to the right.
        assert!(
            luma(f_b[f_peak_b - 4]) > luma(f_b[f_peak_b + 4]),
            "forward meteor tail should trail behind (left of) head at {f_peak_b}"
        );
        assert!(
            luma(r_b[r_peak_b + 4]) > luma(r_b[r_peak_b - 4]),
            "reversed meteor tail should trail behind (right of) head at {r_peak_b}"
        );
    }

    #[test]
    fn spectrum_effect_normalizes_non_zero_angles_without_discontinuity() {
        use crate::config::{ColorOrder, ZoneConfig};
        use crate::geometry::ZoneLayout;

        let strip = ZoneConfig {
            id: "s".to_string(),
            name: "Strip".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 20,
                x: 0.8,
                y: 0.5,
                angle: 0.0,
                length: 1.5,
                reverse: false,
            },
        };
        let geom = ZoneGeometry::from_layout(&strip);
        let mut bands = [0.0f32; crate::inputs::AUDIO_BANDS];
        // Bass high on band 0, silence on treble -> angle 180 should flip bass to the right end
        bands[0] = 1.0;
        let audio = AudioFrame {
            bands,
            bass: 1.0,
            level: 0.2,
            beat: false,
        };
        let ctx = InputContext::new(None, Some(audio));
        let sensors = SensorSnapshot::default();

        let p0 = SceneParams { angle: 0, ..SceneParams::default() };
        let p180 = SceneParams { angle: 180, ..SceneParams::default() };
        let f0 = render_zone_with_inputs(EffectId::Spectrum, &p0, &LayerStack::default(), &geom, 0.0, 100, true, &sensors, &ctx);
        let f180 = render_zone_with_inputs(EffectId::Spectrum, &p180, &LayerStack::default(), &geom, 0.0, 100, true, &sensors, &ctx);

        // At angle=0, bass lights the left end (LED 0) and right end (LED 19) is dark.
        assert!(f0[0] != [0, 0, 0] && f0[19] == [0, 0, 0]);
        // At angle=180, bass flips cleanly to the right end (LED 19) and left end (LED 0) is dark.
        assert!(f180[19] != [0, 0, 0] && f180[0] == [0, 0, 0]);
    }

    #[test]
    fn meteor_shower_has_symmetric_coverage_at_rotated_angles() {
        use crate::config::{ColorOrder, ZoneConfig};
        use crate::geometry::ZoneLayout;

        let grid = ZoneConfig {
            id: "g".to_string(),
            name: "Grid".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Matrix {
                leds: 64,
                rows: 8,
                cols: 8,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 1.0,
                reverse: false,
                map: (0..64).collect(),
            },
        };
        let geom = ZoneGeometry::from_layout(&grid);
        let ctx = InputContext::default();
        let sensors = SensorSnapshot::default();
        let bg_est = [18u8, 18, 18];

        for angle in [0u16, 90, 180, 270] {
            let params = SceneParams {
                angle,
                color: [255, 200, 120],
                secondary: [0, 0, 0],
                speed: 60,
                ..SceneParams::default()
            };
            let mut lit = 0usize;
            for step in 0..16 {
                let frame = render_zone_with_inputs(
                    EffectId::MeteorShower,
                    &params,
                    &LayerStack::default(),
                    &geom,
                    step as f32 * 0.25,
                    100,
                    true,
                    &sensors,
                    &ctx,
                );
                lit += frame
                    .iter()
                    .filter(|c| c[0] > bg_est[0] || c[1] > bg_est[1] || c[2] > bg_est[2])
                    .count();
            }
            assert!(
                lit > 100,
                "MeteorShower at angle {angle} should illuminate the rig symmetrically (lit={lit})"
            );
        }
    }

    #[test]
    fn fast_floor_and_overrange_brightness_saturation_opacity_never_wrap_or_overflow() {
        // fast_floor_i32 must saturate instead of panicking on i32::MIN - 1 underflow.
        assert_eq!(fast_floor_i32(-3.0e9_f32), i32::MIN);
        assert_eq!(fast_floor_i32(f32::NEG_INFINITY), i32::MIN);
        assert_eq!(fast_floor_i32(-1.25), -2);
        assert_eq!(fast_floor_i32(1.75), 1);

        // AVX2 / scalar journey finalizer must clamp out-of-range float channels instead of wrapping mod 256.
        let r = [2.5f32, -1.0, -1.0, 0.8, 5.0, -0.5, 0.99, 1.2, 3.0];
        let g = [1.5f32, 0.0, 0.0, 0.8, 5.0, 0.5, 1.01, 0.0, -3.0];
        let b = [0.5f32, 0.8, 2.0, 0.8, 5.0, 1.5, 0.50, 2.2, 1.0];
        let mut out = Vec::new();
        simd::finalize_journey_chunk(&r, &g, &b, false, 1.0, 0.0, 0.0, 510.0, &mut out);
        assert_eq!(out.len(), 9);
        assert_eq!(out[0], [255, 255, 255]);
        // Lane 1 has peak=0.80 <= 0.85 (no highlight bleed), 0.80 * 510 = 408 -> saturates to 255.
        assert_eq!(out[1], [0, 0, 255]);
        // Lane 2 has peak=2.0 > 0.85 (highlight bleed=0.276 -> 141), blue 506 -> saturates to 255.
        assert_eq!(out[2], [141, 141, 255]);
        assert_eq!(out[4], [255, 255, 255]);

        // Unnormalized brightness=255, saturation=255, and Studio layer.opacity=255 must match 100%.
        let geom = ZoneGeometry::from_layout(&sample_case_zones()[0]);
        let sensors = SensorSnapshot {
            cpu_temp: Some(85.0),
            gpu_temp: Some(85.0),
            ..SensorSnapshot::default()
        };
        let mut over_params = SceneParams {
            color: [255, 255, 255],
            saturation: 255,
            ..SceneParams::default()
        };
        let mut clamped_params = over_params.clone();
        clamped_params.saturation = 100;

        let mut over_stack = LayerStack::default();
        for l in &mut over_stack.layers {
            l.opacity = 255;
            l.color = [255, 255, 255];
        }
        let mut clamped_stack = over_stack.clone();
        for l in &mut clamped_stack.layers {
            l.opacity = 100;
        }

        for eff in [
            EffectId::Solid,
            EffectId::Rainbow,
            EffectId::Cycle,
            EffectId::Aurora,
            EffectId::Heatmap,
            EffectId::Studio,
            EffectId::CelestialOdyssey,
        ] {
            let f_over = render_zone(eff, &over_params, &over_stack, &geom, 1.0, 255, true, &sensors);
            let f_100 = render_zone(
                eff,
                &clamped_params,
                &clamped_stack,
                &geom,
                1.0,
                100,
                true,
                &sensors,
            );
            assert_eq!(f_over, f_100, "{eff:?} must clamp >100 brightness/saturation/opacity to 100");
        }
        // Explicitly keep over_params mut warning silent if unused later.
        over_params.saturation = 100;
        assert_eq!(over_params.saturation, 100);
    }
}
