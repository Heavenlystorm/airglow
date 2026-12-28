//! Settings, 13 interface design palettes, presets, fan curves, and JSON persistence.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;

use crate::automations::{ALL_DAYS_MASK, Action, AutomationRule, Trigger, default_rules};
use crate::effects::{
    BlendMode, EffectId, Layer, LayerKind, LayerStack, SavedStudioEffect, SceneParams,
    default_studio_effects,
};
use crate::geometry::{
    MAX_ZONE_FANS, MAX_ZONE_LEDS_PER_FAN, MAX_ZONE_MATRIX_DIM, MAX_ZONE_MATRIX_LEDS,
    MAX_ZONE_STRIP_LEDS, ZoneLayout,
};
use crate::migrate::{
    MigratedAction, MigratedData, MigratedSceneParams, MigratedTrigger, MigratedZoneLayout,
    default_python_airglow_dir, import_python_airglow,
};

pub const APP_NAME: &str = "Airglow";
pub const MIN_FAN_DUTY: u8 = 20;
pub const SAFETY_TEMP: f32 = 95.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TempUnit {
    #[default]
    C,
    F,
}

impl TempUnit {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::C => "°C",
            Self::F => "°F",
        }
    }

    pub fn convert(self, temp_c: f32) -> f32 {
        match self {
            Self::C => temp_c,
            Self::F => temp_c * 9.0 / 5.0 + 32.0,
        }
    }

    pub fn format_temp(self, temp_c: f32) -> String {
        format!("{:.0}{}", self.convert(temp_c), self.suffix())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DesignId {
    Aurora,
    #[default]
    Chapters,
    Nightlight,
    Firefly,
    Graphite,
    Ascii,
    Paper,
    Amber,
    Contrast,
    Neon,
    Kiln,
    Lumen,
    Midnight,
    Spore,
    Rim,
    Darkroom,
}

impl DesignId {
    pub const ALL: [DesignId; 16] = [
        DesignId::Chapters,
        DesignId::Aurora,
        DesignId::Nightlight,
        DesignId::Firefly,
        DesignId::Graphite,
        DesignId::Ascii,
        DesignId::Paper,
        DesignId::Amber,
        DesignId::Contrast,
        DesignId::Neon,
        DesignId::Kiln,
        DesignId::Lumen,
        DesignId::Midnight,
        DesignId::Spore,
        DesignId::Rim,
        DesignId::Darkroom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Aurora => "Aurora",
            Self::Chapters => "Chapters",
            Self::Nightlight => "Nightlight",
            Self::Firefly => "Firefly",
            Self::Graphite => "Graphite",
            Self::Ascii => "ASCII",
            Self::Paper => "Paper",
            Self::Amber => "Amber CRT",
            Self::Contrast => "High contrast",
            Self::Neon => "Neon",
            Self::Kiln => "Kiln",
            Self::Lumen => "Lumen",
            Self::Midnight => "Midnight",
            Self::Spore => "Spore",
            Self::Rim => "Rim",
            Self::Darkroom => "Darkroom",
        }
    }

    pub fn tagline(self) -> &'static str {
        match self {
            Self::Aurora => "Frosted glass over the glow of your rig",
            Self::Chapters => "Airglow in paper, light and air",
            Self::Nightlight => "Ink-violet calm, lit by the colour of your rig",
            Self::Firefly => "Dusk plum, glowing lantern moth, apricot and mint",
            Self::Graphite => "Charcoal workshop, warm ivory and brass",
            Self::Ascii => "P1 phosphor serial console",
            Self::Paper => "Daylight paper and dark ink",
            Self::Amber => "Warm amber phosphor CRT",
            Self::Contrast => "Pure black, white and signal yellow",
            Self::Neon => "Deep indigo and magenta signal",
            Self::Kiln => "Near-black studio and ember orange",
            Self::Lumen => "Violet-black and blueprint brass",
            Self::Midnight => "Deep navy and azure signal",
            Self::Spore => "Warm espresso and oyster pink",
            Self::Rim => "Warm black hairlines with corner ticks",
            Self::Darkroom => "Print-black with amber safelight",
        }
    }

    /// The design picker and the default accent use the Overview palette.
    pub fn palette_for(self, chapters_dark: bool) -> DesignPalette {
        let base = self.palette();
        if self != Self::Chapters || !chapters_dark {
            return base;
        }
        DesignPalette {
            is_light: false,
            ground: 0x0b1522,
            panel: 0x142436,
            raised: 0x243b53,
            well: 0x0e1c2b,
            line: 0x405a73,
            ink: 0xe7f4ff,
            ink_2: 0xbfd9f1,
            ink_3: 0x9ebad3,
            brass: 0x80beff,
            brass_hi: 0xa2d3ff,
            hot: 0xff9187,
            warm: 0xffc47a,
            ok: 0x79e4c4,
            ..base
        }
    }

    pub fn palette(self) -> DesignPalette {
        match self {
            Self::Chapters => DesignPalette {
                is_light: true,
                square_corners: false,
                monospaced: false,
                ground: 0xd9edfb,
                panel: 0xf9fcfe,
                raised: 0xc5dff2,
                well: 0xe5eff8,
                line: 0xadc4d9,
                ink: 0x0b2149,
                ink_2: 0x2d4d70,
                ink_3: 0x44617d,
                brass: 0x1644ae,
                brass_hi: 0x112f86,
                hot: 0xb72613,
                warm: 0x8e4403,
                ok: 0x036358,
                radius_panel: 9.0,
                radius_ctl: 5.0,
            },
            Self::Aurora => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x08070e,
                panel: 0x1b1d24,
                raised: 0x262933,
                well: 0x0d0c14,
                line: 0x2d2a3a,
                ink: 0xf6f7fb,
                ink_2: 0xc8cbd6,
                ink_3: 0xa2a7b8,
                brass: 0xb09cff,
                brass_hi: 0xd4c9ff,
                hot: 0xff7f8c,
                warm: 0xffcb6b,
                ok: 0x7be4c6,
                radius_panel: 16.0,
                radius_ctl: 10.0,
            },
            Self::Nightlight => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x0e0c14,
                panel: 0x17141f,
                raised: 0x221e2c,
                well: 0x110f17,
                line: 0x2c2738,
                ink: 0xf2eef8,
                ink_2: 0xb6afc4,
                ink_3: 0x847d95,
                brass: 0xffa66e,
                brass_hi: 0xffc79f,
                hot: 0xff7a7a,
                warm: 0xffc65c,
                ok: 0x7fdcbc,
                radius_panel: 14.0,
                radius_ctl: 9.0,
            },
            Self::Firefly => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x221d30,
                panel: 0x30293e,
                raised: 0x40364e,
                well: 0x241f31,
                line: 0x62536d,
                ink: 0xfff4e4,
                ink_2: 0xe2d4df,
                ink_3: 0xc2b2c7,
                brass: 0xffc38b,
                brass_hi: 0xffdbb2,
                hot: 0xffa19b,
                warm: 0xffd37e,
                ok: 0xa5dece,
                radius_panel: 16.0,
                radius_ctl: 9.0,
            },
            Self::Graphite => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x17181a,
                panel: 0x1f2023,
                raised: 0x28292d,
                well: 0x121314,
                line: 0x36373c,
                ink: 0xe9e5da,
                ink_2: 0xb9b5aa,
                ink_3: 0x8e8a80,
                brass: 0xc9a25f,
                brass_hi: 0xdab673,
                hot: 0xef5a48,
                warm: 0xe39540,
                ok: 0x7cc58e,
                radius_panel: 6.0,
                radius_ctl: 4.0,
            },
            Self::Ascii => DesignPalette {
                is_light: false,
                square_corners: true,
                monospaced: true,
                ground: 0x060806,
                panel: 0x0b0e0b,
                raised: 0x111611,
                well: 0x040604,
                line: 0x2c3a2c,
                ink: 0xd9ffd9,
                ink_2: 0xa9d6a9,
                ink_3: 0x7ba57b,
                brass: 0x77ff8f,
                brass_hi: 0xb6ffc4,
                hot: 0xff7a5c,
                warm: 0xffd166,
                ok: 0x77ff8f,
                radius_panel: 0.0,
                radius_ctl: 0.0,
            },
            Self::Paper => DesignPalette {
                is_light: true,
                square_corners: false,
                monospaced: false,
                ground: 0xe8e4db,
                panel: 0xf5f2eb,
                raised: 0xfcfaf4,
                well: 0xded9cf,
                line: 0xc9c2b4,
                ink: 0x1c1d19,
                ink_2: 0x43443d,
                ink_3: 0x5e5f57,
                brass: 0x8a6119,
                brass_hi: 0x7a5410,
                hot: 0xb23a2b,
                warm: 0x9a5b12,
                ok: 0x2f6e45,
                radius_panel: 6.0,
                radius_ctl: 4.0,
            },
            Self::Amber => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: true,
                ground: 0x0c0903,
                panel: 0x141006,
                raised: 0x1c1608,
                well: 0x080601,
                line: 0x3d3014,
                ink: 0xffd39a,
                ink_2: 0xe6b473,
                ink_3: 0xb98f52,
                brass: 0xffb347,
                brass_hi: 0xffd08a,
                hot: 0xff7a55,
                warm: 0xffb347,
                ok: 0xb6e08a,
                radius_panel: 4.0,
                radius_ctl: 3.0,
            },
            Self::Contrast => DesignPalette {
                is_light: false,
                square_corners: true,
                monospaced: false,
                ground: 0x000000,
                panel: 0x000000,
                raised: 0x141414,
                well: 0x000000,
                line: 0xffffff,
                ink: 0xffffff,
                ink_2: 0xffffff,
                ink_3: 0xd0d0d0,
                brass: 0xffe000,
                brass_hi: 0xfff45c,
                hot: 0xff6b6b,
                warm: 0xffb000,
                ok: 0x66ff99,
                radius_panel: 0.0,
                radius_ctl: 0.0,
            },
            Self::Neon => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x07070d,
                panel: 0x0d0d17,
                raised: 0x151524,
                well: 0x050509,
                line: 0x2e2147,
                ink: 0xf1edff,
                ink_2: 0xc3bad9,
                ink_3: 0x9186ab,
                brass: 0xff2fa8,
                brass_hi: 0xff74c5,
                hot: 0xff5470,
                warm: 0xffb454,
                ok: 0x42e8b4,
                radius_panel: 8.0,
                radius_ctl: 5.0,
            },
            Self::Kiln => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x0b0605,
                panel: 0x170e0b,
                raised: 0x221814,
                well: 0x060302,
                line: 0x272220,
                ink: 0xf2eadd,
                ink_2: 0xd5c8b9,
                ink_3: 0xb3a192,
                brass: 0xfe6a00,
                brass_hi: 0xffcf66,
                hot: 0xff6a2b,
                warm: 0xffa04a,
                ok: 0xd8cbb4,
                radius_panel: 6.0,
                radius_ctl: 4.0,
            },
            Self::Lumen => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x060510,
                panel: 0x0d0b19,
                raised: 0x161324,
                well: 0x030208,
                line: 0x262436,
                ink: 0xf3f0f8,
                ink_2: 0xcfccd8,
                ink_3: 0x9c98aa,
                brass: 0xffa54b,
                brass_hi: 0xffd9a8,
                hot: 0xf3798b,
                warm: 0xffc27a,
                ok: 0x72d699,
                radius_panel: 6.0,
                radius_ctl: 4.0,
            },
            Self::Midnight => DesignPalette {
                is_light: false,
                square_corners: true,
                monospaced: false,
                ground: 0x02071d,
                panel: 0x071129,
                raised: 0x0f1c37,
                well: 0x01040f,
                line: 0x1c2a48,
                ink: 0xe7f0f9,
                ink_2: 0xbddcf7,
                ink_3: 0x98a9c1,
                brass: 0x6bcbf7,
                brass_hi: 0xa5e4ff,
                hot: 0x3483ad,
                warm: 0x8fd8ff,
                ok: 0x6bcbf7,
                radius_panel: 0.0,
                radius_ctl: 0.0,
            },
            Self::Spore => DesignPalette {
                is_light: false,
                square_corners: false,
                monospaced: false,
                ground: 0x0f0a06,
                panel: 0x19120e,
                raised: 0x271d17,
                well: 0x0a0604,
                line: 0x372f28,
                ink: 0xefe7d8,
                ink_2: 0xd3c9bb,
                ink_3: 0x9d9388,
                brass: 0xe89f92,
                brass_hi: 0xf6c3ba,
                hot: 0xc16d45,
                warm: 0xe8b98f,
                ok: 0xc9c0a4,
                radius_panel: 12.0,
                radius_ctl: 999.0,
            },
            Self::Rim => DesignPalette {
                is_light: false,
                square_corners: true,
                monospaced: true,
                ground: 0x030201,
                panel: 0x080604,
                raised: 0x100d09,
                well: 0x010100,
                line: 0x24211c,
                ink: 0xefebe4,
                ink_2: 0xcecac3,
                ink_3: 0x9c9890,
                brass: 0xf97c3d,
                brass_hi: 0xffb08a,
                hot: 0xf97c3d,
                warm: 0xffb08a,
                ok: 0x6db0f4,
                radius_panel: 0.0,
                radius_ctl: 0.0,
            },
            Self::Darkroom => DesignPalette {
                is_light: false,
                square_corners: true,
                monospaced: false,
                ground: 0x090604,
                panel: 0x100c0a,
                raised: 0x1b1613,
                well: 0x050302,
                line: 0x2f2a27,
                ink: 0xe9e4dc,
                ink_2: 0xc2bdb5,
                ink_3: 0x918b85,
                brass: 0xec8d38,
                brass_hi: 0xffc07e,
                hot: 0xec8d38,
                warm: 0xc06e41,
                ok: 0xd8d2c8,
                radius_panel: 0.0,
                radius_ctl: 0.0,
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DesignPalette {
    pub is_light: bool,
    pub square_corners: bool,
    pub monospaced: bool,
    pub ground: u32,
    pub panel: u32,
    pub raised: u32,
    pub well: u32,
    pub line: u32,
    pub ink: u32,
    pub ink_2: u32,
    pub ink_3: u32,
    pub brass: u32,
    pub brass_hi: u32,
    pub hot: u32,
    pub warm: u32,
    pub ok: u32,
    pub radius_panel: f32,
    pub radius_ctl: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum ColorOrder {
    #[default]
    Rgb,
    Rbg,
    Bgr,
    Brg,
    Gbr,
    Grb,
}

impl ColorOrder {
    pub fn reorder(self, rgb: [u8; 3]) -> [u8; 3] {
        match self {
            Self::Rgb => [rgb[0], rgb[1], rgb[2]],
            Self::Rbg => [rgb[0], rgb[2], rgb[1]],
            Self::Bgr => [rgb[2], rgb[1], rgb[0]],
            Self::Brg => [rgb[2], rgb[0], rgb[1]],
            Self::Gbr => [rgb[1], rgb[2], rgb[0]],
            Self::Grb => [rgb[1], rgb[0], rgb[2]],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TempSource {
    #[default]
    Max,
    Cpu,
    Gpu,
    Liquid,
}

impl TempSource {
    pub const ALL: [TempSource; 4] = [Self::Max, Self::Cpu, Self::Gpu, Self::Liquid];

    pub fn label(self) -> &'static str {
        match self {
            Self::Max => "Hotter of CPU / GPU",
            Self::Cpu => "Processor (CPU)",
            Self::Gpu => "Graphics card (GPU)",
            Self::Liquid => "Liquid coolant",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum FanChannelMode {
    #[default]
    Auto,
    Curve,
    Steady { duty: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub temp: u8,
    pub duty: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub color_order: ColorOrder,
    pub layout: ZoneLayout,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ZoneOverride {
    pub effect: EffectId,
    #[serde(default)]
    pub params: SceneParams,
    #[serde(default)]
    pub studio_stack: Option<LayerStack>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneConfig {
    pub on: bool,
    pub brightness: u8,
    pub effect: EffectId,
    pub params: SceneParams,
    pub studio_stack: LayerStack,
    #[serde(default)]
    pub zone_overrides: BTreeMap<String, ZoneOverride>,
    #[serde(default)]
    pub active_studio_effect: Option<String>,
}

impl Default for SceneConfig {
    fn default() -> Self {
        Self {
            on: true,
            brightness: 100,
            effect: EffectId::Gradient,
            params: SceneParams::default(),
            studio_stack: LayerStack::default(),
            zone_overrides: BTreeMap::new(),
            active_studio_effect: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub effect: EffectId,
    pub params: SceneParams,
    pub brightness: u8,
    pub fan_curve: String,
    #[serde(default)]
    pub studio_stack: Option<LayerStack>,
    #[serde(default)]
    pub zone_overrides: BTreeMap<String, ZoneOverride>,
}

pub const MAX_PRESET_STUDIO_LAYERS: usize = 32;
const MAX_SCENE_COLORS: usize = 16;

pub const MAX_CONFIG_ZONES: usize = 128;
pub const MAX_CONFIG_PRESETS: usize = 64;
pub const MAX_CONFIG_AUTOMATIONS: usize = 128;
pub const MAX_CONFIG_STUDIO_EFFECTS: usize = 64;
pub const MAX_CONFIG_SAVED_LOOKS: usize = 64;
// The editor limits new pins and workspaces. Larger imported dashboards
// remain accessible up to the separate storage limits.
const WORKSPACE_CREATION_LIMIT: usize = 12;
const PINNED_TILE_LIMIT: usize = 36;
pub const MAX_CONFIG_WORKSPACES: usize = 16;
pub const MAX_WORKSPACE_TILES: usize = 64;
pub const MAX_CONFIG_FILE_BYTES: u64 = 4 * 1024 * 1024;

fn normalize_scene_params(p: &mut SceneParams) {
    p.speed = p.speed.min(100);
    p.angle %= 360;
    p.size = p.size.min(100);
    p.saturation = p.saturation.min(100);
    p.tail = p.tail.min(100);
    p.cool_temp = p.cool_temp.clamp(20, 90);
    p.hot_temp = p.hot_temp.clamp(30, 100).max(p.cool_temp);
    p.display = p.display.clamp(1, 16);
    p.sensitivity = p.sensitivity.min(100);
    p.hue_shift %= 360;
    p.floor = p.floor.min(100);
    if p.colors.len() > MAX_SCENE_COLORS {
        p.colors.truncate(MAX_SCENE_COLORS);
    }
}

fn normalize_layer_stack(stack: &mut LayerStack) {
    stack.master_speed = stack.master_speed.clamp(10, 200);
    if stack.layers.len() > MAX_PRESET_STUDIO_LAYERS {
        stack.layers.truncate(MAX_PRESET_STUDIO_LAYERS);
    }
    let mut max_id = 0u64;
    for layer in &mut stack.layers {
        layer.opacity = layer.opacity.min(100);
        layer.speed = layer.speed.min(100);
        layer.angle %= 360;
        layer.scale = layer.scale.min(100);
        layer.react = layer.react.min(100);
        max_id = max_id.max(layer.id);
    }
    stack.next_id = stack.next_id.max(max_id.saturating_add(1));
}

pub(crate) fn preset_id_from_name(name: &str) -> String {
    let slug = slugify_id(name, "");
    if !slug.is_empty() {
        slug
    } else {
        format!("preset-{:016x}", fnv1a_64(name.trim().as_bytes()))
    }
}

pub fn is_builtin_preset(id: &str) -> bool {
    matches!(id, "silent" | "balanced" | "gaming" | "night" | "heatmap")
}

/// Shared validation for the Lighting editor and engine. An exact profile name
/// can be deliberately updated, including a migrated profile with a legacy ID.
/// A slug collision alone must never replace a different profile.
pub fn preset_save_target<'a>(
    presets: &'a [Preset],
    name: &str,
) -> Result<Option<&'a str>, &'static str> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a profile name.");
    }
    let mut matching = presets.iter().filter(|p| p.name.eq_ignore_ascii_case(name));
    if let Some(existing) = matching.next() {
        if is_builtin_preset(&existing.id) {
            return Err("Built-in profile. Choose a different name.");
        }
        if matching.next().is_some() || presets.iter().filter(|p| p.id == existing.id).count() > 1 {
            return Err("Multiple profiles match. Choose a unique name.");
        }
        return Ok(Some(&existing.id));
    }
    let id = preset_id_from_name(name);
    if is_builtin_preset(&id) || presets.iter().any(|p| p.id == id) {
        return Err("Too close to another profile. Choose a different name.");
    }
    if presets.len() >= MAX_CONFIG_PRESETS {
        return Err("Profile limit reached. Replace or delete a profile.");
    }
    Ok(None)
}

impl Preset {
    /// Clamps imported or hand-edited preset fields into valid runtime bounds.
    pub fn normalize(&mut self) {
        self.name = self.name.trim().to_string();
        self.id = self.id.trim().to_string();
        if self.id.is_empty() {
            self.id = preset_id_from_name(&self.name);
        }
        self.brightness = self.brightness.min(100);
        normalize_scene_params(&mut self.params);
        if let Some(stack) = &mut self.studio_stack {
            normalize_layer_stack(stack);
        }
        for ov in self.zone_overrides.values_mut() {
            normalize_scene_params(&mut ov.params);
            if let Some(stack) = &mut ov.studio_stack {
                normalize_layer_stack(stack);
            }
        }
    }
}

/// Export a preset as formatted JSON for sharing / backup.
pub fn export_preset_json(preset: &Preset) -> Result<String> {
    serde_json::to_string_pretty(preset).context("serialize preset to JSON")
}

/// Import a preset from JSON (supports native `Preset` JSON and Python Airglow `airglow_profile: 1` JSON).
pub fn import_preset_json(raw: &str) -> Result<Preset> {
    if let Ok(mut preset) = serde_json::from_str::<Preset>(raw) {
        preset.normalize();
        return Ok(preset);
    }
    let val: serde_json::Value = serde_json::from_str(raw).context("parse preset JSON")?;
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("preset JSON missing 'name'")?
        .to_string();
    let id = val
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| preset_id_from_name(&name));
    let lighting = val.get("lighting").unwrap_or(&val);
    let effect_str = lighting
        .get("effect")
        .and_then(|v| v.as_str())
        .unwrap_or("solid");
    let effect = parse_effect_id(effect_str);
    let brightness = lighting
        .get("brightness")
        .and_then(parse_json_u64)
        .unwrap_or(100)
        .min(100) as u8;
    let params = lighting
        .get("params")
        .map(parse_python_scene_params)
        .unwrap_or_default();
    let fan_curve = val
        .get("fan_curve")
        .and_then(|v| v.as_str())
        .unwrap_or("balanced")
        .to_string();
    let description = val
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let mut preset = Preset {
        id,
        name,
        description,
        effect,
        params,
        brightness,
        fan_curve,
        studio_stack: None,
        zone_overrides: BTreeMap::new(),
    };
    preset.normalize();
    Ok(preset)
}

pub fn parse_effect_id(s: &str) -> EffectId {
    match s.trim().to_ascii_lowercase().as_str() {
        "solid" => EffectId::Solid,
        "breathing" => EffectId::Breathing,
        "cycle" => EffectId::Cycle,
        "rainbow" => EffectId::Rainbow,
        "gradient" => EffectId::Gradient,
        "comet" => EffectId::Comet,
        "aurora" => EffectId::Aurora,
        "fireflyswarm" | "firefly_swarm" | "firefly-swarm" | "firefly" => EffectId::FireflySwarm,
        "celestialodyssey" | "celestial_odyssey" | "celestial-odyssey" | "celestial"
        | "odyssey" => EffectId::CelestialOdyssey,
        "abyssalreef" | "abyssal_reef" | "abyssal-reef" | "abyssal" => EffectId::AbyssalReef,
        "tempestnocturne" | "tempest_nocturne" | "tempest-nocturne" | "tempest" => {
            EffectId::TempestNocturne
        }
        "solargenesis" | "solar_genesis" | "solar-genesis" | "solar" => EffectId::SolarGenesis,
        "meteorshower" | "meteor_shower" | "meteor-shower" | "meteor" => EffectId::MeteorShower,
        "heatmap" | "heat_map" | "heat-map" => EffectId::Heatmap,
        "temperature" => EffectId::Temperature,
        "screen" => EffectId::Screen,
        "spectrum" => EffectId::Spectrum,
        "pulse" => EffectId::Pulse,
        "off" => EffectId::Off,
        s if s.starts_with("fx:") || s == "studio" => EffectId::Studio,
        _ => EffectId::Solid,
    }
}

pub fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    parse_hex_rgb(s)
}

/// Parses a hex RGB color string such as `"#f48fb1"`, `"f48fb1"`, `"#F48FB1"`, or 3-digit `"#f8b"`.
pub fn parse_hex_rgb(input: &str) -> Option<[u8; 3]> {
    let trimmed = input.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    // Byte slicing below is only valid for ASCII (a 3-byte "ö1" would split a character).
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b])
        }
        3 => {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()?;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()?;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()?;
            Some([r * 17, g * 17, b * 17])
        }
        _ => None,
    }
}

/// Formats an RGB triple as an uppercase `#RRGGBB` string (e.g. `"#F48FB1"`).
pub fn format_hex_rgb(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

fn parse_json_u64(v: &serde_json::Value) -> Option<u64> {
    if let Some(u) = v.as_u64() {
        return Some(u);
    }
    if let Some(i) = v.as_i64() {
        return Some(i.max(0) as u64);
    }
    v.as_f64()
        .filter(|f| f.is_finite())
        .map(|f| f.max(0.0).round().min(u64::MAX as f64) as u64)
}

fn parse_json_deg(v: &serde_json::Value) -> Option<u16> {
    if let Some(u) = v.as_u64() {
        return Some((u % 360) as u16);
    }
    if let Some(i) = v.as_i64() {
        return Some(i.rem_euclid(360) as u16);
    }
    v.as_f64()
        .filter(|f| f.is_finite())
        .map(|f| f.round().rem_euclid(360.0) as u16)
}

pub fn parse_python_scene_params(val: &serde_json::Value) -> SceneParams {
    let mut p = SceneParams::default();
    if let Some(obj) = val.as_object() {
        if let Some(c) = obj
            .get("color")
            .or_else(|| obj.get("cool"))
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
        {
            p.color = c;
        }
        if let Some(c) = obj
            .get("background")
            .or_else(|| obj.get("secondary"))
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
        {
            p.secondary = c;
        }
        if let Some(c) = obj
            .get("hot")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
        {
            p.hot_color = c;
        }
        if let Some(arr) = obj.get("colors").and_then(|v| v.as_array()) {
            let parsed: Vec<[u8; 3]> = arr
                .iter()
                .filter_map(|v| v.as_str().and_then(parse_hex_color))
                .collect();
            if parsed.len() >= 2 {
                p.colors = parsed;
            }
        }
        if let Some(v) = obj.get("speed").and_then(parse_json_u64) {
            p.speed = v.min(100) as u8;
        }
        if let Some(v) = obj.get("angle").and_then(parse_json_deg) {
            p.angle = v;
        }
        if let Some(v) = obj.get("size").and_then(parse_json_u64) {
            p.size = v.min(100) as u8;
        }
        if let Some(v) = obj.get("saturation").and_then(parse_json_u64) {
            p.saturation = v.min(100) as u8;
        }
        if let Some(v) = obj.get("tail").and_then(parse_json_u64) {
            p.tail = v.min(100) as u8;
        }
        if let Some(v) = obj.get("reverse").and_then(|v| v.as_bool()) {
            p.reverse = v;
        }
        if let Some(v) = obj.get("mirror").and_then(|v| v.as_bool()) {
            p.mirror = v;
        }
        if let Some(v) = obj
            .get("low")
            .or_else(|| obj.get("cool_temp"))
            .and_then(parse_json_u64)
        {
            p.cool_temp = v.clamp(20, 90) as u8;
        }
        if let Some(v) = obj
            .get("high")
            .or_else(|| obj.get("hot_temp"))
            .and_then(parse_json_u64)
        {
            p.hot_temp = v.clamp(30, 100) as u8;
        }
        if let Some(v) = obj.get("sensitivity").and_then(parse_json_u64) {
            p.sensitivity = v.min(100) as u8;
        }
        if let Some(v) = obj
            .get("hue")
            .or_else(|| obj.get("hue_shift"))
            .and_then(parse_json_deg)
        {
            p.hue_shift = v;
        }
        if let Some(v) = obj.get("floor").and_then(parse_json_u64) {
            p.floor = v.min(100) as u8;
        }
        if let Some(src) = obj.get("source").and_then(|v| v.as_str()) {
            p.temp_source = match src.to_ascii_lowercase().as_str() {
                "cpu" => TempSource::Cpu,
                "gpu" => TempSource::Gpu,
                "liquid" => TempSource::Liquid,
                _ => TempSource::Max,
            };
        }
    }
    normalize_scene_params(&mut p);
    p
}

fn default_true() -> bool {
    true
}

fn default_ui_fps_cap() -> u8 {
    30
}

fn default_pulse_window_mins() -> u8 {
    5
}

fn default_header_pins() -> Vec<String> {
    vec!["cpu_temp".to_string(), "gpu_temp".to_string()]
}

fn default_fan_hysteresis_c() -> f32 {
    2.0
}

fn default_fan_min_duty() -> u8 {
    MIN_FAN_DUTY
}

/// Curated accent swatches that work across all 13 Airglow designs.
pub const ACCENT_SWATCHES: &[(&str, [u8; 3])] = &[
    ("Rose pink", [0xf4, 0x8f, 0xb1]),
    ("Cherry", [0xff, 0x5c, 0x8a]),
    ("Apricot", [0xff, 0xc3, 0x8b]),
    ("Lavender", [0xc5, 0x9b, 0xff]),
    ("Mint", [0x7c, 0xe8, 0xc8]),
    ("Coral", [0xff, 0x8a, 0x75]),
    ("Sky", [0x6b, 0xcb, 0xf7]),
    ("Gold", [0xff, 0xd1, 0x66]),
];

/// How much the interface animates. `System` follows Windows' "Animation effects" switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MotionPref {
    #[default]
    System,
    Full,
    Reduced,
    Off,
}

impl MotionPref {
    pub const ALL: [MotionPref; 4] = [Self::System, Self::Full, Self::Reduced, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => if cfg!(windows) { "Match Windows" } else { "Default" },
            Self::Full => "Full",
            Self::Reduced => "Reduced",
            Self::Off => "Off",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RigStyle {
    #[default]
    Living,
    Architectural,
    Minimal,
}

impl RigStyle {
    pub const ALL: [RigStyle; 3] = [Self::Living, Self::Architectural, Self::Minimal];

    pub fn label(self) -> &'static str {
        match self {
            Self::Living => "Living",
            Self::Architectural => "Architectural",
            Self::Minimal => "Minimal",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Living => "Glass chassis, live AIO temp screen, VRM pulses & soft bloom.",
            Self::Architectural => "Precision drafting blueprint with crisp technical dimensions.",
            Self::Minimal => "Clean distraction-free LED array and fan silhouettes.",
        }
    }
}

pub const UI_SCALE_PRESETS: &[(u16, &str)] = &[
    (0, "Auto"),
    (100, "100%"),
    (115, "115%"),
    (125, "125%"),
    (140, "140%"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppearanceConfig {
    #[serde(default)]
    pub chapters_dark: bool,
    #[serde(default)]
    pub accent_override: Option<[u8; 3]>,
    #[serde(default)]
    pub rig_style: RigStyle,
    #[serde(default = "default_true")]
    pub airflow_lines: bool,
    #[serde(default = "default_true")]
    pub spinning_fans: bool,
    #[serde(default = "default_true")]
    pub ambient_bloom: bool,
    #[serde(default = "default_true")]
    pub firefly_particles: bool,
    #[serde(default = "default_true")]
    pub overview_stage_animated: bool,
    #[serde(default)]
    pub compact_density: bool,
    #[serde(default)]
    pub ui_scale_pct: u16,
    #[serde(default = "default_ui_fps_cap")]
    pub ui_fps_cap: u8,
    #[serde(default = "default_pulse_window_mins")]
    pub pulse_window_mins: u8,
    #[serde(default)]
    pub hidden_overview_tiles: Vec<String>,
    #[serde(default = "default_header_pins")]
    pub header_pins: Vec<String>,
    /// User pinned the navigation sidebar to its icon-only rail (it also folds automatically
    /// in narrow windows).
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Interface motion (page transitions, chart animations, living backdrop).
    #[serde(default)]
    pub motion: MotionPref,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            chapters_dark: false,
            accent_override: None,
            rig_style: RigStyle::Living,
            airflow_lines: true,
            spinning_fans: true,
            ambient_bloom: true,
            firefly_particles: true,
            overview_stage_animated: true,
            compact_density: false,
            ui_scale_pct: 0,
            ui_fps_cap: 30,
            pulse_window_mins: 5,
            hidden_overview_tiles: Vec::new(),
            header_pins: default_header_pins(),
            sidebar_collapsed: false,
            motion: MotionPref::System,
        }
    }
}

impl AppearanceConfig {
    pub const UI_SCALE_PRESETS: &'static [(u16, &'static str)] = UI_SCALE_PRESETS;

    pub fn normalize(&mut self) {
        self.ui_fps_cap = match self.ui_fps_cap {
            0..=22 => 15,
            23..=45 => 30,
            _ => 60,
        };
        self.pulse_window_mins = match self.pulse_window_mins {
            0..=2 => 1,
            3..=7 => 5,
            _ => 10,
        };
        if self.ui_scale_pct != 0 {
            self.ui_scale_pct = self.ui_scale_pct.clamp(85, 150);
        }
    }

    pub fn normalized(mut self) -> Self {
        self.normalize();
        self
    }

    pub fn resolve_scale_factor(&self, approx_physical_width: f32) -> f32 {
        if self.ui_scale_pct > 0 {
            (self.ui_scale_pct as f32 / 100.0).clamp(0.85, 1.50)
        } else if approx_physical_width >= 3250.0 {
            1.50
        } else if approx_physical_width >= 2200.0 {
            1.25
        } else {
            1.0
        }
    }

    /// Resolves Airglow's additional UI scale factor while respecting the OS DPI scale factor.
    ///
    /// `iced_winit` multiplies the window's OS DPI scale (`window.scale_factor()`) by the app's
    /// scale factor. When Windows DPI scaling is already active (`os_dpi > 1.05`, e.g. 125% or
    /// 150% on a 1080p/1440p/4K display), Auto mode stays at `1.0` to avoid double-scaling
    /// (such as 1.5 × 1.25 = 187.5%). Manual presets (`ui_scale_pct > 0`) always take precedence.
    pub fn resolve_scale_factor_for_os_dpi(&self, os_logical_width: f32, os_dpi: f32) -> f32 {
        if self.ui_scale_pct > 0 {
            (self.ui_scale_pct as f32 / 100.0).clamp(0.85, 1.50)
        } else if os_dpi.is_finite() && os_dpi > 1.05 {
            1.0
        } else {
            self.resolve_scale_factor(os_logical_width)
        }
    }

    pub fn is_tile_visible(&self, tile_id: &str) -> bool {
        !self.hidden_overview_tiles.iter().any(|t| t == tile_id)
    }

    pub fn is_header_pinned(&self, sensor_id: &str) -> bool {
        self.header_pins.iter().any(|p| p == sensor_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLook {
    #[serde(default)]
    pub chapters_dark: bool,
    pub id: String,
    pub name: String,
    pub design: DesignId,
    #[serde(default)]
    pub accent_override: Option<[u8; 3]>,
    #[serde(default)]
    pub rig_style: RigStyle,
    #[serde(default = "default_true")]
    pub firefly_particles: bool,
}

pub fn default_saved_looks() -> Vec<SavedLook> {
    vec![
        SavedLook {
            chapters_dark: false,
            id: "firefly-pink".to_string(),
            name: "Firefly Pink".to_string(),
            design: DesignId::Firefly,
            accent_override: Some([0xf4, 0x8f, 0xb1]),
            rig_style: RigStyle::Living,
            firefly_particles: true,
        },
        SavedLook {
            chapters_dark: false,
            id: "firefly-classic".to_string(),
            name: "Firefly Classic".to_string(),
            design: DesignId::Firefly,
            accent_override: None,
            rig_style: RigStyle::Living,
            firefly_particles: true,
        },
        SavedLook {
            chapters_dark: false,
            id: "midnight-blueprint".to_string(),
            name: "Midnight Blueprint".to_string(),
            design: DesignId::Midnight,
            accent_override: Some([0x6b, 0xcb, 0xf7]),
            rig_style: RigStyle::Architectural,
            firefly_particles: false,
        },
        SavedLook {
            chapters_dark: false,
            id: "kiln-ember".to_string(),
            name: "Kiln Ember".to_string(),
            design: DesignId::Kiln,
            accent_override: Some([0xff, 0x8a, 0x75]),
            rig_style: RigStyle::Living,
            firefly_particles: true,
        },
    ]
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    pub design: DesignId,
    pub lhm_url: String,
    pub openrgb_enabled: bool,
    pub openrgb_host: String,
    pub openrgb_port: u16,
    pub temp_source: TempSource,
    #[serde(default)]
    pub temp_unit: TempUnit,
    pub fan_failsafe_duty: u8,
    pub fan_max_step: u8,
    #[serde(default = "default_fan_hysteresis_c")]
    pub fan_hysteresis_c: f32,
    #[serde(default = "default_fan_min_duty")]
    pub fan_min_duty: u8,
    pub energy_price_eur_kwh: f32,
    pub demo_mode: bool,
    pub lights_off_on_sleep: bool,
    #[serde(default)]
    pub lights_off_on_lock: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default = "default_true")]
    pub minimize_to_tray_on_close: bool,
    #[serde(default = "default_global_hotkeys")]
    pub global_hotkeys_enabled: bool,
    #[serde(default = "default_true")]
    pub ipc_enabled: bool,
}

fn default_global_hotkeys() -> bool {
    cfg!(windows)
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            design: DesignId::default(),
            // Linux reads hwmon directly unless the user supplies a remote sensor endpoint.
            lhm_url: if cfg!(target_os = "linux") {
                String::new()
            } else {
                "http://127.0.0.1:8085".to_string()
            },
            openrgb_enabled: true,
            openrgb_host: "127.0.0.1".to_string(),
            openrgb_port: 6742,
            temp_source: TempSource::Max,
            temp_unit: TempUnit::C,
            fan_failsafe_duty: 30,
            fan_max_step: 5,
            fan_hysteresis_c: 2.0,
            fan_min_duty: MIN_FAN_DUTY,
            energy_price_eur_kwh: 0.3797,
            // Missing temperatures and RPMs must stay missing unless the user opts in.
            demo_mode: false,
            lights_off_on_sleep: true,
            lights_off_on_lock: false,
            start_with_windows: false,
            minimize_to_tray_on_close: true,
            global_hotkeys_enabled: default_global_hotkeys(),
            ipc_enabled: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

impl UpdateChannel {
    pub const ALL: [UpdateChannel; 2] = [Self::Stable, Self::Beta];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Beta => "Beta",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TileStyle {
    #[default]
    Auto,
    Number,
    Gauge,
    Graph,
    Bar,
}

impl TileStyle {
    pub const ALL: [TileStyle; 5] = [
        Self::Auto,
        Self::Number,
        Self::Gauge,
        Self::Graph,
        Self::Bar,
    ];

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Number,
            Self::Number => Self::Gauge,
            Self::Gauge => Self::Graph,
            Self::Graph => Self::Bar,
            Self::Bar => Self::Auto,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Instrument",
            Self::Number => "Number",
            Self::Gauge => "Gauge",
            Self::Graph => "Graph",
            Self::Bar => "Bar",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OverviewTileKind {
    Lighting,
    Profiles,
    Temperatures,
    FanCurve,
    Fans,
    Hardware,
    DeskDisplay,
    Lookbook,
    CpuTemp,
    GpuTemp,
    GpuHotspot,
    LiquidTemp,
    CpuLoad,
    GpuLoad,
    RamUsage,
    DriveTemp,
    PowerDraw,
    CostEfficiency,
    NetDown,
    NetUp,
    CustomSensor {
        sensor_id: String,
        label: String,
        unit: String,
    },
}

impl OverviewTileKind {
    pub const BUILTIN_CONTROLS: &'static [Self] = &[
        Self::Lighting,
        Self::Profiles,
        Self::Fans,
        Self::Temperatures,
        Self::FanCurve,
        Self::Hardware,
        Self::DeskDisplay,
        Self::Lookbook,
    ];

    pub const BUILTIN_SENSORS: &'static [Self] = &[
        Self::CpuTemp,
        Self::GpuTemp,
        Self::GpuHotspot,
        Self::LiquidTemp,
        Self::CpuLoad,
        Self::GpuLoad,
        Self::RamUsage,
        Self::DriveTemp,
        Self::PowerDraw,
        Self::CostEfficiency,
        Self::NetDown,
        Self::NetUp,
    ];

    pub const fn builtin_controls_slice() -> &'static [Self] {
        Self::BUILTIN_CONTROLS
    }

    pub const fn builtin_sensors_slice() -> &'static [Self] {
        Self::BUILTIN_SENSORS
    }

    pub fn builtin_controls() -> Vec<Self> {
        Self::BUILTIN_CONTROLS.to_vec()
    }

    pub fn builtin_sensors() -> Vec<Self> {
        Self::BUILTIN_SENSORS.to_vec()
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Lighting => "Living rig",
            Self::Profiles => "Profiles",
            Self::Fans => "Case fans",
            Self::Temperatures => "Temperatures & fans",
            Self::FanCurve => "Fan curve",
            Self::Hardware => "Hardware status",
            Self::DeskDisplay => "Desk display",
            Self::Lookbook => "Lookbook",
            Self::CpuTemp => "CPU temperature",
            Self::GpuTemp => "GPU temperature",
            Self::GpuHotspot => "GPU hotspot",
            Self::LiquidTemp => "Liquid temperature",
            Self::CpuLoad => "CPU load",
            Self::GpuLoad => "GPU load",
            Self::RamUsage => "Memory in use",
            Self::DriveTemp => "Drive temperature",
            Self::PowerDraw => "Power draw",
            Self::CostEfficiency => "Energy cost",
            Self::NetDown => "Download",
            Self::NetUp => "Upload",
            Self::CustomSensor {
                sensor_id, label, ..
            } => {
                let trimmed = label.trim();
                if !trimmed.is_empty() {
                    trimmed
                } else {
                    sensor_id.as_str()
                }
            }
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::Lighting => "Live rig stage with quick brightness, power, and expand controls.",
            Self::Profiles => "One-click lighting and cooling profiles with live trial preview.",
            Self::Fans => "Live cooling curve selector, fan RPM telemetry, and duty readout.",
            Self::Temperatures => "CPU and GPU temperatures, recent peaks and fan speeds.",
            Self::FanCurve => "Edit the cooling curve, follow the target and switch presets.",
            Self::Hardware => "USB controllers, OpenRGB and hardware sensor status.",
            Self::DeskDisplay => "Ambient desk clock, focus timer, and compact mini-mode launcher.",
            Self::Lookbook => "Curated lighting harmonies and favorite effects at a glance.",
            Self::CpuTemp => "Processor package temperature and recent thermal trend.",
            Self::GpuTemp => "Graphics core temperature and recent thermal trend.",
            Self::GpuHotspot => "Graphics hotspot peak temperature readout.",
            Self::LiquidTemp => "AIO coolant temperature readout.",
            Self::CpuLoad => "Processor utilization percentage.",
            Self::GpuLoad => "Graphics card utilization percentage.",
            Self::RamUsage => "System memory usage and capacity.",
            Self::DriveTemp => "Primary NVMe / SSD thermal reading.",
            Self::PowerDraw => "Combined CPU and GPU package power draw in watts.",
            Self::CostEfficiency => "Estimated hourly electricity cost from live wattage.",
            Self::NetDown => "Network download throughput.",
            Self::NetUp => "Network upload throughput.",
            Self::CustomSensor { .. } => "Pinned live LibreHardwareMonitor sensor tile.",
        }
    }

    pub fn category(&self) -> &'static str {
        match self {
            Self::Lighting
            | Self::Profiles
            | Self::Temperatures
            | Self::FanCurve
            | Self::Fans
            | Self::Hardware
            | Self::DeskDisplay
            | Self::Lookbook => "Controls",
            Self::CustomSensor { .. } => "Live Sensors",
            _ => "Sensors",
        }
    }

    pub fn default_span(&self) -> u8 {
        match self {
            Self::Lighting
            | Self::Profiles
            | Self::Temperatures
            | Self::FanCurve
            | Self::PowerDraw
            | Self::DeskDisplay
            | Self::Lookbook
            | Self::Hardware
            | Self::CostEfficiency => 2,
            Self::CpuTemp
            | Self::GpuTemp
            | Self::CpuLoad
            | Self::GpuLoad
            | Self::Fans
            | Self::RamUsage
            | Self::DriveTemp
            | Self::NetDown
            | Self::NetUp
            | Self::GpuHotspot
            | Self::LiquidTemp
            | Self::CustomSensor { .. } => 1,
        }
    }

    pub fn default_rows(&self) -> u8 {
        match self {
            Self::Lighting | Self::Temperatures | Self::FanCurve => 2,
            _ => 1,
        }
    }

    pub fn default_tall(&self) -> bool {
        self.default_rows() >= 2
    }

    pub fn is_sensor(&self) -> bool {
        !matches!(
            self,
            Self::Lighting
                | Self::Profiles
                | Self::Temperatures
                | Self::FanCurve
                | Self::Fans
                | Self::Hardware
                | Self::DeskDisplay
                | Self::Lookbook
        )
    }

    fn id_prefix(&self) -> &'static str {
        match self {
            Self::Lighting => "lighting",
            Self::Profiles => "profiles",
            Self::Fans => "fans",
            Self::Temperatures => "temperatures",
            Self::FanCurve => "fan-curve",
            Self::Hardware => "hardware",
            Self::DeskDisplay => "desk-display",
            Self::Lookbook => "lookbook",
            Self::CpuTemp => "cpu-temp",
            Self::GpuTemp => "gpu-temp",
            Self::GpuHotspot => "gpu-hotspot",
            Self::LiquidTemp => "liquid-temp",
            Self::CpuLoad => "cpu-load",
            Self::GpuLoad => "gpu-load",
            Self::RamUsage => "ram-usage",
            Self::DriveTemp => "drive-temp",
            Self::PowerDraw => "power-draw",
            Self::CostEfficiency => "cost",
            Self::NetDown => "net-down",
            Self::NetUp => "net-up",
            Self::CustomSensor { .. } => "sensor",
        }
    }
}

fn default_tile_span() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "OverviewTileSerde")]
pub struct OverviewTile {
    pub id: String,
    pub kind: OverviewTileKind,
    #[serde(default = "default_tile_span")]
    pub span: u8,
    #[serde(default)]
    pub rows: u8,
    #[serde(default)]
    pub tall: bool,
    #[serde(default)]
    pub style: TileStyle,
    #[serde(default)]
    pub accent: Option<[u8; 3]>,
}

#[derive(Deserialize)]
struct OverviewTileSerde {
    id: String,
    kind: OverviewTileKind,
    #[serde(default = "default_tile_span")]
    span: u8,
    #[serde(default)]
    rows: u8,
    #[serde(default)]
    tall: bool,
    #[serde(default)]
    style: TileStyle,
    #[serde(default)]
    accent: Option<[u8; 3]>,
}

impl From<OverviewTileSerde> for OverviewTile {
    fn from(raw: OverviewTileSerde) -> Self {
        let rows = if raw.rows == 0 {
            if raw.tall { 2 } else { 1 }
        } else {
            raw.rows.clamp(1, 3)
        };
        let tall = rows >= 2;
        Self {
            id: raw.id,
            kind: raw.kind,
            span: raw.span.clamp(1, 4),
            rows,
            tall,
            style: raw.style,
            accent: raw.accent,
        }
    }
}

impl OverviewTile {
    pub fn new(id: impl Into<String>, kind: OverviewTileKind) -> Self {
        let span = kind.default_span();
        let rows = kind.default_rows().clamp(1, 3);
        let tall = rows >= 2;
        Self {
            id: id.into(),
            kind,
            span,
            rows,
            tall,
            style: TileStyle::Auto,
            accent: None,
        }
    }

    pub fn with_dims(
        id: impl Into<String>,
        kind: OverviewTileKind,
        span: u8,
        rows: u8,
        style: TileStyle,
    ) -> Self {
        let clamped_rows = rows.clamp(1, 3);
        Self {
            id: id.into(),
            kind,
            span: span.clamp(1, 4),
            rows: clamped_rows,
            tall: clamped_rows >= 2,
            style,
            accent: None,
        }
    }

    fn with_layout(
        id: impl Into<String>,
        kind: OverviewTileKind,
        span: u8,
        tall: bool,
        style: TileStyle,
    ) -> Self {
        Self::with_dims(id, kind, span, if tall { 2 } else { 1 }, style)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "WorkspaceSerde")]
pub struct OverviewWorkspace {
    pub id: String,
    pub name: String,
    /// Remember the reset template independently of the current tiles.
    #[serde(rename = "cooling_template")]
    pub cooling: bool,
    pub tiles: Vec<OverviewTile>,
}

#[derive(Deserialize)]
struct WorkspaceSerde {
    id: String,
    name: String,
    #[serde(default)]
    cooling: bool,
    #[serde(default)]
    cooling_template: Option<bool>,
    #[serde(default)]
    tiles: Vec<OverviewTile>,
}

impl From<WorkspaceSerde> for OverviewWorkspace {
    fn from(raw: WorkspaceSerde) -> Self {
        let mut ws = Self {
            id: raw.id,
            name: raw.name,
            cooling: raw.cooling_template.unwrap_or(raw.cooling),
            tiles: raw.tiles,
        };
        // 4.0 drew these above the grid. Only migrate the old flag, so removing
        // either tile (or clearing the workspace) survives a save and reload.
        if raw.cooling && raw.cooling_template.is_none() {
            ws.prepend_cooling_tiles();
        }
        ws
    }
}

impl OverviewWorkspace {
    fn prepend_cooling_tiles(&mut self) {
        let slots = MAX_WORKSPACE_TILES.saturating_sub(self.tiles.len());
        self.tiles.splice(
            0..0,
            [
                OverviewTile::new("temperatures-1", OverviewTileKind::Temperatures),
                OverviewTile::new("fan-curve-1", OverviewTileKind::FanCurve),
            ]
            .into_iter()
            .take(slots),
        );
    }

    pub fn shows(&self, kind: &OverviewTileKind) -> bool {
        use OverviewTileKind as Kind;
        self.tiles.iter().any(|tile| {
            &tile.kind == kind
                || (tile.kind == Kind::Temperatures
                    && matches!(kind, Kind::CpuTemp | Kind::GpuTemp | Kind::Fans))
        })
    }

    pub fn can_add_tile(&self) -> bool {
        self.tiles.len() < PINNED_TILE_LIMIT
    }

    pub fn tile_limit_message() -> String {
        format!("Limit of {PINNED_TILE_LIMIT} tiles. Remove a tile or switch workspaces.")
    }

    pub fn default_workspace() -> Self {
        Self {
            id: "default".to_string(),
            name: "My workspace".to_string(),
            cooling: false,
            tiles: vec![
                OverviewTile::with_dims(
                    "lighting-1",
                    OverviewTileKind::Lighting,
                    2,
                    2,
                    TileStyle::Auto,
                ),
                OverviewTile::with_dims(
                    "cpu-temp-1",
                    OverviewTileKind::CpuTemp,
                    1,
                    1,
                    TileStyle::Number,
                ),
                OverviewTile::with_dims(
                    "gpu-temp-1",
                    OverviewTileKind::GpuTemp,
                    1,
                    1,
                    TileStyle::Number,
                ),
                OverviewTile::with_dims(
                    "cpu-load-1",
                    OverviewTileKind::CpuLoad,
                    1,
                    1,
                    TileStyle::Gauge,
                ),
                OverviewTile::with_dims(
                    "gpu-load-1",
                    OverviewTileKind::GpuLoad,
                    1,
                    1,
                    TileStyle::Gauge,
                ),
                OverviewTile::with_dims(
                    "profiles-1",
                    OverviewTileKind::Profiles,
                    2,
                    1,
                    TileStyle::Auto,
                ),
                OverviewTile::with_dims(
                    "power-draw-1",
                    OverviewTileKind::PowerDraw,
                    2,
                    1,
                    TileStyle::Auto,
                ),
                OverviewTile::with_dims(
                    "fans-1",
                    OverviewTileKind::Fans,
                    1,
                    1,
                    TileStyle::Auto,
                ),
                OverviewTile::with_dims(
                    "ram-usage-1",
                    OverviewTileKind::RamUsage,
                    1,
                    1,
                    TileStyle::Bar,
                ),
                OverviewTile::with_dims(
                    "drive-temp-1",
                    OverviewTileKind::DriveTemp,
                    1,
                    1,
                    TileStyle::Number,
                ),
                OverviewTile::with_dims(
                    "net-down-1",
                    OverviewTileKind::NetDown,
                    1,
                    1,
                    TileStyle::Number,
                ),
            ],
        }
    }

    /// Returns a cached slice of built-in starter workspace templates without reallocating.
    pub fn starter_templates_slice() -> &'static [Self] {
        static TEMPLATES: OnceLock<Vec<OverviewWorkspace>> = OnceLock::new();
        TEMPLATES
            .get_or_init(Self::build_starter_templates)
            .as_slice()
    }

    pub fn starter_templates() -> Vec<Self> {
        Self::starter_templates_slice().to_vec()
    }

    fn cooling_workspace() -> Self {
        use OverviewTileKind as Kind;
        let mut ws = Self::default_workspace();
        ws.id = "chapters-cooling".into();
        ws.name = "Cooling".into();
        ws.cooling = true;
        ws.tiles.retain(|tile| {
            !matches!(tile.kind, Kind::CpuTemp | Kind::GpuTemp | Kind::Fans | Kind::NetDown)
        });
        ws.tiles.sort_by_key(|tile| match tile.kind {
            Kind::Lighting => 0,
            Kind::PowerDraw => 1,
            Kind::CpuLoad => 2,
            Kind::GpuLoad => 3,
            Kind::Profiles => 4,
            Kind::RamUsage => 5,
            Kind::DriveTemp => 6,
            _ => 7,
        });
        ws.prepend_cooling_tiles();
        ws
    }

    fn build_starter_templates() -> Vec<Self> {
        vec![
            Self {
                id: "gaming".to_string(),
                cooling: false,
                name: "Gaming".to_string(),
                tiles: vec![
                    OverviewTile::with_layout(
                        "lighting-1",
                        OverviewTileKind::Lighting,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "profiles-1",
                        OverviewTileKind::Profiles,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "gpu-temp-1",
                        OverviewTileKind::GpuTemp,
                        1,
                        false,
                        TileStyle::Gauge,
                    ),
                    OverviewTile::with_layout(
                        "gpu-hotspot-1",
                        OverviewTileKind::GpuHotspot,
                        1,
                        false,
                        TileStyle::Number,
                    ),
                    OverviewTile::with_layout(
                        "gpu-load-1",
                        OverviewTileKind::GpuLoad,
                        1,
                        false,
                        TileStyle::Bar,
                    ),
                    OverviewTile::with_layout(
                        "cpu-temp-1",
                        OverviewTileKind::CpuTemp,
                        1,
                        false,
                        TileStyle::Gauge,
                    ),
                    OverviewTile::with_layout(
                        "fans-1",
                        OverviewTileKind::Fans,
                        2,
                        false,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "power-draw-1",
                        OverviewTileKind::PowerDraw,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                    OverviewTile::with_layout(
                        "net-down-1",
                        OverviewTileKind::NetDown,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                ],
            },
            Self {
                id: "quiet-studio".to_string(),
                cooling: false,
                name: "Quiet Studio".to_string(),
                tiles: vec![
                    OverviewTile::with_layout(
                        "lighting-1",
                        OverviewTileKind::Lighting,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "desk-display-1",
                        OverviewTileKind::DeskDisplay,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "lookbook-1",
                        OverviewTileKind::Lookbook,
                        2,
                        false,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "fans-1",
                        OverviewTileKind::Fans,
                        2,
                        false,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "cpu-temp-1",
                        OverviewTileKind::CpuTemp,
                        1,
                        false,
                        TileStyle::Number,
                    ),
                    OverviewTile::with_layout(
                        "gpu-temp-1",
                        OverviewTileKind::GpuTemp,
                        1,
                        false,
                        TileStyle::Number,
                    ),
                    OverviewTile::with_layout(
                        "power-draw-1",
                        OverviewTileKind::PowerDraw,
                        1,
                        false,
                        TileStyle::Number,
                    ),
                    OverviewTile::with_layout(
                        "cost-1",
                        OverviewTileKind::CostEfficiency,
                        1,
                        false,
                        TileStyle::Number,
                    ),
                ],
            },
            Self {
                id: "thermal-lab".to_string(),
                cooling: false,
                name: "Thermal Lab".to_string(),
                tiles: vec![
                    OverviewTile::with_layout(
                        "lighting-1",
                        OverviewTileKind::Lighting,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "fans-1",
                        OverviewTileKind::Fans,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "cpu-temp-1",
                        OverviewTileKind::CpuTemp,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                    OverviewTile::with_layout(
                        "gpu-temp-1",
                        OverviewTileKind::GpuTemp,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                    OverviewTile::with_layout(
                        "gpu-hotspot-1",
                        OverviewTileKind::GpuHotspot,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                    OverviewTile::with_layout(
                        "liquid-temp-1",
                        OverviewTileKind::LiquidTemp,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                    OverviewTile::with_layout(
                        "drive-temp-1",
                        OverviewTileKind::DriveTemp,
                        1,
                        false,
                        TileStyle::Gauge,
                    ),
                    OverviewTile::with_layout(
                        "cpu-load-1",
                        OverviewTileKind::CpuLoad,
                        1,
                        false,
                        TileStyle::Bar,
                    ),
                    OverviewTile::with_layout(
                        "gpu-load-1",
                        OverviewTileKind::GpuLoad,
                        1,
                        false,
                        TileStyle::Bar,
                    ),
                    OverviewTile::with_layout(
                        "power-draw-1",
                        OverviewTileKind::PowerDraw,
                        1,
                        false,
                        TileStyle::Graph,
                    ),
                    OverviewTile::with_layout(
                        "hardware-1",
                        OverviewTileKind::Hardware,
                        2,
                        false,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "ram-usage-1",
                        OverviewTileKind::RamUsage,
                        1,
                        false,
                        TileStyle::Bar,
                    ),
                    OverviewTile::with_layout(
                        "cost-1",
                        OverviewTileKind::CostEfficiency,
                        1,
                        false,
                        TileStyle::Number,
                    ),
                ],
            },
            Self::cooling_workspace(),
        ]
    }
}

fn default_overview_workspaces() -> Vec<OverviewWorkspace> {
    vec![OverviewWorkspace::default_workspace()]
}

fn default_active_workspace_id() -> String {
    "default".to_string()
}

fn slugify_id(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        fallback.to_string()
    } else {
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub last_tab: Option<String>,
}

impl WindowState {
    /// Clamps saved physical window dimensions and drops invalid or wildly off-screen positions in place.
    pub fn normalize_in_place(&mut self) {
        self.width = self
            .width
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(800.0, 3840.0));
        self.height = self
            .height
            .filter(|v| v.is_finite() && *v > 0.0)
            .map(|v| v.clamp(560.0, 2160.0));
        match (self.x, self.y) {
            (Some(x), Some(y)) if (-3840..=7680).contains(&x) && (-2160..=4320).contains(&y) => {}
            _ => {
                self.x = None;
                self.y = None;
            }
        }
        if let Some(ref mut tab) = self.last_tab {
            let trimmed = tab.trim();
            if trimmed.is_empty() {
                self.last_tab = None;
            } else if trimmed.len() != tab.len() || tab.bytes().any(|b| b.is_ascii_uppercase()) {
                *tab = trimmed.to_ascii_lowercase();
            }
        }
    }

    /// Clamps saved physical window dimensions and drops invalid or wildly off-screen positions.
    pub fn normalized(mut self) -> Self {
        self.normalize_in_place();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub settings: AppSettings,
    /// Persist the one-time 4.0 welcome with the next normal settings save.
    #[serde(default)]
    pub chapters_initialized: bool,
    #[serde(default)]
    pub appearance: AppearanceConfig,
    #[serde(default = "default_saved_looks")]
    pub saved_looks: Vec<SavedLook>,
    pub scene: SceneConfig,
    pub active_curve: String,
    pub active_preset: Option<String>,
    pub fan_curves: BTreeMap<String, Vec<CurvePoint>>,
    #[serde(default)]
    pub fan_channels: BTreeMap<String, FanChannelMode>,
    /// Only the active server's assignments are eligible for output. Keys
    /// identify the other servers without retaining their URLs in the file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inactive_fan_channels: BTreeMap<String, BTreeMap<String, FanChannelMode>>,
    pub presets: Vec<Preset>,
    pub zones: Vec<ZoneConfig>,
    /// Confirmed local accessory layouts. Never replay these as device writes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "crate::lighting_setup::read_accessories")]
    pub accessories: BTreeMap<String, crate::lighting_setup::AccessoryLayout>,
    /// Physical case and optional desk. LED positions remain on each zone so manual
    /// adjustments survive a restart and older files keep their original stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc_layout: Option<crate::geometry::PcLayout>,
    /// Optional physical locations for headers whose names don't identify their mounts.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub zone_mounts: BTreeMap<String, crate::geometry::ZoneMount>,
    /// Optional physical hints supplied by OpenRGB for ambiguous model names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub zone_hints: BTreeMap<String, crate::geometry::ZoneMount>,
    /// Hardware zone IDs explicitly removed by the user so automatic background discovery
    /// never respawns them across restarts (cleared on explicit `RediscoverZones`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed_zone_ids: Vec<String>,
    #[serde(default = "default_rules")]
    pub automations: Vec<AutomationRule>,
    #[serde(default)]
    pub automations_paused: bool,
    #[serde(default = "default_studio_effects")]
    pub studio_effects: Vec<SavedStudioEffect>,
    #[serde(default = "default_overview_workspaces")]
    pub overview_workspaces: Vec<OverviewWorkspace>,
    #[serde(default = "default_active_workspace_id")]
    pub active_workspace_id: String,
    #[serde(default)]
    pub update_channel: UpdateChannel,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub fullscreen_fill_width: bool,
    #[serde(default)]
    pub window_state: WindowState,
    /// Names of other RGB apps (as in `ConflictingApp::name`) whose "can fight Airglow"
    /// warning the user dismissed. Matched case-insensitively.
    #[serde(default)]
    pub hidden_conflict_warnings: Vec<String>,
}

/// Trims names and drops empty and case-insensitive duplicate entries, keeping first order.
pub fn normalize_hidden_conflict_warnings(names: &mut Vec<String>) {
    let mut kept: Vec<String> = Vec::with_capacity(names.len());
    for name in names.drain(..) {
        let name = name.trim();
        if name.is_empty() || kept.iter().any(|k| k.eq_ignore_ascii_case(name)) {
            continue;
        }
        kept.push(name.to_string());
    }
    *names = kept;
}

/// Trims zone IDs and drops empty and duplicate entries, preserving first order.
pub fn normalize_dismissed_zone_ids(ids: &mut Vec<String>) {
    let mut kept: Vec<String> = Vec::with_capacity(ids.len());
    for id in ids.drain(..) {
        let id = id.trim();
        if id.is_empty() || kept.iter().any(|k| k == id) {
            continue;
        }
        kept.push(id.to_string());
    }
    *ids = kept;
}

impl AppConfig {
    /// Upgrade the old default appearance without replacing a user's workspace.
    /// Leave other looks, hardware assignments, scenes and curves untouched.
    pub(crate) fn introduce_chapters(&mut self) {
        if self.chapters_initialized {
            return;
        }
        self.chapters_initialized = true;
        if !matches!(self.settings.design, DesignId::Aurora | DesignId::Chapters) {
            return;
        }
        self.settings.design = DesignId::Chapters;
        if !self.can_create_workspace() || self.overview_workspaces.iter().any(|w| w.cooling) {
            return;
        }
        let mut ws = OverviewWorkspace::cooling_workspace();
        let mut suffix = 2;
        while self.overview_workspaces.iter().any(|old| {
            old.id.eq_ignore_ascii_case(&ws.id) || old.name.eq_ignore_ascii_case(&ws.name)
        }) {
            ws.id = format!("chapters-cooling-{suffix}");
            ws.name = format!("Cooling {suffix}");
            suffix += 1;
        }
        self.active_workspace_id = ws.id.clone();
        self.overview_workspaces.insert(0, ws);
    }

    /// An editable example for an empty --preview directory only.
    pub(crate) fn seed_preview_scene(&mut self) {
        self.scene.params.colors = vec![[255, 67, 25], [255, 217, 153]];
        self.scene.params.speed = 22;
        self.scene.params.angle = 24;
        let id = String::from("first-light");
        self.presets.insert(0, Preset {
            id: id.clone(),
            name: "First Light".into(),
            description: "Vermilion to candlelight".into(),
            effect: self.scene.effect,
            params: self.scene.params.clone(),
            brightness: self.scene.brightness,
            fan_curve: self.active_curve.clone(),
            studio_stack: None,
            zone_overrides: BTreeMap::new(),
        });
        self.active_preset = Some(id);
    }

    /// Studio and automation commands can arrive from an older UI snapshot.
    /// Validate again before changing any persisted selection or collection.
    pub fn can_add_automation(&self, action: &Action) -> Result<(), &'static str> {
        if self.automations.len() >= MAX_CONFIG_AUTOMATIONS {
            return Err("Rule limit reached. Delete a rule to add another.");
        }
        match action {
            Action::ApplyPreset { preset } if !self.presets.iter().any(|p| p.id == *preset) => {
                Err("Choose an available profile.")
            }
            Action::FanCurve { curve } if !self.fan_curves.contains_key(curve) => {
                Err("Choose an available fan curve.")
            }
            _ => Ok(()),
        }
    }

    pub(crate) fn add_automation(&mut self, mut rule: AutomationRule) -> Result<(), &'static str> {
        self.can_add_automation(&rule.action)?;
        if let Trigger::AppRunning { exe } = &mut rule.trigger {
            *exe = crate::automations::normalize_exe_name(exe);
            if exe.is_empty() {
                return Err("Enter the process name for the app you want to detect.");
            }
        }
        // The UI's tick and sequence counters both restart with the app.
        let base = rule.id.clone();
        let mut i = 2;
        while self.automations.iter().any(|other| other.id == rule.id) {
            rule.id = format!("{base}-{i}");
            i += 1;
        }
        self.automations.push(rule);
        Ok(())
    }

    pub fn add_studio_layer(&mut self, kind: LayerKind) -> Result<&Layer, &'static str> {
        let stack = &mut self.scene.studio_stack;
        if stack.layers.len() >= MAX_PRESET_STUDIO_LAYERS {
            return Err("Layer limit reached. Remove a layer to add another.");
        }
        let mut id = stack.next_id;
        while stack.layers.iter().any(|layer| layer.id == id) {
            id = id.wrapping_add(1).max(1);
        }
        stack.next_id = id.wrapping_add(1).max(1);
        stack.layers.push(Layer::preset(id, kind));
        Ok(stack.layers.last().expect("just added a layer"))
    }

    pub fn studio_library_full(&self) -> bool {
        self.studio_effects.len() >= MAX_CONFIG_STUDIO_EFFECTS
    }

    /// Only the explicitly loaded item can be updated. Its ID can differ
    /// from its display name, especially for imports and duplicates.
    pub fn studio_save_target(&self, name: &str) -> Result<Option<&str>, &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Enter an effect name.");
        }
        if let Some(item) = self.studio_effects.iter().find(|item| {
            item.name.trim().eq_ignore_ascii_case(name)
                && self.scene.active_studio_effect.as_deref() == Some(&item.id)
        }) {
            if self
                .studio_effects
                .iter()
                .filter(|other| other.id == item.id)
                .count()
                != 1
            {
                return Err("Multiple effects share this ID. Choose a new name.");
            }
            return Ok(Some(&item.id));
        }
        if self
            .studio_effects
            .iter()
            .any(|item| item.name.trim().eq_ignore_ascii_case(name))
        {
            return Err("Name in use. Load that effect to update it or choose a new name.");
        }
        if self.studio_library_full() {
            return Err("Library full. Update or remove a saved effect.");
        }
        Ok(None)
    }

    fn new_studio_id(&self, name: &str) -> String {
        let base = slugify_id(name, "studio");
        let mut id = base.clone();
        let mut i = 2;
        while self.studio_effects.iter().any(|effect| effect.id == id) {
            id = format!("{base}-{i}");
            i += 1;
        }
        id
    }

    pub(crate) fn save_studio_effect(
        &mut self,
        name: &str,
        replace: Option<&str>,
    ) -> Result<(), &'static str> {
        let name = name.trim();
        if self.studio_save_target(name)? != replace {
            return Err("The library changed. Review the effect before saving.");
        }
        let id = replace.map_or_else(|| self.new_studio_id(name), str::to_owned);
        self.scene.studio_stack.name = name.to_owned();
        let saved = SavedStudioEffect {
            id: id.clone(),
            name: name.to_owned(),
            stack: self.scene.studio_stack.clone(),
        };
        if let Some(slot) = self.studio_effects.iter_mut().find(|item| item.id == id) {
            *slot = saved;
        } else {
            self.studio_effects.push(saved);
        }
        self.scene.active_studio_effect = Some(id);
        Ok(())
    }

    pub(crate) fn duplicate_studio_effect(&mut self, id: &str) -> Result<String, &'static str> {
        if self.studio_library_full() {
            return Err("Library full. Remove a saved effect to make a copy.");
        }
        let original = self
            .studio_effects
            .iter()
            .find(|item| item.id == id)
            .ok_or("This effect is no longer in the library.")?;
        let base = format!("{} copy", original.name.trim());
        let mut name = base.clone();
        let mut i = 2;
        while self
            .studio_effects
            .iter()
            .any(|item| item.name.trim().eq_ignore_ascii_case(&name))
        {
            name = format!("{base} {i}");
            i += 1;
        }
        let mut stack = original.stack.clone();
        stack.name = name.clone();
        self.studio_effects.push(SavedStudioEffect {
            id: self.new_studio_id(&name),
            name: name.clone(),
            stack,
        });
        Ok(name)
    }

    /// Also count disabled rules. Re-enabling a rule should keep its saved target.
    pub fn preset_in_use(&self, id: &str) -> bool {
        self.automations
            .iter()
            .any(|rule| matches!(&rule.action, Action::ApplyPreset { preset } if preset == id))
    }

    /// Records a hardware zone ID as dismissed by the user (deduped). Returns whether the list changed.
    pub fn dismiss_zone_id(&mut self, zone_id: &str) -> bool {
        let id = zone_id.trim();
        if id.is_empty() || self.dismissed_zone_ids.iter().any(|cur| cur == id) {
            return false;
        }
        self.dismissed_zone_ids.push(id.to_string());
        true
    }

    /// Clears all dismissed hardware zone IDs (e.g. on explicit `RediscoverZones`).
    /// Returns whether any IDs were cleared.
    pub fn clear_dismissed_zone_ids(&mut self) -> bool {
        if self.dismissed_zone_ids.is_empty() {
            return false;
        }
        self.dismissed_zone_ids.clear();
        true
    }
    /// Whether the user dismissed the conflict warning for this app name.
    pub fn is_conflict_warning_hidden(&self, name: &str) -> bool {
        self.hidden_conflict_warnings
            .iter()
            .any(|n| n.eq_ignore_ascii_case(name))
    }

    /// Hides or shows again the conflict warning for one app. Returns whether the list changed.
    pub fn set_conflict_warning_hidden(&mut self, name: &str, hidden: bool) -> bool {
        let name = name.trim();
        if name.is_empty() {
            return false;
        }
        let before = self.hidden_conflict_warnings.len();
        if hidden {
            if !self.is_conflict_warning_hidden(name) {
                self.hidden_conflict_warnings.push(name.to_string());
            }
        } else {
            self.hidden_conflict_warnings
                .retain(|n| !n.eq_ignore_ascii_case(name));
        }
        self.hidden_conflict_warnings.len() != before
    }

    /// Normalizes config invariants: valid appearance bounds, fan safety floor, zone LED bounds,
    /// hysteresis range, at least one Overview workspace, valid tile spans/IDs, and a valid
    /// `active_workspace_id`.
    pub fn normalize(&mut self) {
        self.appearance.normalize();
        self.settings.fan_hysteresis_c = self.settings.fan_hysteresis_c.clamp(0.0, 10.0);
        self.settings.fan_min_duty = self.settings.fan_min_duty.min(MIN_FAN_DUTY);
        let min_duty = self.settings.fan_min_duty;
        self.settings.fan_failsafe_duty = self.settings.fan_failsafe_duty.clamp(MIN_FAN_DUTY, 100);
        // 0 would freeze the fans at their current duty; very large steps defeat smoothing.
        self.settings.fan_max_step = self.settings.fan_max_step.clamp(1, 25);
        let mut has_empty_curve = false;
        for points in self.fan_curves.values_mut() {
            if points.is_empty() {
                has_empty_curve = true;
            } else {
                for pt in points.iter_mut() {
                    pt.duty = pt.duty.clamp(min_duty, 100);
                }
            }
        }
        // An empty curve has no duty to give (the fans would sit on a fixed fallback whatever
        // the temperature), and a missing active curve has the same effect: repair both.
        if has_empty_curve {
            self.fan_curves.retain(|_, points| !points.is_empty());
        }
        if self.fan_curves.is_empty() {
            self.fan_curves = default_curves();
        }
        if !self.fan_curves.contains_key(&self.active_curve) {
            self.active_curve = if self.fan_curves.contains_key("balanced") {
                "balanced".to_string()
            } else {
                self.fan_curves.keys().next().cloned().unwrap_or_default()
            };
        }
        for mode in self.fan_channels.values_mut() {
            if let FanChannelMode::Steady { duty } = mode {
                *duty = (*duty).clamp(min_duty, 100);
            }
        }

        self.zones.truncate(MAX_CONFIG_ZONES);
        self.accessories.retain(|id, layout| self.zones.iter().any(|z| &z.id == id && layout.matches(z)));
        self.zone_mounts.retain(|id, _| self.zones.iter().any(|z| &z.id == id));
        self.zone_hints.retain(|id, _| self.zones.iter().any(|z| &z.id == id));
        self.presets.truncate(MAX_CONFIG_PRESETS);
        self.automations.truncate(MAX_CONFIG_AUTOMATIONS);
        self.studio_effects.truncate(MAX_CONFIG_STUDIO_EFFECTS);
        self.saved_looks.truncate(MAX_CONFIG_SAVED_LOOKS);
        self.overview_workspaces.truncate(MAX_CONFIG_WORKSPACES);

        self.scene.brightness = self.scene.brightness.min(100);
        normalize_scene_params(&mut self.scene.params);
        normalize_layer_stack(&mut self.scene.studio_stack);
        for ov in self.scene.zone_overrides.values_mut() {
            normalize_scene_params(&mut ov.params);
            if let Some(stack) = &mut ov.studio_stack {
                normalize_layer_stack(stack);
            }
        }

        for preset in &mut self.presets {
            preset.normalize();
        }

        for fx in &mut self.studio_effects {
            normalize_layer_stack(&mut fx.stack);
        }

        for rule in &mut self.automations {
            match &mut rule.trigger {
                Trigger::TimeWindow {
                    start_hour,
                    start_min,
                    end_hour,
                    end_min,
                    days_mask,
                } => {
                    *start_hour = (*start_hour).min(23);
                    *start_min = (*start_min).min(59);
                    *end_hour = (*end_hour).min(23);
                    *end_min = (*end_min).min(59);
                    *days_mask &= ALL_DAYS_MASK;
                }
                Trigger::AppRunning { exe } => {
                    *exe = crate::automations::normalize_exe_name(exe);
                }
                Trigger::Idle { .. } | Trigger::Locked | Trigger::TempAbove { .. } => {}
            }
            if let Action::Dim { brightness } = &mut rule.action {
                *brightness = (*brightness).min(100);
            }
        }

        for zone in &mut self.zones {
            zone.layout.normalize();
        }
        self.window_state.normalize_in_place();
        normalize_hidden_conflict_warnings(&mut self.hidden_conflict_warnings);
        normalize_dismissed_zone_ids(&mut self.dismissed_zone_ids);

        if self.overview_workspaces.is_empty() {
            self.overview_workspaces = default_overview_workspaces();
        }
        for idx in 0..self.overview_workspaces.len() {
            {
                let ws = &mut self.overview_workspaces[idx];
                ws.tiles.truncate(MAX_WORKSPACE_TILES);
                if ws.name.trim().is_empty() {
                    ws.name = format!("Workspace {}", idx + 1);
                }
                let trimmed_id = ws.id.trim();
                if trimmed_id.is_empty() {
                    ws.id = slugify_id(&ws.name, &format!("workspace-{}", idx + 1));
                } else if trimmed_id.len() != ws.id.len() {
                    ws.id = trimmed_id.to_string();
                }
            }
            let ws_is_dup = {
                let cur = self.overview_workspaces[idx].id.as_str();
                self.overview_workspaces[..idx]
                    .iter()
                    .any(|prev| prev.id == cur)
            };
            if ws_is_dup {
                let base_id = self.overview_workspaces[idx].id.clone();
                let mut suffix = 2usize;
                let unique = loop {
                    let candidate = format!("{base_id}-{suffix}");
                    if !self.overview_workspaces[..idx]
                        .iter()
                        .any(|prev| prev.id == candidate)
                    {
                        break candidate;
                    }
                    suffix += 1;
                };
                self.overview_workspaces[idx].id = unique;
            }

            let ws = &mut self.overview_workspaces[idx];
            if is_legacy_v21_default_workspace(ws) {
                ws.tiles = OverviewWorkspace::default_workspace().tiles;
            }

            for tidx in 0..ws.tiles.len() {
                {
                    let tile = &mut ws.tiles[tidx];
                    tile.span = tile.span.clamp(1, 4);
                    if tile.rows == 0 {
                        tile.rows = if tile.tall { 2 } else { 1 };
                    }
                    tile.rows = tile.rows.clamp(1, 3);
                    tile.tall = tile.rows >= 2;
                    let trimmed = tile.id.trim();
                    if trimmed.is_empty() {
                        tile.id = format!("{}-{}", tile.kind.id_prefix(), tidx + 1);
                    } else if trimmed.len() != tile.id.len() {
                        tile.id = trimmed.to_string();
                    }
                }
                let tile_is_dup = {
                    let cur = ws.tiles[tidx].id.as_str();
                    ws.tiles[..tidx].iter().any(|prev| prev.id == cur)
                };
                if tile_is_dup {
                    let base_tid = ws.tiles[tidx].id.clone();
                    let mut tsuf = 2usize;
                    let unique = loop {
                        let tcand = format!("{base_tid}-{tsuf}");
                        if !ws.tiles[..tidx].iter().any(|prev| prev.id == tcand) {
                            break tcand;
                        }
                        tsuf += 1;
                    };
                    ws.tiles[tidx].id = unique;
                }
            }
        }

        if !self
            .overview_workspaces
            .iter()
            .any(|w| w.id == self.active_workspace_id)
        {
            self.active_workspace_id = self.overview_workspaces[0].id.clone();
        }
    }

    pub fn normalized(mut self) -> Self {
        self.normalize();
        self
    }

    pub fn active_workspace(&self) -> &OverviewWorkspace {
        self.overview_workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
            .or_else(|| self.overview_workspaces.first())
            .expect("AppConfig always has at least one OverviewWorkspace")
    }

    pub fn active_workspace_mut(&mut self) -> &mut OverviewWorkspace {
        if self.overview_workspaces.is_empty() {
            self.overview_workspaces = default_overview_workspaces();
        }
        let idx = self
            .overview_workspaces
            .iter()
            .position(|w| w.id == self.active_workspace_id)
            .unwrap_or_else(|| {
                self.active_workspace_id = self.overview_workspaces[0].id.clone();
                0
            });
        &mut self.overview_workspaces[idx]
    }

    /// Return the new ID only when the tile actually fits in this workspace.
    pub fn add_overview_tile(&mut self, kind: OverviewTileKind) -> Option<String> {
        let ws = self.active_workspace_mut();
        if !ws.can_add_tile() {
            return None;
        }
        let prefix = kind.id_prefix();
        let mut n = 1usize;
        let id = loop {
            let candidate = format!("{prefix}-{n}");
            if !ws.tiles.iter().any(|t| t.id == candidate) {
                break candidate;
            }
            n += 1;
        };
        ws.tiles.push(OverviewTile::new(id.clone(), kind));
        Some(id)
    }

    pub fn remove_overview_tile(&mut self, id: &str) -> bool {
        let ws = self.active_workspace_mut();
        let before = ws.tiles.len();
        ws.tiles.retain(|t| t.id != id);
        ws.tiles.len() != before
    }

    pub fn move_overview_tile(&mut self, id: &str, delta: isize) -> bool {
        let ws = self.active_workspace_mut();
        let Some(pos) = ws.tiles.iter().position(|t| t.id == id) else {
            return false;
        };
        if ws.tiles.len() <= 1 || delta == 0 {
            return false;
        }
        let max_idx = (ws.tiles.len() - 1) as isize;
        let target = (pos as isize + delta).clamp(0, max_idx) as usize;
        if target == pos {
            return false;
        }
        let tile = ws.tiles.remove(pos);
        ws.tiles.insert(target, tile);
        true
    }

    pub fn reorder_overview_tile_to(&mut self, id: &str, to_index: usize) -> bool {
        let ws = self.active_workspace_mut();
        let Some(from_index) = ws.tiles.iter().position(|t| t.id == id) else {
            return false;
        };
        if ws.tiles.len() <= 1 {
            return false;
        }
        let target = to_index.min(ws.tiles.len() - 1);
        if target == from_index {
            return false;
        }
        let tile = ws.tiles.remove(from_index);
        ws.tiles.insert(target, tile);
        true
    }

    pub fn resize_overview_tile(&mut self, id: &str, span: u8, rows: u8) -> bool {
        let ws = self.active_workspace_mut();
        let Some(tile) = ws.tiles.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        let new_span = span.clamp(1, 4);
        let new_rows = rows.clamp(1, 3);
        let new_tall = new_rows >= 2;
        if tile.span == new_span && tile.rows == new_rows && tile.tall == new_tall {
            return false;
        }
        tile.span = new_span;
        tile.rows = new_rows;
        tile.tall = new_tall;
        true
    }

    pub fn cycle_overview_tile_span(&mut self, id: &str) -> Option<u8> {
        let ws = self.active_workspace_mut();
        let tile = ws.tiles.iter_mut().find(|t| t.id == id)?;
        tile.span = (tile.span.clamp(1, 4) % 4) + 1;
        Some(tile.span)
    }

    pub fn toggle_overview_tile_tall(&mut self, id: &str) -> Option<bool> {
        let ws = self.active_workspace_mut();
        let tile = ws.tiles.iter_mut().find(|t| t.id == id)?;
        tile.tall = !tile.tall;
        tile.rows = if tile.tall { 2 } else { 1 };
        Some(tile.tall)
    }

    pub fn cycle_overview_tile_style(&mut self, id: &str) -> Option<TileStyle> {
        let ws = self.active_workspace_mut();
        let tile = ws.tiles.iter_mut().find(|t| t.id == id)?;
        tile.style = tile.style.next();
        Some(tile.style)
    }

    pub fn reset_active_workspace(&mut self) {
        if self.active_workspace().cooling {
            self.active_workspace_mut().tiles = OverviewWorkspace::cooling_workspace().tiles;
            return;
        }
        let active_id = self.active_workspace().id.as_str();
        let template_tiles = OverviewWorkspace::starter_templates_slice()
            .iter()
            .find(|t| t.id == active_id)
            .map(|t| t.tiles.clone())
            .unwrap_or_else(|| OverviewWorkspace::default_workspace().tiles);
        self.active_workspace_mut().tiles = template_tiles;
    }

    pub fn switch_workspace(&mut self, id: &str) -> bool {
        if self.overview_workspaces.iter().any(|w| w.id == id) {
            self.active_workspace_id = id.to_string();
            true
        } else {
            false
        }
    }

    pub fn can_create_workspace(&self) -> bool {
        self.overview_workspaces.len() < WORKSPACE_CREATION_LIMIT
    }

    pub fn workspace_limit_message() -> String {
        format!("Limit of {WORKSPACE_CREATION_LIMIT} workspaces. Use an existing workspace.")
    }

    pub fn create_workspace(&mut self, name: &str, template_id: Option<&str>) -> Option<String> {
        if !self.can_create_workspace() {
            return None;
        }
        self.normalize();
        let templates = OverviewWorkspace::starter_templates_slice();
        let matched_template = template_id.and_then(|tid| {
            let needle = tid.trim();
            templates
                .iter()
                .find(|t| t.id.eq_ignore_ascii_case(needle) || t.name.eq_ignore_ascii_case(needle))
        });

        let trimmed_name = name.trim();
        let final_name = if !trimmed_name.is_empty() {
            trimmed_name.to_string()
        } else if let Some(tpl) = matched_template {
            tpl.name.clone()
        } else {
            format!("Workspace {}", self.overview_workspaces.len() + 1)
        };

        let base_id = slugify_id(
            &final_name,
            &format!("workspace-{}", self.overview_workspaces.len() + 1),
        );
        let mut id = base_id.clone();
        let mut suffix = 2usize;
        while self.overview_workspaces.iter().any(|w| w.id == id) {
            id = format!("{base_id}-{suffix}");
            suffix += 1;
        }

        let tiles = matched_template
            .map(|t| t.tiles.clone())
            .unwrap_or_else(|| OverviewWorkspace::default_workspace().tiles);

        self.overview_workspaces.push(OverviewWorkspace {
            id: id.clone(),
            name: final_name,
            cooling: matched_template.is_some_and(|t| t.cooling),
            tiles,
        });
        self.active_workspace_id = id.clone();
        Some(id)
    }

    pub fn rename_workspace(&mut self, id: &str, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        if let Some(ws) = self.overview_workspaces.iter_mut().find(|w| w.id == id) {
            ws.name = trimmed.to_string();
            true
        } else {
            false
        }
    }

    pub fn delete_workspace(&mut self, id: &str) -> bool {
        if self.overview_workspaces.len() <= 1 {
            return false;
        }
        let before = self.overview_workspaces.len();
        self.overview_workspaces.retain(|w| w.id != id);
        if self.overview_workspaces.len() == before {
            return false;
        }
        if self.active_workspace_id == id {
            self.active_workspace_id = self.overview_workspaces[0].id.clone();
        }
        true
    }
}

pub fn default_curves() -> BTreeMap<String, Vec<CurvePoint>> {
    let mut fan_curves = BTreeMap::new();
    fan_curves.insert(
        "silent".to_string(),
        vec![
            CurvePoint { temp: 40, duty: 25 },
            CurvePoint { temp: 55, duty: 30 },
            CurvePoint { temp: 68, duty: 45 },
            CurvePoint { temp: 78, duty: 65 },
            CurvePoint { temp: 88, duty: 100 },
        ],
    );
    fan_curves.insert(
        "balanced".to_string(),
        vec![
            CurvePoint { temp: 40, duty: 30 },
            CurvePoint { temp: 55, duty: 40 },
            CurvePoint { temp: 68, duty: 60 },
            CurvePoint { temp: 78, duty: 80 },
            CurvePoint { temp: 88, duty: 100 },
        ],
    );
    fan_curves.insert(
        "performance".to_string(),
        vec![
            CurvePoint { temp: 40, duty: 45 },
            CurvePoint { temp: 55, duty: 60 },
            CurvePoint { temp: 68, duty: 80 },
            CurvePoint { temp: 75, duty: 100 },
        ],
    );
    fan_curves
}

impl Default for AppConfig {
    fn default() -> Self {
        let fan_curves = default_curves();

        let presets = vec![
            Preset {
                id: "silent".to_string(),
                name: "Silent".to_string(),
                description: "Warm amber glow with quiet fans.".to_string(),
                effect: EffectId::Solid,
                params: SceneParams {
                    color: [255, 122, 26],
                    ..SceneParams::default()
                },
                brightness: 35,
                fan_curve: "silent".to_string(),
                studio_stack: None,
                zone_overrides: BTreeMap::new(),
            },
            Preset {
                id: "balanced".to_string(),
                name: "Balanced".to_string(),
                description: "Cool azure gradient with balanced cooling.".to_string(),
                effect: EffectId::Gradient,
                params: SceneParams {
                    colors: vec![[0, 180, 255], [47, 91, 255]],
                    speed: 25,
                    ..SceneParams::default()
                },
                brightness: 80,
                fan_curve: "balanced".to_string(),
                studio_stack: None,
                zone_overrides: BTreeMap::new(),
            },
            Preset {
                id: "gaming".to_string(),
                name: "Gaming".to_string(),
                description: "Vivid rainbow wave and performance fan curve.".to_string(),
                effect: EffectId::Rainbow,
                params: SceneParams {
                    speed: 55,
                    ..SceneParams::default()
                },
                brightness: 100,
                fan_curve: "performance".to_string(),
                studio_stack: None,
                zone_overrides: BTreeMap::new(),
            },
            Preset {
                id: "night".to_string(),
                name: "Night".to_string(),
                description: "Dim ember breathing for late-night sessions.".to_string(),
                effect: EffectId::Breathing,
                params: SceneParams {
                    color: [255, 90, 31],
                    speed: 15,
                    ..SceneParams::default()
                },
                brightness: 15,
                fan_curve: "silent".to_string(),
                studio_stack: None,
                zone_overrides: BTreeMap::new(),
            },
            Preset {
                id: "heatmap".to_string(),
                name: "Heat Map".to_string(),
                description: "Shifts from cool blue to red as temps climb.".to_string(),
                effect: EffectId::Temperature,
                params: SceneParams {
                    color: [0, 180, 255],
                    ..SceneParams::default()
                },
                brightness: 90,
                fan_curve: "balanced".to_string(),
                studio_stack: None,
                zone_overrides: BTreeMap::new(),
            },
        ];

        Self {
            settings: AppSettings::default(),
            chapters_initialized: false,
            appearance: AppearanceConfig::default(),
            saved_looks: default_saved_looks(),
            scene: SceneConfig::default(),
            active_curve: "balanced".to_string(),
            // The first-run magenta gradient differs from the Balanced preset.
            active_preset: None,
            fan_curves,
            fan_channels: BTreeMap::new(),
            inactive_fan_channels: BTreeMap::new(),
            presets,
            zones: crate::geometry::sample_case_zones(),
            accessories: BTreeMap::new(),
            pc_layout: None,
            zone_mounts: BTreeMap::new(),
            zone_hints: BTreeMap::new(),
            dismissed_zone_ids: Vec::new(),
            automations: default_rules(),
            automations_paused: false,
            studio_effects: default_studio_effects(),
            overview_workspaces: default_overview_workspaces(),
            active_workspace_id: default_active_workspace_id(),
            update_channel: UpdateChannel::Stable,
            auto_check_updates: true,
            fullscreen_fill_width: false,
            window_state: WindowState::default(),
            hidden_conflict_warnings: Vec::new(),
        }
    }
}

#[cfg(target_os = "linux")]
fn xdg_home(override_path: Option<PathBuf>, home: Option<PathBuf>, fallback: &str) -> PathBuf {
    override_path
        .filter(|p| p.is_absolute())
        .or_else(|| home.filter(|p| p.is_absolute()).map(|p| p.join(fallback)))
        // Without a home, fail to persist rather than writing profiles to the working
        // directory or a shared, predictable temporary location.
        .unwrap_or_else(|| PathBuf::from("/dev/null"))
}

#[cfg(target_os = "linux")]
pub fn linux_config_home() -> PathBuf {
    xdg_home(
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        ".config",
    )
}

#[cfg(target_os = "linux")]
pub(crate) fn linux_cache_dir() -> PathBuf {
    xdg_home(
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        ".cache",
    ).join("airglow")
}

#[cfg(target_os = "linux")]
pub fn default_data_dir() -> PathBuf {
    linux_config_home().join("airglow")
}

#[cfg(not(target_os = "linux"))]
pub fn default_data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Airglow-rs")
}

#[cfg(not(target_os = "linux"))]
pub fn python_airglow_data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Airglow")
}

#[derive(Debug, Clone)]
pub struct ConfigLoadOutcome {
    pub config: AppConfig,
    pub notice: Option<String>,
    pub loaded_from_corrupt: bool,
}

fn backup_corrupt_config(path: &Path) -> Option<PathBuf> {
    backup_config(path, "corrupt", true)
}

/// Saves a copy of `path` beside it as `<name>.<label>-<unix_secs>`, never overwriting an
/// earlier backup. `move_original` renames the file away (falling back to a copy when another
/// program holds it open); otherwise the original stays in place.
fn backup_config(path: &Path, label: &str, move_original: bool) -> Option<PathBuf> {
    let unix_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let base = parent.join(format!("{file_name}.{label}-{unix_secs}"));
    let candidate = if !base.exists() {
        base
    } else {
        let mut chosen = None;
        for suffix in 1u32..=999 {
            let alt = parent.join(format!("{file_name}.{label}-{unix_secs}-{suffix}"));
            if !alt.exists() {
                chosen = Some(alt);
                break;
            }
        }
        chosen.unwrap_or_else(|| {
            parent.join(format!(
                "{file_name}.{label}-{unix_secs}-{}",
                std::process::id()
            ))
        })
    };
    // A file another program holds open cannot be renamed on Windows, but may still be copied.
    if (move_original && fs::rename(path, &candidate).is_ok()) || fs::copy(path, &candidate).is_ok()
    {
        Some(candidate)
    } else {
        None
    }
}

/// Most entries a config repair may reset or drop before it gives up and loads defaults.
const MAX_CONFIG_REPAIRS: usize = 256;

/// One step into a JSON document: an object key or an array index.
#[derive(Debug, Clone, PartialEq, Eq)]
enum JsonStep {
    Key(String),
    Index(usize),
}

fn json_path_label(steps: &[JsonStep]) -> String {
    let mut out = String::new();
    for step in steps {
        match step {
            JsonStep::Key(k) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(k);
            }
            JsonStep::Index(i) => out.push_str(&format!("[{i}]")),
        }
    }
    if out.is_empty() {
        "(top level)".to_string()
    } else {
        out
    }
}

fn json_node<'a>(value: &'a serde_json::Value, steps: &[JsonStep]) -> Option<&'a serde_json::Value> {
    steps.iter().try_fold(value, |cur, step| match step {
        JsonStep::Key(k) => cur.get(k.as_str()),
        JsonStep::Index(i) => cur.get(*i),
    })
}

fn json_node_mut<'a>(
    value: &'a mut serde_json::Value,
    steps: &[JsonStep],
) -> Option<&'a mut serde_json::Value> {
    steps.iter().try_fold(value, |cur, step| match step {
        JsonStep::Key(k) => cur.get_mut(k.as_str()),
        JsonStep::Index(i) => cur.get_mut(*i),
    })
}

/// The default value for the entry at `steps`. Inside lists (zones, presets, rules) the user's
/// entries do not line up with the default entries, so there only a plain value (an enum id, a
/// number, a flag) from the first default entry of the same list is used as a stand-in; a
/// nested object from another entry would graft unrelated settings onto the user's entry.
/// Missing fields inside list entries are never filled this way (`stand_in == false`): building
/// an entry up field by field from stand-ins would invent a zone or preset the user never had.
fn json_default_for(
    defaults: &serde_json::Value,
    steps: &[JsonStep],
    stand_in: bool,
) -> Option<serde_json::Value> {
    if !steps.iter().any(|s| matches!(s, JsonStep::Index(_))) {
        return json_node(defaults, steps).cloned();
    }
    if !stand_in {
        return None;
    }
    let template: Vec<JsonStep> = steps
        .iter()
        .map(|s| match s {
            JsonStep::Index(_) => JsonStep::Index(0),
            key => key.clone(),
        })
        .collect();
    json_node(defaults, &template)
        .filter(|v| !v.is_object() && !v.is_array())
        .cloned()
}

/// Maps serde's error path onto the document, keeping only steps that exist in it. Paths that
/// end inside buffered content (tagged enums) stop at the outermost node serde could name, so a
/// repair there resets or drops that whole entry.
fn resolve_error_path(value: &serde_json::Value, path: &serde_path_to_error::Path) -> Vec<JsonStep> {
    use serde_path_to_error::Segment;
    let mut steps = Vec::new();
    let mut cur = value;
    for segment in path.iter() {
        let step = match segment {
            Segment::Seq { index } => JsonStep::Index(*index),
            Segment::Map { key } => JsonStep::Key(key.clone()),
            // Externally tagged variants are `{ "Variant": ... }`; unit variants are plain
            // strings and add no step.
            Segment::Enum { variant } => {
                if cur.get(variant.as_str()).is_some() {
                    JsonStep::Key(variant.clone())
                } else {
                    continue;
                }
            }
            Segment::Unknown => break,
        };
        match json_node(cur, std::slice::from_ref(&step)) {
            Some(next) => {
                cur = next;
                steps.push(step);
            }
            None => break,
        }
    }
    steps
}

/// Path, user-facing text and short reason of one repair.
type RepairNote = (Vec<JsonStep>, String, String);

/// Returns true only when `ws` is an unedited legacy v2.1 default workspace
/// (`all_auto_style` plus an exact legacy tile signature), avoiding overwriting
/// user-customized default workspaces.
fn is_legacy_v21_default_workspace(ws: &OverviewWorkspace) -> bool {
    let is_default_ws = ws.id == "default"
        || ws.id == "my-workspace"
        || ws.name.eq_ignore_ascii_case("my workspace");
    if !is_default_ws || ws.tiles.is_empty() {
        return false;
    }
    let mut has_power_span1 = false;
    let mut has_fans_span2 = false;
    let mut has_legacy_tall_profiles = false;
    for (idx, t) in ws.tiles.iter().enumerate() {
        if t.style != TileStyle::Auto {
            return false;
        }
        if ws.tiles[..idx].iter().any(|prev| prev.id == t.id) {
            return false;
        }
        let eff_rows = if t.rows == 0 {
            if t.tall { 2 } else { 1 }
        } else {
            t.rows
        };
        let matches_legacy = match t.kind {
            OverviewTileKind::Lighting => t.id == "lighting-1" && t.span == 2 && eff_rows == 2,
            OverviewTileKind::Profiles => {
                let ok = t.id == "profiles-1" && t.span == 2 && eff_rows == 2;
                has_legacy_tall_profiles |= ok;
                ok
            }
            OverviewTileKind::CpuTemp => t.id == "cpu-temp-1" && t.span == 1 && eff_rows == 1,
            OverviewTileKind::GpuTemp => t.id == "gpu-temp-1" && t.span == 1 && eff_rows == 1,
            OverviewTileKind::CpuLoad => t.id == "cpu-load-1" && t.span == 1 && eff_rows == 1,
            OverviewTileKind::PowerDraw => {
                let ok = t.id == "power-draw-1" && t.span == 1 && eff_rows == 1;
                has_power_span1 |= ok;
                ok
            }
            OverviewTileKind::Fans => {
                let ok = t.id == "fans-1" && t.span == 2 && eff_rows == 1;
                has_fans_span2 |= ok;
                ok
            }
            OverviewTileKind::RamUsage => t.id == "ram-usage-1" && t.span == 1 && eff_rows == 1,
            OverviewTileKind::DriveTemp => t.id == "drive-temp-1" && t.span == 1 && eff_rows == 1,
            OverviewTileKind::NetDown => t.id == "net-down-1" && t.span == 1 && eff_rows == 1,
            _ => false,
        };
        if !matches_legacy {
            return false;
        }
    }
    let exact_legacy_tall_3 = has_legacy_tall_profiles
        && ws.tiles.len() == 3
        && ws.tiles[0].id == "lighting-1"
        && ws.tiles[1].id == "profiles-1"
        && ws.tiles[2].id == "cpu-temp-1";
    exact_legacy_tall_3 || (has_power_span1 && has_fans_span2)
}

/// Removes the notes about strictly deeper entries inside `removed` (they are gone with it)
/// and returns the first one's reason, which explains the removal better than the "missing
/// field" it led to. Sibling array elements that shift into the same index after an earlier
/// removal keep their own notes and reasons.
fn absorb_notes(notes: &mut Vec<RepairNote>, removed: &[JsonStep]) -> Option<String> {
    let is_child = |p: &[JsonStep]| p.len() > removed.len() && p.starts_with(removed);
    let first = notes
        .iter()
        .find(|(p, _, _)| is_child(p))
        .map(|(_, _, reason)| reason.clone());
    notes.retain(|(p, _, _)| !is_child(p));
    first
}

/// Short reason for a repair note: serde lists every allowed enum variant, which is noise here.
fn short_serde_reason(err: &serde_json::Error) -> String {
    let text = err.to_string();
    let text = text.split(", expected").next().unwrap_or(&text);
    let mut short: String = text.chars().take(80).collect();
    if short.chars().count() < text.chars().count() {
        short.push('…');
    }
    short
}

/// Returns `true` when `rel_steps` inside the enclosing list element `elem_steps` refers to a
/// `#[serde(default)]` optional field that can be removed without invalidating the element.
fn list_element_field_is_optional(elem_steps: &[JsonStep], rel_steps: &[JsonStep]) -> bool {
    let Some(JsonStep::Key(first)) = rel_steps.first() else {
        return false;
    };
    let Some(JsonStep::Key(list_key)) = elem_steps.len().checked_sub(2).map(|i| &elem_steps[i])
    else {
        return false;
    };
    match list_key.as_str() {
        "zones" => {
            rel_steps.len() == 2
                && first == "layout"
                && matches!(&rel_steps[1], JsonStep::Key(k) if k == "map")
        }
        "presets" => match first.as_str() {
            "description" | "studio_stack" | "zone_overrides" => true,
            "params" if rel_steps.len() == 2 => matches!(
                &rel_steps[1],
                JsonStep::Key(k)
                    if matches!(
                        k.as_str(),
                        "mirror"
                            | "display"
                            | "sensitivity"
                            | "hue_shift"
                            | "floor"
                            | "temp_source"
                            | "hot_color"
                    )
            ),
            _ => false,
        },
        "automations" => {
            rel_steps.len() == 2
                && first == "trigger"
                && matches!(&rel_steps[1], JsonStep::Key(k) if k == "days_mask")
        }
        "layers" => rel_steps.len() == 1 && first == "react",
        "saved_looks" => matches!(
            first.as_str(),
            "accent_override" | "rig_style" | "firefly_particles"
        ),
        "overview_workspaces" => first == "tiles",
        "tiles" => matches!(
            first.as_str(),
            "span" | "rows" | "tall" | "style" | "accent"
        ),
        _ => false,
    }
}

/// Repairs a config that is valid JSON but does not match the current format, for example an
/// effect id written by a newer Airglow, a hand edit with a typo, or a value out of range.
/// Each round finds the exact entry serde rejected and either resets it to the default value
/// (settings with a default), restores a missing field from the defaults, or drops it (list
/// entries, or anything without a default). Everything else in the file is kept. Returns the
/// repaired config with one note per change, or `None` when the file is not JSON at all or the
/// repair does not converge.
fn repair_config_json(raw: &str) -> Option<(AppConfig, Vec<String>)> {
    let mut doc: serde_json::Value = serde_json::from_str(raw).ok()?;
    if !doc.is_object() {
        return None;
    }
    let defaults = serde_json::to_value(AppConfig::default()).ok()?;
    // (path, note): a note is dropped again when a later round removes the entry around it.
    let mut notes: Vec<RepairNote> = Vec::new();
    let mut reset_paths: Vec<Vec<JsonStep>> = Vec::new();

    for _ in 0..MAX_CONFIG_REPAIRS {
        let err = match serde_path_to_error::deserialize::<_, AppConfig>(&doc) {
            Ok(cfg) => return Some((cfg, notes.into_iter().map(|(_, n, _)| n).collect())),
            Err(err) => err,
        };
        let steps = resolve_error_path(&doc, err.path());
        let raw_err_text = err.inner().to_string();
        let missing_field = raw_err_text
            .strip_prefix("missing field `")
            .and_then(|rest| rest.split_once('`').map(|(field, _)| field));
        let reason = short_serde_reason(err.inner());

        // A required field is missing: put back the default value if there is one.
        if let Some(field) = missing_field {
            let mut field_path = steps.clone();
            field_path.push(JsonStep::Key(field.to_string()));
            if !reset_paths.contains(&field_path)
                && let Some(default) = json_default_for(&defaults, &field_path, false)
                && let Some(serde_json::Value::Object(map)) = json_node_mut(&mut doc, &steps)
            {
                map.insert(field.to_string(), default);
                notes.push((
                    field_path.clone(),
                    format!("restored missing {}", json_path_label(&field_path)),
                    reason,
                ));
                reset_paths.push(field_path);
                continue;
            }
            if let Some(idx_pos) = steps.iter().rposition(|s| matches!(s, JsonStep::Index(_)))
                && !list_element_field_is_optional(
                    &steps[..=idx_pos],
                    &field_path[idx_pos + 1..],
                )
            {
                let elem_steps = steps[..=idx_pos].to_vec();
                let elem_parent = &elem_steps[..idx_pos];
                let JsonStep::Index(elem_i) = elem_steps[idx_pos] else {
                    return None;
                };
                let Some(serde_json::Value::Array(items)) = json_node_mut(&mut doc, elem_parent)
                else {
                    return None;
                };
                items.remove(elem_i);
                let elem_label = json_path_label(&elem_steps);
                let reason = absorb_notes(&mut notes, &elem_steps).unwrap_or(reason);
                notes.push((
                    elem_steps,
                    format!("removed {elem_label} ({reason})"),
                    reason,
                ));
                continue;
            }
        }

        let (parent_steps, last) = match steps.split_last() {
            Some((last, parent)) => (parent.to_vec(), last.clone()),
            None => return None,
        };
        let label = json_path_label(&steps);
        match last {
            JsonStep::Index(i) => {
                let Some(serde_json::Value::Array(items)) = json_node_mut(&mut doc, &parent_steps)
                else {
                    return None;
                };
                items.remove(i);
                let reason = absorb_notes(&mut notes, &steps).unwrap_or(reason);
                notes.push((steps, format!("removed {label} ({reason})"), reason));
            }
            JsonStep::Key(key) => {
                if !reset_paths.contains(&steps)
                    && let Some(default) = json_default_for(&defaults, &steps, true)
                {
                    *json_node_mut(&mut doc, &steps)? = default;
                    notes.push((
                        steps.clone(),
                        format!("reset {label} to default ({reason})"),
                        reason,
                    ));
                    reset_paths.push(steps);
                } else if let Some(idx_pos) =
                    steps.iter().rposition(|s| matches!(s, JsonStep::Index(_)))
                    && !list_element_field_is_optional(&steps[..=idx_pos], &steps[idx_pos + 1..])
                {
                    let elem_steps = steps[..=idx_pos].to_vec();
                    let elem_parent = &elem_steps[..idx_pos];
                    let JsonStep::Index(elem_i) = elem_steps[idx_pos] else {
                        return None;
                    };
                    let Some(serde_json::Value::Array(items)) =
                        json_node_mut(&mut doc, elem_parent)
                    else {
                        return None;
                    };
                    items.remove(elem_i);
                    let elem_label = json_path_label(&elem_steps);
                    let reason = absorb_notes(&mut notes, &elem_steps).unwrap_or(reason);
                    notes.push((
                        elem_steps,
                        format!("removed {elem_label} ({reason})"),
                        reason,
                    ));
                } else {
                    let Some(serde_json::Value::Object(map)) =
                        json_node_mut(&mut doc, &parent_steps)
                    else {
                        return None;
                    };
                    map.remove(&key);
                    let reason = absorb_notes(&mut notes, &steps).unwrap_or(reason);
                    notes.push((steps, format!("removed {label} ({reason})"), reason));
                }
            }
        }
    }
    None
}

fn summarize_repairs(notes: &[String]) -> String {
    const SHOWN: usize = 3;
    let mut text = notes.iter().take(SHOWN).cloned().collect::<Vec<_>>().join("; ");
    if notes.len() > SHOWN {
        text.push_str(&format!("; and {} more", notes.len() - SHOWN));
    }
    if text.is_empty() {
        "re-read it with small fixes".to_string()
    } else {
        text
    }
}

fn read_config_bounded_once(path: &Path) -> std::io::Result<String> {
    use std::io::Read;

    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_CONFIG_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "config.json exceeds 4 MiB safety limit ({} bytes)",
                meta.len()
            ),
        ));
    }
    let mut buf = Vec::with_capacity((meta.len() as usize).min(MAX_CONFIG_FILE_BYTES as usize));
    file.take(MAX_CONFIG_FILE_BYTES + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_CONFIG_FILE_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "config.json exceeds 4 MiB safety limit",
        ));
    }
    String::from_utf8(buf).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// Reads the config (enforcing a 4 MiB cap), retrying briefly with exponential backoff: at
/// autostart a backup, sync or antivirus tool may hold the file for a moment, and that must not
/// count as "unreadable".
fn read_config_with_retry(path: &Path) -> std::io::Result<String> {
    const RETRY_DELAYS_MS: [u64; 5] = [20, 40, 80, 150, 300];
    let mut last_err = None;
    for attempt in 0..=RETRY_DELAYS_MS.len() {
        match read_config_bounded_once(path) {
            Ok(raw) => return Ok(raw),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                ) =>
            {
                return Err(e);
            }
            Err(e) => last_err = Some(e),
        }
        if let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt) {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("config read failed")))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub struct ConfigStore {
    dir: PathBuf,
    path: PathBuf,
    /// Set when `config.json` existed but could be neither read nor backed up. Saving must then
    /// back it up first (or refuse), so defaults never silently replace the user's real file.
    unsaved_original: AtomicBool,
    /// Avoids repeating `create_dir_all` on every save once the parent directory exists.
    dir_ensured: AtomicBool,
    /// `(fnv1a_64, len)` of the last payload durably saved by this store instance.
    last_saved_fingerprint: Mutex<Option<(u64, usize)>>,
}

impl ConfigStore {
    pub fn new(dir: impl AsRef<Path>) -> Self {
        let dir = dir.as_ref().to_path_buf();
        let path = dir.join("config.json");
        Self {
            dir,
            path,
            unsaved_original: AtomicBool::new(false),
            dir_ensured: AtomicBool::new(false),
            last_saved_fingerprint: Mutex::new(None),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    fn finish_load_with_report(&self, read_res: std::io::Result<String>) -> ConfigLoadOutcome {
        match read_res {
            Ok(raw) => match serde_json::from_str::<AppConfig>(&raw) {
                Ok(mut cfg) => {
                    cfg.normalize();
                    ConfigLoadOutcome {
                        config: cfg,
                        notice: None,
                        loaded_from_corrupt: false,
                    }
                }
                Err(err) => {
                    if let Some(outcome) = self.load_repaired(&raw) {
                        return outcome;
                    }
                    let backup = backup_corrupt_config(&self.path);
                    let notice = match backup {
                        Some(ref bak) => format!(
                            "Config file was corrupt ({err}); backed up to {} and loaded defaults.",
                            bak.display()
                        ),
                        None => {
                            self.unsaved_original.store(true, Ordering::SeqCst);
                            format!(
                                "Config file was corrupt ({err}); loaded defaults (backup failed)."
                            )
                        }
                    };
                    let mut cfg = AppConfig::default();
                    cfg.normalize();
                    ConfigLoadOutcome {
                        config: cfg,
                        notice: Some(notice),
                        loaded_from_corrupt: true,
                    }
                }
            },
            Err(err) => {
                let backup = backup_corrupt_config(&self.path);
                let notice = match backup {
                    Some(ref bak) => format!(
                        "Could not read config file ({err}); backed up to {} and loaded defaults.",
                        bak.display()
                    ),
                    None => {
                        self.unsaved_original.store(true, Ordering::SeqCst);
                        format!(
                            "Could not read config file ({err}); loaded defaults. Your file is \
                             kept untouched until it can be backed up."
                        )
                    }
                };
                let mut cfg = AppConfig::default();
                cfg.normalize();
                ConfigLoadOutcome {
                    config: cfg,
                    notice: Some(notice),
                    loaded_from_corrupt: true,
                }
            }
        }
    }

    /// Loads `config.json`, returning a structured outcome. If an existing `config.json` fails
    /// to read or parse, it is preserved by renaming to `config.json.corrupt-<unix_secs>` and
    /// a user-facing notice is returned alongside normalized defaults.
    pub fn load_with_report(&self) -> ConfigLoadOutcome {
        match read_config_with_retry(&self.path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut cfg = AppConfig::default();
                cfg.normalize();
                ConfigLoadOutcome {
                    config: cfg,
                    notice: None,
                    loaded_from_corrupt: false,
                }
            }
            other => self.finish_load_with_report(other),
        }
    }

    /// Repairs a config that is valid JSON but has entries this version cannot read. On success
    /// the original is copied beside it as `config.json.pre-repair-<unix_secs>` and the repaired
    /// config is saved, so the repair (and its notice) happens once.
    fn load_repaired(&self, raw: &str) -> Option<ConfigLoadOutcome> {
        let (mut cfg, notes) = repair_config_json(raw)?;
        cfg.normalize();
        let summary = summarize_repairs(&notes);
        let notice = match backup_config(&self.path, "pre-repair", false) {
            Some(bak) => {
                let name = bak
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| bak.display().to_string());
                let saved = self.save(&cfg).is_ok();
                format!(
                    "Repaired config.json: {summary}. Everything else was kept{}; the original \
                     is saved beside it as {name}.",
                    if saved { "" } else { " (not saved yet)" }
                )
            }
            None => {
                // Without a backup, the original must survive: the next save backs it up first.
                self.unsaved_original.store(true, Ordering::SeqCst);
                format!(
                    "Repaired config.json in memory: {summary}. Everything else was kept; the \
                     file on disk is untouched until it can be backed up."
                )
            }
        };
        Some(ConfigLoadOutcome {
            config: cfg,
            notice: Some(notice),
            loaded_from_corrupt: false,
        })
    }

    pub fn load_or_default(&self) -> AppConfig {
        self.load_with_report().config
    }

    /// Loads `%APPDATA%\Airglow-rs\config.json` if present (preserving any corrupt file with a
    /// report); otherwise on first launch attempts to auto-migrate from `%APPDATA%\Airglow`.
    /// Returns `(outcome, did_auto_migrate)`.
    pub fn load_or_migrate_with_report(&self) -> (ConfigLoadOutcome, bool) {
        match read_config_with_retry(&self.path) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            other => return (self.finish_load_with_report(other), false),
        }
        let mut cfg = AppConfig::default();
        if let Some(py_dir) = default_python_airglow_dir()
            && py_dir.is_dir()
            && let Ok(migrated) = import_python_airglow(&py_dir)
            && migrated.has_any_imported_data()
        {
            let apply_warnings = apply_migrated_data_with_warnings(&mut cfg, &migrated);
            let total_warnings = migrated.warnings.len() + apply_warnings.len();
            cfg.normalize();
            let _ = self.save(&cfg);
            let notice = if total_warnings == 0 {
                "Imported your existing settings from Python Airglow.".to_string()
            } else {
                format!(
                    "Imported your existing settings from Python Airglow ({total_warnings} warning(s))."
                )
            };
            return (
                ConfigLoadOutcome {
                    config: cfg,
                    notice: Some(notice),
                    loaded_from_corrupt: false,
                },
                true,
            );
        }
        cfg.normalize();
        (
            ConfigLoadOutcome {
                config: cfg,
                notice: None,
                loaded_from_corrupt: false,
            },
            false,
        )
    }

    /// Loads `%APPDATA%\Airglow-rs\config.json` if present; otherwise on first launch,
    /// attempts to auto-migrate from `%APPDATA%\Airglow` and persists the migrated config.
    /// Returns `(config, did_auto_migrate)`.
    pub fn load_or_migrate(&self) -> (AppConfig, bool) {
        let (outcome, did_auto_migrate) = self.load_or_migrate_with_report();
        (outcome.config, did_auto_migrate)
    }

    pub fn save(&self, cfg: &AppConfig) -> Result<()> {
        let mut buf = Vec::with_capacity(32 * 1024);
        self.save_with_buf(cfg, &mut buf)
    }

    fn save_with_buf(&self, cfg: &AppConfig, buf: &mut Vec<u8>) -> Result<()> {
        // Matrix maps can carry thousands of integers per zone. Drop whitespace
        // before rejecting a large profile, and check the same limit as the
        // reader before moving an unreadable original or replacing any file.
        buf.clear();
        serde_json::to_writer_pretty(&mut *buf, cfg)?;
        if buf.len() as u64 > MAX_CONFIG_FILE_BYTES {
            buf.clear();
            serde_json::to_writer(&mut *buf, cfg)?;
            if buf.len() as u64 > MAX_CONFIG_FILE_BYTES {
                bail!(
                    "Cannot save config.json. Compact data exceeds the 4 MiB safety limit ({} bytes).",
                    buf.len()
                );
            }
        }
        if !self.dir_ensured.load(Ordering::Acquire) {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent).context("create config directory")?;
            }
            self.dir_ensured.store(true, Ordering::Release);
        }
        if self.unsaved_original.load(Ordering::SeqCst) {
            match self.path.try_exists() {
                Ok(true) => {
                    // The real config could not be read at startup: preserve it before replacing it.
                    if backup_corrupt_config(&self.path).is_none() {
                        bail!("config.json is still unreadable; not overwriting it with defaults");
                    }
                    self.unsaved_original.store(false, Ordering::SeqCst);
                }
                Ok(false) => {
                    self.unsaved_original.store(false, Ordering::SeqCst);
                }
                Err(e) => {
                    bail!(
                        "could not verify existing config.json ({e}); not overwriting it with defaults"
                    );
                }
            }
        }
        let fp = (fnv1a_64(buf), buf.len());
        if let Ok(guard) = self.last_saved_fingerprint.lock()
            && *guard == Some(fp)
            && fs::metadata(&self.path)
                .ok()
                .is_some_and(|m| m.is_file() && m.len() == buf.len() as u64)
        {
            return Ok(());
        }

        write_atomic_durable(&self.path, buf)?;
        if let Ok(mut guard) = self.last_saved_fingerprint.lock() {
            *guard = Some(fp);
        }
        Ok(())
    }

    /// Consumes this store into a lazy, coalescing background [`ConfigWriter`].
    pub fn into_writer(self) -> ConfigWriter {
        ConfigWriter::new(self)
    }
}

struct ConfigWriteState {
    next_gen: u64,
    completed_gen: u64,
    in_flight: bool,
    pending: Option<(u64, Arc<AppConfig>)>,
    last_error: Option<String>,
    shutdown: bool,
}

/// Asynchronous, coalescing config persistence worker that keeps atomic `fsync` + `rename`
/// disk I/O off the 60 Hz lighting/engine loop while guaranteeing durable flush on shutdown.
///
/// The background `"airglow-config-writer"` thread is spawned lazily on the first [`Self::submit`].
pub struct ConfigWriter {
    store: Arc<ConfigStore>,
    state: Arc<(Mutex<ConfigWriteState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl ConfigWriter {
    pub fn new(store: ConfigStore) -> Self {
        Self {
            store: Arc::new(store),
            state: Arc::new((
                Mutex::new(ConfigWriteState {
                    next_gen: 0,
                    completed_gen: 0,
                    in_flight: false,
                    pending: None,
                    last_error: None,
                    shutdown: false,
                }),
                Condvar::new(),
            )),
            thread: None,
        }
    }

    pub fn store(&self) -> &ConfigStore {
        &self.store
    }

    fn ensure_started(&mut self) {
        if self.thread.is_some() {
            return;
        }
        let store = Arc::clone(&self.store);
        let state = Arc::clone(&self.state);
        self.thread = std::thread::Builder::new()
            .name("airglow-config-writer".to_string())
            .spawn(move || {
                struct InFlightGuard<'a>(&'a (Mutex<ConfigWriteState>, Condvar));
                impl Drop for InFlightGuard<'_> {
                    fn drop(&mut self) {
                        let (lock, cv) = self.0;
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if st.in_flight {
                            st.in_flight = false;
                            st.last_error = Some("config writer worker stopped unexpectedly".to_string());
                            cv.notify_all();
                        }
                    }
                }
                let (lock, cv) = &*state;
                let mut scratch = Vec::with_capacity(32 * 1024);
                loop {
                    let job = {
                        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while st.pending.is_none() && !st.shutdown {
                            st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
                        }
                        if let Some(j) = st.pending.take() {
                            st.in_flight = true;
                            Some(j)
                        } else if st.shutdown {
                            None
                        } else {
                            continue;
                        }
                    };
                    let Some((gen_id, cfg)) = job else {
                        break;
                    };
                    let _guard = InFlightGuard(&state);
                    let err = store.save_with_buf(&cfg, &mut scratch).err().map(|e| e.to_string());
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    st.in_flight = false;
                    if gen_id > st.completed_gen {
                        st.completed_gen = gen_id;
                    }
                    st.last_error = err;
                    cv.notify_all();
                }
            })
            .ok();
    }

    /// Enqueues a config snapshot for background atomic write, coalescing any older unsaved snapshot.
    /// Returns the monotonic generation ID associated with this submission.
    pub fn submit(&mut self, cfg: Arc<AppConfig>) -> u64 {
        self.ensure_started();
        let (lock, cv) = &*self.state;
        let gen_id = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.next_gen = st.next_gen.saturating_add(1);
            let id = st.next_gen;
            if self.thread.is_some() {
                st.pending = Some((id, cfg));
                cv.notify_one();
                return id;
            }
            id
        };
        // Fallback if OS thread creation failed: write synchronously so updates are never dropped.
        let err = self.store.save(&cfg).err().map(|e| e.to_string());
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.completed_gen = gen_id;
        st.last_error = err;
        gen_id
    }

    /// Convenience wrapper that clones `cfg` into an `Arc` and submits it for background persistence.
    pub fn submit_cloned(&mut self, cfg: &AppConfig) -> u64 {
        self.submit(Arc::new(cfg.clone()))
    }

    /// Returns `(completed_generation, last_error)` without blocking.
    pub fn status(&self) -> (u64, Option<String>) {
        let (lock, _) = &*self.state;
        let st = lock.lock().unwrap_or_else(|e| e.into_inner());
        (st.completed_gen, st.last_error.clone())
    }

    /// Blocks until every previously submitted config snapshot has been written and synced to disk.
    pub fn flush(&mut self) -> Result<()> {
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while (st.pending.is_some() || st.in_flight)
            && self.thread.as_ref().is_some_and(|h| !h.is_finished())
        {
            st = cv
                .wait_timeout(st, std::time::Duration::from_millis(200))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        if (st.pending.is_some() || st.in_flight)
            && self.thread.as_ref().is_none_or(|h| h.is_finished())
        {
            if let Some((_, pending_cfg)) = st.pending.take() {
                st.in_flight = false;
                drop(st);
                return self.store.save(&pending_cfg);
            }
            st.in_flight = false;
            bail!("config writer worker stopped unexpectedly");
        }
        if let Some(ref err) = st.last_error {
            bail!("{err}");
        }
        Ok(())
    }

    /// Discards any older queued snapshot, waits for any in-flight background write to finish,
    /// and persists `cfg` synchronously.
    pub fn save_sync(&mut self, cfg: &AppConfig) -> Result<()> {
        let (lock, cv) = &*self.state;
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.pending = None;
            while st.in_flight && self.thread.as_ref().is_some_and(|h| !h.is_finished()) {
                st = cv
                    .wait_timeout(st, std::time::Duration::from_millis(200))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            if st.in_flight {
                st.in_flight = false;
            }
        }
        let res = self.store.save(cfg);
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.completed_gen = st.next_gen;
        st.last_error = res.as_ref().err().map(|e| e.to_string());
        res
    }
}

impl Drop for ConfigWriter {
    fn drop(&mut self) {
        if let Some(handle) = self.thread.take() {
            {
                let (lock, cv) = &*self.state;
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                st.shutdown = true;
                cv.notify_all();
            }
            let _ = handle.join();
        }
    }
}

pub fn parse_design_id(s: &str) -> DesignId {
    match s.trim().to_ascii_lowercase().as_str() {
        "aurora" => DesignId::Aurora,
        "chapters" => DesignId::Chapters,
        "nightlight" => DesignId::Nightlight,
        "firefly" => DesignId::Firefly,
        "graphite" => DesignId::Graphite,
        "ascii" => DesignId::Ascii,
        "paper" => DesignId::Paper,
        "amber" => DesignId::Amber,
        "contrast" => DesignId::Contrast,
        "neon" => DesignId::Neon,
        "kiln" => DesignId::Kiln,
        "lumen" => DesignId::Lumen,
        "midnight" => DesignId::Midnight,
        "spore" => DesignId::Spore,
        "rim" => DesignId::Rim,
        "darkroom" => DesignId::Darkroom,
        _ => DesignId::Aurora,
    }
}

pub fn parse_color_order(s: &str) -> ColorOrder {
    match s.trim().to_ascii_uppercase().as_str() {
        "RBG" => ColorOrder::Rbg,
        "BGR" => ColorOrder::Bgr,
        "BRG" => ColorOrder::Brg,
        "GBR" => ColorOrder::Gbr,
        "GRB" => ColorOrder::Grb,
        _ => ColorOrder::Rgb,
    }
}

pub fn parse_temp_source(s: &str) -> TempSource {
    match s.trim().to_ascii_lowercase().as_str() {
        "cpu" => TempSource::Cpu,
        "gpu" => TempSource::Gpu,
        "liquid" => TempSource::Liquid,
        _ => TempSource::Max,
    }
}

fn convert_migrated_params(src: &MigratedSceneParams) -> SceneParams {
    let mut p = if src.raw.is_object() {
        parse_python_scene_params(&src.raw)
    } else {
        SceneParams::default()
    };
    if let Some(c) = src.color {
        p.color = c;
    }
    if let Some(bg) = src.background {
        p.secondary = bg;
    }
    if src.colors.len() >= 2 {
        p.colors = src.colors.clone();
    }
    if let Some(v) = src.speed {
        p.speed = v;
    }
    if let Some(v) = src.angle {
        p.angle = v % 360;
    }
    if let Some(v) = src.size {
        p.size = v;
    }
    if let Some(v) = src.saturation {
        p.saturation = v;
    }
    if let Some(v) = src.tail {
        p.tail = v;
    }
    if let Some(v) = src.reverse {
        p.reverse = v;
    }
    if let Some(v) = src.cool_temp {
        p.cool_temp = v;
    }
    if let Some(v) = src.hot_temp {
        p.hot_temp = v;
    }
    if let Some(v) = src.sensitivity {
        p.sensitivity = v;
    }
    if let Some(v) = src.floor {
        p.floor = v;
    }
    if let Some(v) = src.mirror {
        p.mirror = v;
    }
    p
}

fn unique_config_temp_path(path: &Path) -> PathBuf {
    use std::sync::atomic::AtomicU64;
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.json".to_string());
    path.with_file_name(format!("{name}.{}.{seq}.tmp", std::process::id()))
}

fn write_atomic_durable(dest: &Path, bytes: &[u8]) -> Result<()> {
    const RENAME_ATTEMPTS: u32 = 5;
    let tmp = unique_config_temp_path(dest);
    let file = match fs::File::create(&tmp) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).context("create config directory")?;
            }
            fs::File::create(&tmp).context("create temp config")?
        }
        Err(e) => return Err(e).context("create temp config"),
    };
    let write_res = (|| -> Result<()> {
        let mut file = file;
        file.write_all(bytes).context("write temp config")?;
        file.sync_all().context("sync temp config")?;
        drop(file);
        for attempt in 0..RENAME_ATTEMPTS {
            match fs::rename(&tmp, dest) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let transient = e.kind() == std::io::ErrorKind::PermissionDenied
                        || cfg!(windows) && e.raw_os_error() == Some(32);
                    if transient && attempt + 1 < RENAME_ATTEMPTS {
                        std::thread::sleep(std::time::Duration::from_millis(25));
                        continue;
                    }
                    return Err(e).context("replace config file");
                }
            }
        }
        bail!("replace config file")
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn resolve_migrated_fx_stack(
    raw_effect: &str,
    studio_effects: &[SavedStudioEffect],
) -> Option<(String, LayerStack)> {
    let trimmed = raw_effect.trim();
    let fx_id = trimmed
        .strip_prefix("fx:")
        .or_else(|| trimmed.strip_prefix("FX:"))
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    studio_effects
        .iter()
        .find(|e| e.id == fx_id || e.id.eq_ignore_ascii_case(fx_id))
        .map(|saved| (saved.id.clone(), saved.stack.clone()))
}

fn parse_migrated_tile_style(raw: Option<&str>) -> TileStyle {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("number" | "num") => TileStyle::Number,
        Some("gauge" | "dial") => TileStyle::Gauge,
        Some("graph" | "spark" | "sparkline" | "line") => TileStyle::Graph,
        Some("bar") => TileStyle::Bar,
        _ => TileStyle::Auto,
    }
}

fn parse_migrated_sensor_tile_kind(raw_sensor: &str, label: Option<&str>) -> OverviewTileKind {
    let trimmed = raw_sensor.trim();
    let stripped = trimmed.strip_prefix("auto/").unwrap_or(trimmed);
    let key = stripped.replace('-', "_").to_ascii_lowercase();
    match key.as_str() {
        "cpu_temp" | "cputemp" => OverviewTileKind::CpuTemp,
        "gpu_temp" | "gputemp" => OverviewTileKind::GpuTemp,
        "gpu_hotspot" | "gpuhotspot" | "hotspot" => OverviewTileKind::GpuHotspot,
        "liquid_temp" | "liquidtemp" | "liquid" | "coolant" => OverviewTileKind::LiquidTemp,
        "cpu_load" | "cpuload" => OverviewTileKind::CpuLoad,
        "gpu_load" | "gpuload" => OverviewTileKind::GpuLoad,
        "ram_usage" | "ram" | "memory" => OverviewTileKind::RamUsage,
        "drive_temp" | "drivetemp" | "ssd_temp" | "nvme_temp" => OverviewTileKind::DriveTemp,
        "power_draw" | "power" | "wattage" => OverviewTileKind::PowerDraw,
        "cost_efficiency" | "cost" | "energy" | "energy_cost" => OverviewTileKind::CostEfficiency,
        "net_down" | "download" => OverviewTileKind::NetDown,
        "net_up" | "upload" => OverviewTileKind::NetUp,
        _ => {
            let lower = trimmed.to_ascii_lowercase();
            let unit = if lower.contains("temperature") {
                "°C"
            } else if lower.contains("fan") {
                "RPM"
            } else if lower.contains("load") || lower.contains("control") {
                "%"
            } else if lower.contains("power") {
                "W"
            } else {
                ""
            };
            OverviewTileKind::CustomSensor {
                sensor_id: trimmed.to_string(),
                label: label
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(trimmed)
                    .to_string(),
                unit: unit.to_string(),
            }
        }
    }
}

fn convert_migrated_overview_tile(
    mt: &crate::migrate::MigratedOverviewTile,
) -> Option<OverviewTile> {
    let ttype = mt.tile_type.trim().replace('-', "_").to_ascii_lowercase();
    let kind = match ttype.as_str() {
        "lighting" | "rig" | "stage" => OverviewTileKind::Lighting,
        "profiles" | "presets" => OverviewTileKind::Profiles,
        "fans" | "cooling" => OverviewTileKind::Fans,
        "hardware" | "devices" => OverviewTileKind::Hardware,
        "desk_display" | "desk" | "clock" => OverviewTileKind::DeskDisplay,
        "lookbook" | "harmonies" => OverviewTileKind::Lookbook,
        "sensor" | "custom_sensor" => {
            let first_sensor = mt.sensors.first().map(String::as_str).unwrap_or("");
            if first_sensor.trim().is_empty() {
                return None;
            }
            parse_migrated_sensor_tile_kind(first_sensor, mt.label.as_deref())
        }
        other => parse_migrated_sensor_tile_kind(other, mt.label.as_deref()),
    };
    let style = parse_migrated_tile_style(mt.style.as_deref());
    Some(OverviewTile::with_dims(
        mt.id.clone(),
        kind,
        mt.w.clamp(1, 4),
        mt.h.clamp(1, 3),
        style,
    ))
}

/// Applies migrated Python Airglow settings, zones, presets, curves, fan channels,
/// automations, active scene, overview layout, and layered Studio effects onto `cfg`.
pub fn apply_migrated_data(cfg: &mut AppConfig, data: &MigratedData) {
    let _ = apply_migrated_data_with_warnings(cfg, data);
}

/// Same as [`apply_migrated_data`], returning non-fatal migration warnings (such as
/// dropped unknown preset fan curves, widened `AppFocused` triggers, or clamped LED counts).
pub fn apply_migrated_data_with_warnings(cfg: &mut AppConfig, data: &MigratedData) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Some(design) = &data.design {
        cfg.settings.design = parse_design_id(design);
    }
    if let Some(lhm_url) = &data.lhm_url {
        cfg.settings.lhm_url = lhm_url.clone();
    }
    if let Some(openrgb_enabled) = data.openrgb_enabled {
        cfg.settings.openrgb_enabled = openrgb_enabled;
    }
    if let Some(openrgb_host) = &data.openrgb_host {
        cfg.settings.openrgb_host = openrgb_host.clone();
    }
    if let Some(openrgb_port) = data.openrgb_port {
        cfg.settings.openrgb_port = openrgb_port;
    }
    if let Some(temp_source) = &data.temp_source {
        cfg.settings.temp_source = parse_temp_source(temp_source);
    }
    if let Some(temp_unit) = &data.temp_unit {
        cfg.settings.temp_unit = if temp_unit.eq_ignore_ascii_case("F") {
            TempUnit::F
        } else {
            TempUnit::C
        };
    }
    if let Some(energy_price) = data.energy_price {
        cfg.settings.energy_price_eur_kwh = energy_price;
    }
    if let Some(failsafe) = data.fan_failsafe_duty {
        cfg.settings.fan_failsafe_duty = failsafe.clamp(MIN_FAN_DUTY, 100);
    }
    if let Some(max_step) = data.fan_max_step {
        cfg.settings.fan_max_step = max_step;
    }
    if let Some(sleep_off) = data.lights_off_on_sleep {
        cfg.settings.lights_off_on_sleep = sleep_off;
    }
    if let Some(lock_off) = data.lights_off_on_lock {
        cfg.settings.lights_off_on_lock = lock_off;
    }

    let min_duty = cfg.settings.fan_min_duty.min(MIN_FAN_DUTY);
    for (name, pts) in &data.fan_curves {
        let converted: Vec<CurvePoint> = pts
            .iter()
            .map(|&[temp, duty]| CurvePoint {
                temp,
                duty: duty.clamp(min_duty, 100),
            })
            .collect();
        if converted.len() >= 2 {
            cfg.fan_curves.insert(name.clone(), converted);
        }
    }

    if !data.fan_channels.is_empty() {
        cfg.fan_channels.clear();
        for (sid, ch) in &data.fan_channels {
            let mode = match ch.mode.as_str() {
                "curve" => FanChannelMode::Curve,
                "steady" => FanChannelMode::Steady {
                    duty: ch.duty.unwrap_or(60).clamp(min_duty, 100),
                },
                _ => FanChannelMode::Auto,
            };
            if mode != FanChannelMode::Auto {
                cfg.fan_channels.insert(sid.clone(), mode);
            }
        }
    }

    // Convert Studio effects BEFORE zones, presets, and active_scene so `fx:<id>` references
    // resolve directly to their migrated LayerStack!
    for fx in &data.studio_effects {
        if !fx.is_layered || fx.layers.is_empty() {
            continue;
        }
        let mut layers = Vec::new();
        let mut next_id = 1u64;
        for ml in &fx.layers {
            let kind = match ml.kind.to_ascii_lowercase().as_str() {
                "solid" => LayerKind::Solid,
                "gradient" => LayerKind::Gradient,
                "rainbow" | "cycle" => LayerKind::Rainbow,
                "plasma" => LayerKind::Plasma,
                "wave" => LayerKind::Wave,
                "scanner" => LayerKind::Scanner,
                "comet" => LayerKind::Comet,
                "chase" => LayerKind::Chase,
                "sparkles" => LayerKind::Sparkles,
                "pulse" | "breathing" => LayerKind::Breathing,
                "beat" => LayerKind::Beat,
                "spectrum" => LayerKind::Spectrum,
                "bass" => LayerKind::Bass,
                _ => LayerKind::Gradient,
            };
            let blend = match ml.blend.to_ascii_lowercase().as_str() {
                "add" => BlendMode::Add,
                "screen" => BlendMode::Screen,
                "multiply" => BlendMode::Multiply,
                _ => BlendMode::Normal,
            };
            let mut layer = Layer::preset(next_id, kind);
            next_id += 1;
            layer.enabled = ml.enabled;
            layer.opacity = ml.opacity.min(100);
            layer.blend = blend;
            if let Some(c) = ml.color.or_else(|| ml.colors.first().copied()) {
                layer.color = c;
            }
            if let Some(s) = ml.secondary.or_else(|| ml.colors.get(1).copied()) {
                layer.secondary = s;
            }
            if let Some(sp) = ml.speed {
                layer.speed = sp;
            }
            if let Some(ang) = ml.angle {
                layer.angle = ang % 360;
            }
            if let Some(sc) = ml.scale {
                layer.scale = sc;
            }
            layer.reverse = ml.reverse;
            layers.push(layer);
        }
        if layers.is_empty() {
            continue;
        }
        let mut stack = LayerStack {
            name: fx.name.clone(),
            master_speed: 100,
            layers,
            next_id,
        };
        normalize_layer_stack(&mut stack);
        let saved = SavedStudioEffect {
            id: fx.id.clone(),
            name: fx.name.clone(),
            stack,
        };
        if let Some(slot) = cfg.studio_effects.iter_mut().find(|e| e.id == saved.id) {
            *slot = saved;
        } else if cfg.studio_effects.len() < MAX_CONFIG_STUDIO_EFFECTS {
            cfg.studio_effects.push(saved);
        }
    }

    if !data.zones.is_empty() {
        cfg.zones.clear();
        cfg.scene.zone_overrides.clear();
        for z in &data.zones {
            let mut layout = match &z.layout {
                MigratedZoneLayout::Fans {
                    fans,
                    leds_per_fan,
                    x,
                    y,
                    angle,
                    size,
                    reverse,
                } => {
                    if *fans > MAX_ZONE_FANS || *leds_per_fan > MAX_ZONE_LEDS_PER_FAN {
                        warnings.push(format!(
                            "Zone '{}' LED count ({fans} fans × {leds_per_fan} LEDs) exceeded maximum ({MAX_ZONE_FANS}×{MAX_ZONE_LEDS_PER_FAN}); clamped.",
                            z.name
                        ));
                    }
                    ZoneLayout::Fans {
                        fans: *fans,
                        leds_per_fan: *leds_per_fan,
                        x: *x,
                        y: *y,
                        angle: *angle,
                        size: *size,
                        reverse: *reverse,
                    }
                }
                MigratedZoneLayout::Strip {
                    leds,
                    x,
                    y,
                    angle,
                    length,
                    reverse,
                } => {
                    if *leds > MAX_ZONE_STRIP_LEDS {
                        warnings.push(format!(
                            "Zone '{}' LED count ({leds}) exceeded strip maximum ({MAX_ZONE_STRIP_LEDS}); clamped.",
                            z.name
                        ));
                    }
                    ZoneLayout::Strip {
                        leds: *leds,
                        x: *x,
                        y: *y,
                        angle: *angle,
                        length: *length,
                        reverse: *reverse,
                    }
                }
                MigratedZoneLayout::Matrix {
                    leds,
                    rows,
                    cols,
                    x,
                    y,
                    angle,
                    length,
                    reverse,
                    map,
                } => {
                    if *leds > MAX_ZONE_MATRIX_LEDS
                        || *rows > MAX_ZONE_MATRIX_DIM
                        || *cols > MAX_ZONE_MATRIX_DIM
                    {
                        warnings.push(format!(
                            "Zone '{}' matrix LED count ({leds}, {rows}×{cols}) exceeded maximum ({MAX_ZONE_MATRIX_LEDS}, {MAX_ZONE_MATRIX_DIM}×{MAX_ZONE_MATRIX_DIM}); clamped.",
                            z.name
                        ));
                    }
                    ZoneLayout::Matrix {
                        leds: *leds,
                        rows: *rows,
                        cols: *cols,
                        x: *x,
                        y: *y,
                        angle: *angle,
                        length: *length,
                        reverse: *reverse,
                        map: map.clone(),
                    }
                }
            };
            layout.normalize();
            cfg.zones.push(ZoneConfig {
                id: z.id.clone(),
                name: z.name.clone(),
                enabled: z.enabled,
                color_order: parse_color_order(&z.color_order),
                layout,
            });
            if let Some(ov) = &z.override_effect {
                let studio_stack = resolve_migrated_fx_stack(&ov.effect, &cfg.studio_effects)
                    .map(|(_, stack)| stack);
                cfg.scene.zone_overrides.insert(
                    z.id.clone(),
                    ZoneOverride {
                        effect: parse_effect_id(&ov.effect),
                        params: convert_migrated_params(&ov.params),
                        studio_stack,
                    },
                );
            }
        }
    }

    if !data.presets.is_empty() {
        cfg.presets = data
            .presets
            .iter()
            .map(|p| {
                let fan_curve = match p
                    .fan_curve
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                {
                    None => String::new(),
                    Some(c) if cfg.fan_curves.contains_key(c) => c.to_string(),
                    Some(c) => {
                        warnings.push(format!(
                            "Preset '{}' referenced unknown fan curve '{c}'; leaving fan curve unchanged.",
                            p.name
                        ));
                        String::new()
                    }
                };
                let studio_stack = resolve_migrated_fx_stack(&p.effect, &cfg.studio_effects)
                    .map(|(_, stack)| stack);
                Preset {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    description: p.description.clone().unwrap_or_default(),
                    effect: parse_effect_id(&p.effect),
                    params: convert_migrated_params(&p.params),
                    brightness: p.brightness.min(100),
                    fan_curve,
                    studio_stack,
                    zone_overrides: BTreeMap::new(),
                }
            })
            .collect();
    }

    if !data.automations.is_empty() {
        cfg.automations = data
            .automations
            .iter()
            .map(|a| {
                let trigger = match &a.trigger {
                    MigratedTrigger::TimeWindow {
                        start_hour,
                        start_min,
                        end_hour,
                        end_min,
                        days,
                    } => {
                        let mut mask = 0u8;
                        for &d in days {
                            if d < 7 {
                                mask |= 1u8 << d;
                            }
                        }
                        if mask == 0 {
                            mask = ALL_DAYS_MASK;
                        }
                        Trigger::TimeWindow {
                            start_hour: *start_hour,
                            start_min: *start_min,
                            end_hour: *end_hour,
                            end_min: *end_min,
                            days_mask: mask,
                        }
                    }
                    MigratedTrigger::AppRunning { exe } => Trigger::AppRunning {
                        exe: crate::automations::normalize_exe_name(exe),
                    },
                    MigratedTrigger::AppFocused { exe } => {
                        warnings.push(format!(
                            "Automation '{}' used foreground-focus trigger for '{exe}'; widened to running-process trigger.",
                            a.id
                        ));
                        Trigger::AppRunning {
                            exe: crate::automations::normalize_exe_name(exe),
                        }
                    }
                    MigratedTrigger::Idle { minutes } => Trigger::Idle { minutes: *minutes },
                    MigratedTrigger::Locked => Trigger::Locked,
                    MigratedTrigger::TempAbove { source, temp_c } => Trigger::TempAbove {
                        source: parse_temp_source(source),
                        temp_c: *temp_c,
                    },
                };
                let action = match &a.action {
                    MigratedAction::ApplyPreset { preset } => Action::ApplyPreset {
                        preset: preset.clone(),
                    },
                    MigratedAction::LightsOff => Action::LightsOff,
                    MigratedAction::Dim { brightness } => Action::Dim {
                        brightness: *brightness,
                    },
                    MigratedAction::FanCurve { curve } => Action::FanCurve {
                        curve: curve.clone(),
                    },
                };
                AutomationRule {
                    id: a.id.clone(),
                    enabled: a.enabled,
                    trigger,
                    action,
                }
            })
            .collect();
    }

    if let Some(sc) = &data.active_scene {
        cfg.scene.on = sc.on;
        cfg.scene.brightness = sc.brightness.min(100);
        cfg.scene.effect = parse_effect_id(&sc.effect);
        cfg.scene.params = convert_migrated_params(&sc.params);
        if let Some((saved_id, stack)) = resolve_migrated_fx_stack(&sc.effect, &cfg.studio_effects)
        {
            cfg.scene.active_studio_effect = Some(saved_id);
            cfg.scene.studio_stack = stack;
        } else {
            cfg.scene.active_studio_effect = None;
        }
    }

    if let Some(active_curve) = &data.active_curve
        && cfg.fan_curves.contains_key(active_curve)
    {
        cfg.active_curve = active_curve.clone();
    }
    if let Some(active_preset) = &data.active_preset {
        cfg.active_preset = Some(active_preset.clone());
    }

    if !data.overview.pins.is_empty() {
        let mut pins = Vec::with_capacity(data.overview.pins.len());
        for raw in &data.overview.pins {
            let trimmed = raw.trim();
            let key = trimmed.strip_prefix("auto/").unwrap_or(trimmed).trim();
            if !key.is_empty() && !pins.iter().any(|p| p == key) {
                pins.push(key.to_string());
            }
        }
        if !pins.is_empty() {
            cfg.appearance.header_pins = pins;
        }
    }

    if let Some(ws_raw) = data
        .overview
        .active_workspace
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let target_slug = slugify_id(ws_raw, "default");
        if let Some(existing) = cfg
            .overview_workspaces
            .iter()
            .find(|w| w.id == ws_raw || w.id == target_slug || w.name.eq_ignore_ascii_case(ws_raw))
        {
            cfg.active_workspace_id = existing.id.clone();
        } else if let Some(tpl) = OverviewWorkspace::starter_templates_slice()
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(ws_raw) || t.name.eq_ignore_ascii_case(ws_raw))
        {
            let ws_id = tpl.id.clone();
            cfg.overview_workspaces.push(tpl.clone());
            cfg.active_workspace_id = ws_id;
        } else if cfg.overview_workspaces.len() == 1
            && cfg.overview_workspaces[0].id == "default"
            && !data.overview.tiles.is_empty()
        {
            cfg.overview_workspaces[0].id = target_slug.clone();
            cfg.overview_workspaces[0].name = ws_raw.to_string();
            cfg.active_workspace_id = target_slug;
        } else {
            cfg.overview_workspaces.push(OverviewWorkspace {
                id: target_slug.clone(),
                cooling: false,
                name: ws_raw.to_string(),
                tiles: OverviewWorkspace::default_workspace().tiles,
            });
            cfg.active_workspace_id = target_slug;
        }
    }

    if !data.overview.tiles.is_empty() {
        let converted_tiles: Vec<OverviewTile> = data
            .overview
            .tiles
            .iter()
            .filter_map(convert_migrated_overview_tile)
            .collect();
        if !converted_tiles.is_empty() {
            cfg.active_workspace_mut().tiles = converted_tiles;
        }
    }

    warnings
}

#[cfg(test)]
mod tests {

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_home_requires_an_absolute_path_and_defaults_to_native_sensors() {
        let home = Some(PathBuf::from("/home/sample"));
        assert_eq!(xdg_home(Some("relative".into()), home.clone(), ".config"), PathBuf::from("/home/sample/.config"));
        assert_eq!(xdg_home(Some("/custom".into()), home, ".config"), PathBuf::from("/custom"));
        assert_eq!(xdg_home(None, None, ".cache"), PathBuf::from("/dev/null"));
        assert!(AppSettings::default().lhm_url.is_empty());
        assert!(!AppSettings::default().demo_mode);
    }

    #[test]
    fn simulated_sensors_are_opt_in_and_explicit_choices_survive_reload() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.settings.demo_mode);
        cfg.settings.demo_mode = true;
        let mut reloaded: AppConfig =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        reloaded.normalize();
        assert!(reloaded.settings.demo_mode);
    }

    #[test]
    fn conflict_warnings_hide_per_app_case_insensitively() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.is_conflict_warning_hidden("Logitech G HUB"));
        assert!(cfg.set_conflict_warning_hidden("Logitech G HUB", true));
        assert!(!cfg.set_conflict_warning_hidden("logitech g hub", true));
        assert!(cfg.is_conflict_warning_hidden("LOGITECH G HUB"));
        assert!(!cfg.is_conflict_warning_hidden("Corsair iCUE"));
        assert!(!cfg.set_conflict_warning_hidden("  ", true));
        assert!(cfg.set_conflict_warning_hidden("logitech g hub", false));
        assert!(cfg.hidden_conflict_warnings.is_empty());
        assert!(!cfg.set_conflict_warning_hidden("Logitech G HUB", false));
    }

    #[test]
    fn hidden_conflict_warnings_default_and_normalize() {
        let json = serde_json::to_value(AppConfig::default()).unwrap();
        let mut obj = json.as_object().unwrap().clone();
        obj.remove("hidden_conflict_warnings");
        let mut cfg: AppConfig = serde_json::from_value(obj.into()).unwrap();
        assert!(cfg.hidden_conflict_warnings.is_empty());

        cfg.hidden_conflict_warnings = vec![
            " Logitech G HUB ".into(),
            "".into(),
            "logitech g hub".into(),
            "Corsair iCUE".into(),
        ];
        cfg.normalize();
        assert_eq!(
            cfg.hidden_conflict_warnings,
            vec!["Logitech G HUB".to_string(), "Corsair iCUE".to_string()]
        );
    }

    #[test]
    fn normalize_repairs_missing_or_empty_fan_curves() {
        let mut cfg = AppConfig::default();
        cfg.fan_curves.clear();
        cfg.active_curve = "custom".to_string();
        cfg.normalize();
        assert!(cfg.fan_curves.contains_key("balanced"));
        assert_eq!(cfg.active_curve, "balanced");

        let mut cfg = AppConfig::default();
        cfg.fan_curves.insert("custom".to_string(), Vec::new());
        cfg.active_curve = "custom".to_string();
        cfg.normalize();
        assert!(!cfg.fan_curves.contains_key("custom"));
        assert_eq!(cfg.active_curve, "balanced");
    }
    #[test]
    fn hex_parsing_rejects_non_ascii_instead_of_panicking() {
        assert_eq!(super::parse_hex_rgb("#ö1"), None);
        assert_eq!(super::parse_hex_rgb("123ä4"), None);
        assert_eq!(super::parse_hex_rgb("#f48fb1"), Some([0xf4, 0x8f, 0xb1]));
        assert_eq!(super::parse_hex_rgb("fff"), Some([255, 255, 255]));
    }

    use super::*;

    #[test]
    fn chapters_upgrade_keeps_the_entire_36_rig_and_is_idempotent() {
        let mut old = AppConfig::default();
        old.settings.design = DesignId::Aurora;
        old.settings.temp_unit = TempUnit::F;
        old.active_curve = "silent".into();
        old.create_workspace("Cooling", Some("gaming")).unwrap();
        old.active_workspace_mut().id = "chapters-cooling".into();
        old.active_workspace_id = "chapters-cooling".into();
        old.active_workspace_mut().tiles.reverse();
        let mut json = serde_json::to_value(&old).unwrap();
        json.as_object_mut().unwrap().remove("chapters_initialized");
        for w in json["overview_workspaces"].as_array_mut().unwrap() {
            w.as_object_mut().unwrap().remove("cooling_template");
        }
        let mut cfg: AppConfig = serde_json::from_value(json).unwrap();
        cfg.introduce_chapters();
        assert_eq!(cfg.settings.design, DesignId::Chapters);
        assert_eq!(cfg.active_workspace().name, "Cooling 2");
        assert!(cfg.active_workspace().cooling);
        assert_eq!(&cfg.overview_workspaces[1..], old.overview_workspaces.as_slice());
        let new_id = cfg.active_workspace_id.clone();
        assert!(cfg.switch_workspace("chapters-cooling"));
        assert!(cfg.delete_workspace(&new_id));
        cfg.settings.design = DesignId::Aurora;
        let mut saved: AppConfig = serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        saved.introduce_chapters();
        old.chapters_initialized = true;
        assert_eq!(serde_json::to_value(saved).unwrap(), serde_json::to_value(old).unwrap());
    }

    #[test]
    fn legacy_cooling_panels_become_independent_saved_tiles() {
        use OverviewTileKind as Kind;
        let mut cfg = AppConfig::default();
        cfg.introduce_chapters();
        let ws = cfg.active_workspace_mut();
        ws.name = "My rig".into();
        ws.tiles.drain(..2);
        ws.tiles.reverse();
        let previous = ws.tiles.clone();
        let mut saved = serde_json::to_value(&cfg).unwrap();
        let old = saved["overview_workspaces"][0].as_object_mut().unwrap();
        old.remove("cooling_template");
        old.insert("cooling".into(), true.into());
        let mut cfg: AppConfig = serde_json::from_value(saved).unwrap();
        cfg.normalize();
        let ws = cfg.active_workspace();
        assert_eq!(ws.name, "My rig");
        assert_eq!(ws.tiles[0].kind, Kind::Temperatures);
        assert_eq!(ws.tiles[1].kind, Kind::FanCurve);
        assert_eq!(ws.tiles[2..], previous);
        assert!(ws.shows(&Kind::CpuTemp) && ws.shows(&Kind::Fans));
        assert!(cfg.reorder_overview_tile_to("fan-curve-1", 3));
        assert!(cfg.resize_overview_tile("fan-curve-1", 3, 2));
        assert!(cfg.remove_overview_tile("temperatures-1"));
        let reload = |cfg: &AppConfig| {
            serde_json::from_slice::<AppConfig>(&serde_json::to_vec(cfg).unwrap())
                .unwrap()
                .normalized()
        };
        let mut loaded = reload(&cfg);
        assert_eq!(loaded.active_workspace(), cfg.active_workspace());
        assert!(!loaded.active_workspace().shows(&Kind::CpuTemp));
        assert!(!loaded.active_workspace().shows(&Kind::Fans));
        assert!(loaded.remove_overview_tile("fan-curve-1"));
        let mut loaded = reload(&loaded);
        assert_eq!(loaded.active_workspace().tiles, previous);
        loaded.reset_active_workspace();
        assert_eq!(
            loaded.active_workspace().tiles,
            OverviewWorkspace::cooling_workspace().tiles
        );
        loaded.create_workspace("New", None).unwrap();
        for kind in [Kind::FanCurve, Kind::Temperatures] {
            assert!(Kind::BUILTIN_CONTROLS.contains(&kind));
            let id = loaded.add_overview_tile(kind).unwrap();
            let tile = loaded.active_workspace().tiles.last().unwrap();
            assert_eq!((tile.span, tile.rows), (2, 2));
            assert!(loaded.remove_overview_tile(&id));
        }
    }

    #[test]
    fn chapters_respects_alternative_looks_capacity_and_workspace_reset() {
        let mut cfg = AppConfig::default();
        cfg.settings.design = DesignId::Contrast;
        cfg.introduce_chapters();
        assert_eq!(cfg.settings.design, DesignId::Contrast);
        assert_eq!(cfg.overview_workspaces.len(), 1);
        let id = cfg.create_workspace("Thermals", Some("chapters-cooling")).unwrap();
        assert!(cfg.active_workspace().cooling);
        cfg.rename_workspace(&id, "Studio");
        cfg.active_workspace_mut().tiles.clear();
        cfg.reset_active_workspace();
        assert_eq!(cfg.active_workspace().tiles, OverviewWorkspace::cooling_workspace().tiles);
        assert_eq!(cfg.active_workspace().name, "Studio");
        let mut full = AppConfig::default();
        while full.can_create_workspace() {
            full.create_workspace("Layout", None).unwrap();
        }
        let workspaces = full.overview_workspaces.clone();
        let active = full.active_workspace_id.clone();
        full.introduce_chapters();
        assert_eq!(full.overview_workspaces, workspaces);
        assert_eq!(full.active_workspace_id, active);
    }

    #[test]
    fn all_designs_have_distinct_names_and_valid_color_order() {
        assert_eq!(DesignId::ALL.len(), 16);
        assert_eq!(parse_design_id("chapters"), DesignId::Chapters);
        assert_eq!(DesignId::default(), DesignId::Chapters);
        assert_eq!(DesignId::ALL[0], DesignId::Chapters);
        assert_eq!(parse_design_id("aurora"), DesignId::Aurora);
        assert_eq!(parse_design_id("nightlight"), DesignId::Nightlight);
        assert_eq!(parse_design_id("firefly"), DesignId::Firefly);
        assert_eq!(AppSettings::default().design, DesignId::Chapters);
        let mut labels: Vec<&str> = DesignId::ALL.iter().map(|d| d.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), DesignId::ALL.len());
        assert_eq!(ColorOrder::Grb.reorder([10, 20, 30]), [20, 10, 30]);
        assert_eq!(TempUnit::C.format_temp(50.0), "50°C");
        assert_eq!(TempUnit::F.format_temp(50.0), "122°F");
    }

    #[test]
    fn config_roundtrip_temp_dir() {
        let dir = std::env::temp_dir().join(format!("airglow_cfg_test_{}", std::process::id()));
        let store = ConfigStore::new(&dir);
        let cfg = AppConfig::default();
        store.save(&cfg).expect("save");
        let loaded = store.load_or_default();
        assert_eq!(loaded, cfg);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_save_compacts_large_matrix_profiles_without_losing_wiring() {
        let dir = repair_test_dir("compact_matrices");
        let store = ConfigStore::new(&dir);
        let cfg = AppConfig {
            zones: (0..MAX_CONFIG_ZONES)
                .map(|index| ZoneConfig {
                    id: format!("openrgb:panel:sn-{index}/z0"),
                    name: format!("Panel {index}"),
                    enabled: true,
                    color_order: ColorOrder::Rgb,
                    layout: ZoneLayout::Matrix {
                        leds: 4096,
                        rows: 64,
                        cols: 64,
                        x: 0.8,
                        y: 0.5,
                        angle: 0.0,
                        length: 0.5,
                        reverse: false,
                        map: (0..4096).rev().collect(),
                    },
                })
                .collect(),
            ..AppConfig::default()
        };
        assert!(serde_json::to_vec_pretty(&cfg).unwrap().len() as u64 > MAX_CONFIG_FILE_BYTES);
        store.save(&cfg).expect("save compact matrix profile");
        assert!(fs::metadata(dir.join("config.json")).unwrap().len() <= MAX_CONFIG_FILE_BYTES);
        assert_eq!(store.load_or_default().zones, cfg.zones);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_save_refuses_oversized_compact_data_before_touching_existing_file() {
        let dir = repair_test_dir("oversized_save");
        let store = ConfigStore::new(&dir);
        let path = dir.join("config.json");
        let mut cfg = AppConfig::default();
        store.save(&cfg).unwrap();
        let previous = fs::read(&path).unwrap();
        assert_eq!(previous, serde_json::to_vec_pretty(&cfg).unwrap());

        cfg.settings.openrgb_host = "x".repeat(MAX_CONFIG_FILE_BYTES as usize);
        for pending_backup in [false, true] {
            store.unsaved_original.store(pending_backup, Ordering::SeqCst);
            let err = store.save(&cfg).unwrap_err();
            assert!(err.to_string().contains("4 MiB"));
            assert_eq!(fs::read(&path).unwrap(), previous);
            assert!(files_with_prefix(&dir, "config.json.corrupt-").is_empty());
            assert_eq!(store.unsaved_original.load(Ordering::SeqCst), pending_backup);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn profile_selection_starts_custom_and_preserves_existing_choices() {
        let fresh = AppConfig::default();
        assert_eq!(fresh.scene, SceneConfig::default());
        assert_eq!(fresh.scene.params.colors, [[255, 47, 180], [47, 91, 255]]);
        assert_eq!(fresh.active_curve, "balanced");
        assert!(fresh.active_preset.is_none());
        let mut existing = fresh;
        existing.active_preset = Some("balanced".to_owned());
        let raw = serde_json::to_string(&existing).unwrap();
        let loaded: AppConfig = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            loaded.normalized().active_preset.as_deref(),
            Some("balanced")
        );
    }

    #[test]
    fn preset_export_and_python_import_roundtrip() {
        let cfg = AppConfig::default();
        let json = export_preset_json(&cfg.presets[1]).expect("export");
        let imported = import_preset_json(&json).expect("import native");
        assert_eq!(imported, cfg.presets[1]);

        let py_json = r##"{
            "airglow_profile": 1,
            "id": "neon-dusk",
            "name": "Neon Dusk",
            "description": "Synthwave glow",
            "lighting": {
                "effect": "gradient",
                "brightness": 85,
                "params": { "colors": ["#ff2fb4", "#2f5bff"], "speed": 30, "angle": 45 }
            }
        }"##;
        let py_preset = import_preset_json(py_json).expect("import python");
        assert_eq!(py_preset.id, "neon-dusk");
        assert_eq!(py_preset.effect, EffectId::Gradient);
        assert_eq!(py_preset.brightness, 85);
        assert_eq!(py_preset.params.angle, 45);
    }

    #[test]
    fn legacy_config_json_deserializes_with_new_defaults() {
        // Simulate an older %APPDATA%\Airglow-rs\config.json missing appearance, saved_looks, and fan_hysteresis_c
        let mut legacy = serde_json::to_value(AppConfig::default()).expect("to_value");
        let obj = legacy.as_object_mut().expect("root object");
        obj.remove("appearance");
        obj.remove("saved_looks");
        obj.get_mut("settings")
            .and_then(|s| s.as_object_mut())
            .expect("settings")
            .remove("fan_hysteresis_c");

        let raw = serde_json::to_string(&legacy).expect("serialize legacy");
        let loaded: AppConfig = serde_json::from_str(&raw).expect("deserialize legacy config");
        assert_eq!(loaded.appearance, AppearanceConfig::default());
        assert_eq!(loaded.appearance.ui_fps_cap, 30);
        assert_eq!(loaded.appearance.pulse_window_mins, 5);
        assert_eq!(loaded.appearance.rig_style, RigStyle::Living);
        assert!(loaded.appearance.airflow_lines);
        assert!(loaded.appearance.spinning_fans);
        assert!(loaded.appearance.ambient_bloom);
        assert!(loaded.appearance.firefly_particles);
        assert!(!loaded.appearance.chapters_dark);
        assert!(!loaded.appearance.compact_density);
        assert_eq!(loaded.appearance.header_pins, vec!["cpu_temp", "gpu_temp"]);
        assert_eq!(loaded.saved_looks.len(), 4);
        assert!((loaded.settings.fan_hysteresis_c - 2.0).abs() < 1e-4);
    }

    #[test]
    fn appearance_normalization_and_effect_parsing() {
        let a = AppearanceConfig {
            ui_fps_cap: 120,
            pulse_window_mins: 9,
            ..AppearanceConfig::default()
        }
        .normalized();
        assert_eq!(a.ui_fps_cap, 60);
        assert_eq!(a.pulse_window_mins, 10);

        let b = AppearanceConfig {
            ui_fps_cap: 10,
            pulse_window_mins: 1,
            ..AppearanceConfig::default()
        }
        .normalized();
        assert_eq!(b.ui_fps_cap, 15);
        assert_eq!(b.pulse_window_mins, 1);

        assert_eq!(parse_effect_id("aurora"), EffectId::Aurora);
        assert_eq!(parse_effect_id("firefly_swarm"), EffectId::FireflySwarm);
        assert_eq!(parse_effect_id("celestialodyssey"), EffectId::CelestialOdyssey);
        assert_eq!(parse_effect_id("celestial-odyssey"), EffectId::CelestialOdyssey);
        assert_eq!(parse_effect_id("abyssalreef"), EffectId::AbyssalReef);
        assert_eq!(parse_effect_id("abyssal_reef"), EffectId::AbyssalReef);
        assert_eq!(parse_effect_id("tempestnocturne"), EffectId::TempestNocturne);
        assert_eq!(parse_effect_id("tempest-nocturne"), EffectId::TempestNocturne);
        assert_eq!(parse_effect_id("solargenesis"), EffectId::SolarGenesis);
        assert_eq!(parse_effect_id("solar_genesis"), EffectId::SolarGenesis);
        assert_eq!(parse_effect_id("meteor_shower"), EffectId::MeteorShower);
        assert_eq!(parse_effect_id("heatmap"), EffectId::Heatmap);
    }

    #[test]
    fn parse_and_format_hex_rgb_roundtrip() {
        assert_eq!(parse_hex_rgb("#f48fb1"), Some([0xf4, 0x8f, 0xb1]));
        assert_eq!(parse_hex_rgb("f48fb1"), Some([0xf4, 0x8f, 0xb1]));
        assert_eq!(parse_hex_rgb("  #F48FB1 "), Some([0xf4, 0x8f, 0xb1]));
        assert_eq!(parse_hex_rgb("#f8b"), Some([0xff, 0x88, 0xbb]));
        assert_eq!(parse_hex_rgb("zzzzzz"), None);
        assert_eq!(parse_hex_rgb("#12345"), None);
        assert_eq!(parse_hex_rgb(""), None);
        assert_eq!(format_hex_rgb([0xf4, 0x8f, 0xb1]), "#F48FB1");
        assert_eq!(format_hex_rgb([0, 15, 255]), "#000FFF");
        assert_eq!(
            parse_hex_rgb(&format_hex_rgb([0x7c, 0xe8, 0xc8])),
            Some([0x7c, 0xe8, 0xc8])
        );
    }

    #[test]
    fn overview_tile_crud_reorder_resize_and_style_cycling() {
        let mut cfg = AppConfig::default();
        let initial_len = cfg.active_workspace().tiles.len();
        assert!(initial_len >= 8);

        // Add built-in and custom sensors
        let net_id = cfg.add_overview_tile(OverviewTileKind::NetUp).unwrap();
        let custom_id = cfg.add_overview_tile(OverviewTileKind::CustomSensor {
            sensor_id: "/amdcpu/0/temperature/2".to_string(),
            label: "Tctl / Tdie".to_string(),
            unit: "°C".to_string(),
        }).unwrap();
        assert_eq!(cfg.active_workspace().tiles.len(), initial_len + 2);
        let custom_tile = cfg
            .active_workspace()
            .tiles
            .iter()
            .find(|t| t.id == custom_id)
            .expect("custom tile exists");
        assert_eq!(custom_tile.kind.label(), "Tctl / Tdie");
        assert_eq!(custom_tile.kind.category(), "Live Sensors");
        assert!(custom_tile.kind.is_sensor());
        assert!(!OverviewTileKind::Lighting.is_sensor());
        assert_eq!(OverviewTileKind::DeskDisplay.category(), "Controls");

        // Cycle span: 1 -> 2 -> 3 -> 4 -> 1
        assert_eq!(cfg.cycle_overview_tile_span(&net_id), Some(2));
        assert_eq!(cfg.cycle_overview_tile_span(&net_id), Some(3));
        assert_eq!(cfg.cycle_overview_tile_span(&net_id), Some(4));
        assert_eq!(cfg.cycle_overview_tile_span(&net_id), Some(1));

        // Toggle tall
        assert_eq!(cfg.toggle_overview_tile_tall(&net_id), Some(true));
        assert_eq!(cfg.toggle_overview_tile_tall(&net_id), Some(false));

        // Cycle style: Auto -> Number -> Gauge -> Graph -> Bar -> Auto
        assert_eq!(cfg.cycle_overview_tile_style(&net_id), Some(TileStyle::Number));
        assert_eq!(cfg.cycle_overview_tile_style(&net_id), Some(TileStyle::Gauge));
        assert_eq!(cfg.cycle_overview_tile_style(&net_id), Some(TileStyle::Graph));
        assert_eq!(cfg.cycle_overview_tile_style(&net_id), Some(TileStyle::Bar));
        assert_eq!(cfg.cycle_overview_tile_style(&net_id), Some(TileStyle::Auto));
        assert_eq!(TileStyle::Auto.label(), "Instrument");

        // Reorder tile backward and forward
        let pos_before = cfg
            .active_workspace()
            .tiles
            .iter()
            .position(|t| t.id == custom_id)
            .unwrap();
        assert!(cfg.move_overview_tile(&custom_id, -2));
        let pos_after = cfg
            .active_workspace()
            .tiles
            .iter()
            .position(|t| t.id == custom_id)
            .unwrap();
        assert_eq!(pos_after, pos_before - 2);
        assert!(cfg.move_overview_tile(&custom_id, 1));
        let pos_fwd = cfg
            .active_workspace()
            .tiles
            .iter()
            .position(|t| t.id == custom_id)
            .unwrap();
        assert_eq!(pos_fwd, pos_before - 1);

        // Remove tile
        assert!(cfg.remove_overview_tile(&custom_id));
        assert!(!cfg.remove_overview_tile(&custom_id));
        assert_eq!(cfg.active_workspace().tiles.len(), initial_len + 1);
    }

    #[test]
    fn overview_tile_capacity_rejects_without_mutation_and_recovers_after_removal() {
        let mut cfg = AppConfig::default();
        for _ in cfg.active_workspace().tiles.len()..36 {
            assert!(cfg.active_workspace().can_add_tile());
            assert!(cfg.add_overview_tile(OverviewTileKind::NetUp).is_some());
        }
        let full = cfg.active_workspace().clone();
        assert_eq!(full.tiles.len(), 36);
        assert!(!full.can_add_tile());
        assert!(OverviewWorkspace::tile_limit_message().contains("36"));
        let custom = OverviewTileKind::CustomSensor {
            sensor_id: "/cpu/0/load/0".into(),
            label: "Total CPU".into(),
            unit: "%".into(),
        };
        assert_eq!(cfg.add_overview_tile(custom.clone()), None);
        assert_eq!(cfg.active_workspace(), &full);
        assert!(cfg.remove_overview_tile(&full.tiles[0].id));
        let id = cfg.add_overview_tile(custom).unwrap();
        assert_eq!(cfg.active_workspace().tiles.last().unwrap().id, id);
    }

    #[test]
    fn overview_tile_capacity_retains_larger_imported_workspaces() {
        let mut cfg = AppConfig::default();
        let tiles = &mut cfg.active_workspace_mut().tiles;
        for i in tiles.len()..MAX_WORKSPACE_TILES {
            tiles.push(OverviewTile::new(
                format!("import-{i}"),
                OverviewTileKind::NetUp,
            ));
        }
        cfg.normalize();
        let imported = cfg.active_workspace().clone();
        assert_eq!(imported.tiles.len(), MAX_WORKSPACE_TILES);
        assert_eq!(cfg.add_overview_tile(OverviewTileKind::CpuTemp), None);
        assert_eq!(cfg.active_workspace(), &imported);
        cfg.create_workspace("New workspace", None).unwrap();
        assert!(cfg.add_overview_tile(OverviewTileKind::CpuTemp).is_some());
        assert_eq!(cfg.overview_workspaces[0], imported);
    }

    #[test]
    fn default_bento_workspace_is_4x4_sixteen_cells_and_upgrades_v21_default() {
        let ws = OverviewWorkspace::default_workspace();
        assert_eq!(ws.tiles.len(), 11);
        let total_cells: usize = ws
            .tiles
            .iter()
            .map(|t| (t.span as usize) * (t.rows as usize))
            .sum();
        assert_eq!(total_cells, 16);

        // Verify key default dimensions and styles
        assert_eq!(ws.tiles[0].kind, OverviewTileKind::Lighting);
        assert_eq!((ws.tiles[0].span, ws.tiles[0].rows, ws.tiles[0].tall), (2, 2, true));
        assert_eq!(ws.tiles[1].kind, OverviewTileKind::CpuTemp);
        assert_eq!(ws.tiles[1].style, TileStyle::Number);
        assert_eq!(ws.tiles[3].kind, OverviewTileKind::CpuLoad);
        assert_eq!(ws.tiles[3].style, TileStyle::Gauge);
        assert_eq!(ws.tiles[4].kind, OverviewTileKind::GpuLoad);
        assert_eq!(ws.tiles[4].style, TileStyle::Gauge);
        assert_eq!(ws.tiles[5].kind, OverviewTileKind::Profiles);
        assert_eq!((ws.tiles[5].span, ws.tiles[5].rows, ws.tiles[5].tall), (2, 1, false));
        assert_eq!(ws.tiles[6].kind, OverviewTileKind::PowerDraw);
        assert_eq!((ws.tiles[6].span, ws.tiles[6].rows), (2, 1));
        assert_eq!(ws.tiles[7].kind, OverviewTileKind::Fans);
        assert_eq!((ws.tiles[7].span, ws.tiles[7].rows), (1, 1));

        assert_eq!(OverviewTileKind::Lighting.default_rows(), 2);
        assert_eq!(OverviewTileKind::Lighting.default_span(), 2);
        assert_eq!(OverviewTileKind::Profiles.default_rows(), 1);
        assert_eq!(OverviewTileKind::Profiles.default_span(), 2);
        assert_eq!(OverviewTileKind::PowerDraw.default_span(), 2);
        assert_eq!(OverviewTileKind::CostEfficiency.default_span(), 2);
        assert_eq!(OverviewTileKind::Fans.default_span(), 1);
        assert_eq!(OverviewTileKind::GpuLoad.default_span(), 1);

        // Legacy tile JSON without `rows` initializes rows from `tall`
        let raw_tall = r#"{"id":"lighting-1","kind":{"type":"lighting"},"span":2,"tall":true}"#;
        let parsed_tall: OverviewTile = serde_json::from_str(raw_tall).expect("parse tall tile");
        assert_eq!(parsed_tall.rows, 2);
        assert!(parsed_tall.tall);

        let raw_short = r#"{"id":"fans-1","kind":{"type":"fans"},"span":1,"tall":false}"#;
        let parsed_short: OverviewTile = serde_json::from_str(raw_short).expect("parse short tile");
        assert_eq!(parsed_short.rows, 1);
        assert!(!parsed_short.tall);

        // Unedited v2.1 "my-workspace" (Profiles tall == true, missing GpuLoad) upgrades cleanly
        let mut legacy_cfg = AppConfig {
            overview_workspaces: vec![OverviewWorkspace {
                id: "my-workspace".to_string(),
                cooling: false,
                name: "My workspace".to_string(),
                tiles: vec![
                    OverviewTile::with_layout(
                        "lighting-1",
                        OverviewTileKind::Lighting,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "profiles-1",
                        OverviewTileKind::Profiles,
                        2,
                        true,
                        TileStyle::Auto,
                    ),
                    OverviewTile::with_layout(
                        "cpu-temp-1",
                        OverviewTileKind::CpuTemp,
                        1,
                        false,
                        TileStyle::Auto,
                    ),
                ],
            }],
            active_workspace_id: "my-workspace".to_string(),
            ..AppConfig::default()
        };
        legacy_cfg.normalize();
        assert_eq!(legacy_cfg.active_workspace().tiles.len(), 11);
        let upgraded_cells: usize = legacy_cfg
            .active_workspace()
            .tiles
            .iter()
            .map(|t| (t.span as usize) * (t.rows as usize))
            .sum();
        assert_eq!(upgraded_cells, 16);
    }

    #[test]
    fn reorder_overview_tile_to_and_2d_resize_clamp_and_sync_tall() {
        let mut cfg = AppConfig::default();
        let first_id = cfg.active_workspace().tiles[0].id.clone();
        let last_idx = cfg.active_workspace().tiles.len() - 1;

        // Same index and unknown ID return false
        assert!(!cfg.reorder_overview_tile_to(&first_id, 0));
        assert!(!cfg.reorder_overview_tile_to("nonexistent", 2));

        // Splice first tile to index 3
        assert!(cfg.reorder_overview_tile_to(&first_id, 3));
        assert_eq!(cfg.active_workspace().tiles[3].id, first_id);

        // Out-of-bounds target index clamps cleanly to last index
        assert!(cfg.reorder_overview_tile_to(&first_id, 999));
        assert_eq!(cfg.active_workspace().tiles[last_idx].id, first_id);

        // Splice back to index 0
        assert!(cfg.reorder_overview_tile_to(&first_id, 0));
        assert_eq!(cfg.active_workspace().tiles[0].id, first_id);

        // 2D resize clamps span to 1..=4, rows to 1..=3, and syncs tall = rows >= 2
        assert!(!cfg.resize_overview_tile("nonexistent", 2, 2));
        assert!(cfg.resize_overview_tile("cpu-temp-1", 10, 9));
        let resized = cfg
            .active_workspace()
            .tiles
            .iter()
            .find(|t| t.id == "cpu-temp-1")
            .unwrap();
        assert_eq!((resized.span, resized.rows, resized.tall), (4, 3, true));
        // Redundant identical resize returns false
        assert!(!cfg.resize_overview_tile("cpu-temp-1", 4, 3));

        // Shrinking to 0 clamps to 1x1 and clears tall
        assert!(cfg.resize_overview_tile("cpu-temp-1", 0, 0));
        let shrunk = cfg
            .active_workspace()
            .tiles
            .iter()
            .find(|t| t.id == "cpu-temp-1")
            .unwrap();
        assert_eq!((shrunk.span, shrunk.rows, shrunk.tall), (1, 1, false));
    }

    #[test]
    fn workspace_capacity_rejects_without_switching_and_recovers_after_removal() {
        let mut cfg = AppConfig::default();
        for i in 1..12 {
            assert!(cfg.can_create_workspace());
            cfg.create_workspace(&format!("Layout {i}"), Some("gaming"))
                .unwrap();
        }
        assert_eq!(cfg.overview_workspaces.len(), 12);
        assert!(!cfg.can_create_workspace());
        assert!(AppConfig::workspace_limit_message().contains("12"));
        let full = cfg.clone();
        assert_eq!(cfg.create_workspace("Overflow", None), None);
        assert_eq!(cfg, full);
        assert!(cfg.delete_workspace("default"));
        let id = cfg.create_workspace("New layout", None).unwrap();
        assert_eq!(cfg.active_workspace_id, id);
    }

    #[test]
    fn workspace_capacity_keeps_larger_imports_accessible() {
        let mut cfg = AppConfig::default();
        for i in 1..MAX_CONFIG_WORKSPACES {
            let mut workspace = OverviewWorkspace::default_workspace();
            workspace.id = format!("import-{i}");
            cfg.overview_workspaces.push(workspace);
        }
        cfg.normalize();
        assert_eq!(cfg.overview_workspaces.len(), MAX_CONFIG_WORKSPACES);
        assert!(cfg.switch_workspace("import-15"));
        let imported = cfg.clone();
        assert_eq!(cfg.create_workspace("Overflow", Some("gaming")), None);
        assert_eq!(cfg, imported);
    }

    #[test]
    fn workspace_lifecycle_templates_reset_and_normalization() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.overview_workspaces.len(), 1);
        assert_eq!(cfg.active_workspace_id, "default");

        // Cannot delete last workspace
        assert!(!cfg.delete_workspace("default"));

        // Starter templates exist
        let templates = OverviewWorkspace::starter_templates();
        let names: Vec<&str> = templates.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["Gaming", "Quiet Studio", "Thermal Lab", "Cooling"]);

        // Create workspace from template
        let gaming_id = cfg
            .create_workspace("Night Gaming", Some("gaming"))
            .unwrap();
        assert_eq!(cfg.active_workspace_id, gaming_id);
        assert_eq!(cfg.active_workspace().name, "Night Gaming");
        assert!(
            cfg.active_workspace()
                .tiles
                .iter()
                .any(|t| matches!(t.kind, OverviewTileKind::GpuHotspot))
        );

        // Rename workspace
        assert!(cfg.rename_workspace(&gaming_id, "FPS Rig"));
        assert_eq!(cfg.active_workspace().name, "FPS Rig");
        assert!(!cfg.rename_workspace(&gaming_id, "   "));

        // Modify & reset active workspace
        cfg.active_workspace_mut().tiles.clear();
        assert!(cfg.active_workspace().tiles.is_empty());
        cfg.reset_active_workspace();
        assert!(!cfg.active_workspace().tiles.is_empty());

        // Switch & delete
        assert!(cfg.switch_workspace("default"));
        assert_eq!(cfg.active_workspace_id, "default");
        assert!(cfg.delete_workspace(&gaming_id));
        assert_eq!(cfg.overview_workspaces.len(), 1);

        // Normalization repairs empty workspaces & invalid active_workspace_id
        cfg.overview_workspaces.clear();
        cfg.active_workspace_id = "nonexistent".to_string();
        cfg.normalize();
        assert_eq!(cfg.overview_workspaces.len(), 1);
        assert_eq!(cfg.active_workspace_id, "default");
        assert_eq!(cfg.update_channel, UpdateChannel::Stable);
        assert!(cfg.auto_check_updates);
        assert!(!cfg.fullscreen_fill_width);
    }

    #[test]
    fn ui_scale_presets_normalization_and_responsive_scale_factor() {
        assert_eq!(
            UI_SCALE_PRESETS,
            &[
                (0, "Auto"),
                (100, "100%"),
                (115, "115%"),
                (125, "125%"),
                (140, "140%"),
            ]
        );
        assert_eq!(AppearanceConfig::UI_SCALE_PRESETS, UI_SCALE_PRESETS);

        let mut auto_cfg = AppearanceConfig::default();
        assert_eq!(auto_cfg.ui_scale_pct, 0);
        auto_cfg.normalize();
        assert_eq!(auto_cfg.ui_scale_pct, 0);

        // Auto responsive HiDPI scaling uses clean quarter-step ratios (1.0 / 1.25 / 1.50)
        assert!((auto_cfg.resolve_scale_factor(1440.0) - 1.0).abs() < 1e-6); // 1440x900
        assert!((auto_cfg.resolve_scale_factor(1819.0) - 1.0).abs() < 1e-6);
        assert!((auto_cfg.resolve_scale_factor(1920.0) - 1.0).abs() < 1e-6); // 1920x1080 native 1:1
        assert!((auto_cfg.resolve_scale_factor(2199.0) - 1.0).abs() < 1e-6);
        assert!((auto_cfg.resolve_scale_factor(2200.0) - 1.25).abs() < 1e-6);
        assert!((auto_cfg.resolve_scale_factor(2560.0) - 1.25).abs() < 1e-6); // 2560x1440 -> 2048x1152 logical
        assert!((auto_cfg.resolve_scale_factor(3249.0) - 1.25).abs() < 1e-6);
        assert!((auto_cfg.resolve_scale_factor(3250.0) - 1.50).abs() < 1e-6);
        assert!((auto_cfg.resolve_scale_factor(3840.0) - 1.50).abs() < 1e-6); // 3840x2160 (4K)

        // Manual overrides ignore physical width and clamp to 0.85..=1.50
        for &(pct, expected) in &[
            (100u16, 1.00f32),
            (115, 1.15),
            (125, 1.25),
            (140, 1.40),
            (50, 0.85),
            (200, 1.50),
        ] {
            let manual = AppearanceConfig {
                ui_scale_pct: pct,
                ..AppearanceConfig::default()
            };
            assert!((manual.resolve_scale_factor(1440.0) - expected).abs() < 1e-6);
            assert!((manual.resolve_scale_factor(3840.0) - expected).abs() < 1e-6);
        }

        // Normalization preserves 0 (Auto) and clamps non-zero to 85..=150
        let mut low = AppearanceConfig {
            ui_scale_pct: 40,
            ..AppearanceConfig::default()
        };
        low.normalize();
        assert_eq!(low.ui_scale_pct, 85);

        let mut high = AppearanceConfig {
            ui_scale_pct: 250,
            ..AppearanceConfig::default()
        };
        high.normalize();
        assert_eq!(high.ui_scale_pct, 150);

        let mut app_cfg = AppConfig::default();
        app_cfg.appearance.ui_scale_pct = 180;
        app_cfg.normalize();
        assert_eq!(app_cfg.appearance.ui_scale_pct, 150);
    }

    #[test]
    fn auto_ui_scale_avoids_double_scaling_when_os_dpi_is_active() {
        let auto = AppearanceConfig::default();
        // 4K @ 150% Windows DPI (2560x1440 logical) -> stay 1.0 instead of 1.5 * 1.25 = 1.875
        assert!((auto.resolve_scale_factor_for_os_dpi(2560.0, 1.50) - 1.0).abs() < 1e-6);
        // 4K @ 125% Windows DPI (3072x1728 logical) -> stay 1.0
        assert!((auto.resolve_scale_factor_for_os_dpi(3072.0, 1.25) - 1.0).abs() < 1e-6);
        // 1440p @ 125% Windows DPI -> stay 1.0
        assert!((auto.resolve_scale_factor_for_os_dpi(2048.0, 1.25) - 1.0).abs() < 1e-6);
        // 1080p @ 150% Windows DPI -> stay 1.0
        assert!((auto.resolve_scale_factor_for_os_dpi(1280.0, 1.50) - 1.0).abs() < 1e-6);
        // Native 100% OS DPI keeps quarter-step HiDPI scaling for unscaled 1440p/4K displays
        assert!((auto.resolve_scale_factor_for_os_dpi(1920.0, 1.0) - 1.0).abs() < 1e-6);
        assert!((auto.resolve_scale_factor_for_os_dpi(2560.0, 1.0) - 1.25).abs() < 1e-6);
        assert!((auto.resolve_scale_factor_for_os_dpi(3840.0, 1.0) - 1.50).abs() < 1e-6);
        // Manual override applies regardless of OS DPI
        let manual = AppearanceConfig {
            ui_scale_pct: 115,
            ..AppearanceConfig::default()
        };
        assert!((manual.resolve_scale_factor_for_os_dpi(2560.0, 1.50) - 1.15).abs() < 1e-6);
    }

    #[test]
    fn tray_and_overview_animation_flags_default_true_and_roundtrip() {
        let def = AppConfig::default();
        assert!(def.settings.minimize_to_tray_on_close);
        assert!(def.appearance.overview_stage_animated);

        // Legacy JSON missing both new fields defaults both to true
        let mut legacy_val = serde_json::to_value(&def).unwrap();
        legacy_val["settings"]
            .as_object_mut()
            .unwrap()
            .remove("minimize_to_tray_on_close");
        legacy_val["appearance"]
            .as_object_mut()
            .unwrap()
            .remove("overview_stage_animated");
        let parsed: AppConfig = serde_json::from_value(legacy_val).unwrap();
        assert!(parsed.settings.minimize_to_tray_on_close);
        assert!(parsed.appearance.overview_stage_animated);

        // Explicit false values persist cleanly across serialization roundtrip
        let mut custom = def.clone();
        custom.settings.minimize_to_tray_on_close = false;
        custom.appearance.overview_stage_animated = false;
        let json = serde_json::to_string(&custom).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(!back.settings.minimize_to_tray_on_close);
        assert!(!back.appearance.overview_stage_animated);
    }

    #[test]
    fn window_state_and_global_hotkeys_defaults_normalization_and_roundtrip() {
        let def = AppConfig::default();
        assert_eq!(def.settings.global_hotkeys_enabled, cfg!(windows));
        assert_eq!(def.window_state, WindowState::default());

        // Legacy JSON missing global_hotkeys_enabled & window_state deserializes cleanly
        let mut legacy = serde_json::to_value(&def).unwrap();
        legacy["settings"]
            .as_object_mut()
            .unwrap()
            .remove("global_hotkeys_enabled");
        legacy.as_object_mut().unwrap().remove("window_state");
        let parsed: AppConfig = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed.settings.global_hotkeys_enabled, cfg!(windows));
        assert_eq!(parsed.window_state, WindowState::default());

        // Normalization clamps geometry and drops invalid off-screen coordinates
        let clamped = WindowState {
            width: Some(320.0),
            height: Some(9000.0),
            x: Some(99_999),
            y: Some(120),
            maximized: true,
            last_tab: Some(" Fans ".to_string()),
        }
        .normalized();
        assert_eq!(clamped.width, Some(800.0));
        assert_eq!(clamped.height, Some(2160.0));
        assert_eq!(clamped.x, None);
        assert_eq!(clamped.y, None);
        assert!(clamped.maximized);
        assert_eq!(clamped.last_tab.as_deref(), Some("fans"));

        let mut custom = def;
        custom.settings.global_hotkeys_enabled = false;
        custom.window_state = WindowState {
            width: Some(1920.0),
            height: Some(1080.0),
            x: Some(100),
            y: Some(50),
            maximized: false,
            last_tab: Some("lighting".to_string()),
        };
        let raw = serde_json::to_string(&custom).unwrap();
        let back: AppConfig = serde_json::from_str(&raw).unwrap();
        assert!(!back.settings.global_hotkeys_enabled);
        assert_eq!(back.window_state, custom.window_state);
    }

    fn repair_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "airglow_repair_cfg_{tag}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files_with_prefix(dir: &Path, prefix: &str) -> Vec<PathBuf> {
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix))
            })
            .collect()
    }

    fn two_zone_config() -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.settings.design = DesignId::Kiln;
        cfg.zones = ["front", "top"]
            .iter()
            .map(|id| ZoneConfig {
                id: (*id).to_string(),
                name: (*id).to_string(),
                enabled: true,
                color_order: ColorOrder::Grb,
                layout: ZoneLayout::Strip {
                    leds: 8,
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.3,
                    reverse: false,
                },
            })
            .collect();
        cfg
    }

    #[test]
    fn unknown_enum_value_is_repaired_without_losing_the_rest_of_the_config() {
        let dir = repair_test_dir("effect");
        let cfg_path = dir.join("config.json");
        let mut doc = serde_json::to_value(two_zone_config()).unwrap();
        doc["scene"]["effect"] = serde_json::json!("effectfromthefuture");
        doc["scene"]["brightness"] = serde_json::json!(61);
        let original = serde_json::to_string_pretty(&doc).unwrap();
        fs::write(&cfg_path, &original).unwrap();

        let outcome = ConfigStore::new(&dir).load_with_report();
        assert!(!outcome.loaded_from_corrupt);
        let cfg = outcome.config;
        assert_eq!(cfg.settings.design, DesignId::Kiln);
        assert_eq!(cfg.zones.len(), 2);
        assert_eq!(cfg.scene.brightness, 61);
        assert_eq!(cfg.scene.effect, SceneConfig::default().effect);
        let notice = outcome.notice.expect("repair notice");
        assert!(notice.contains("scene.effect"), "notice: {notice}");
        assert!(notice.contains("effectfromthefuture"), "notice: {notice}");
        assert!(!notice.contains("expected one of"), "notice: {notice}");

        // The original is kept verbatim, and the repaired file now loads without a notice.
        let backups = files_with_prefix(&dir, "config.json.pre-repair-");
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);
        assert!(files_with_prefix(&dir, "config.json.corrupt-").is_empty());
        let again = ConfigStore::new(&dir).load_with_report();
        assert!(again.notice.is_none(), "notice: {:?}", again.notice);
        assert_eq!(again.config.zones.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_list_entry_is_dropped_and_missing_required_field_restored() {
        let dir = repair_test_dir("zone");
        let mut doc = serde_json::to_value(two_zone_config()).unwrap();
        doc["zones"][0]["layout"] = serde_json::json!({ "shape": "hologram", "leds": 4 });
        doc["zones"][1]["color_order"] = serde_json::json!("XYZ");
        doc.as_object_mut().unwrap().remove("presets");
        fs::write(dir.join("config.json"), doc.to_string()).unwrap();

        let outcome = ConfigStore::new(&dir).load_with_report();
        assert!(!outcome.loaded_from_corrupt);
        let ids: Vec<_> = outcome.config.zones.iter().map(|z| z.id.as_str()).collect();
        assert_eq!(ids, ["top"]);
        // A plain value inside a kept entry is reset (to the first default zone's value) when
        // the defaults have one, and the entry is dropped only when there is no stand-in.
        let default_order = AppConfig::default().zones.first().map(|z| z.color_order);
        match default_order {
            Some(order) => assert_eq!(outcome.config.zones[0].color_order, order),
            None => panic!("expected a default zone to provide a colour-order stand-in"),
        }
        assert_eq!(outcome.config.presets, AppConfig::default().presets);
        assert_eq!(outcome.config.settings.design, DesignId::Kiln);
        let notice = outcome.notice.expect("repair notice");
        assert!(
            notice.contains("removed zones[0] (unknown variant `hologram`)"),
            "notice: {notice}"
        );
        assert!(notice.contains("presets"), "notice: {notice}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn repair_gives_up_on_non_json_and_unrepairable_documents() {
        assert!(repair_config_json("{ broken json ::: not valid").is_none());
        assert!(repair_config_json("[1, 2, 3]").is_none());
        // Valid JSON whose top-level required value has the wrong type and no usable default
        // path still converges (reset from defaults) instead of looping.
        let mut doc = serde_json::to_value(AppConfig::default()).unwrap();
        doc["zones"] = serde_json::json!("not a list");
        let (cfg, notes) = repair_config_json(&doc.to_string()).expect("repairs");
        assert!(cfg.zones.is_empty() || cfg.zones == AppConfig::default().zones);
        assert_eq!(notes.len(), 1, "notes: {notes:?}");
    }

    #[test]
    fn corrupt_config_is_backed_up_and_reported_instead_of_silently_wiped() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_corrupt_cfg_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("config.json");
        let corrupt_bytes = "{ broken json ::: not valid";
        fs::write(&cfg_path, corrupt_bytes).unwrap();

        let store = ConfigStore::new(&dir);
        let outcome = store.load_with_report();
        assert!(outcome.loaded_from_corrupt);
        let notice = outcome.notice.as_deref().expect("corrupt notice");
        assert!(notice.contains("config.json.corrupt-"), "notice: {notice}");
        assert!(!cfg_path.exists(), "corrupt config.json should be moved aside");

        let backups: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("config.json.corrupt-"))
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(&backups[0]).unwrap(), corrupt_bytes);

        // Second corruption within the same second uses fallback suffix without overwriting backup
        fs::write(&cfg_path, "{ still broken }").unwrap();
        let second = store.load_with_report();
        assert!(second.loaded_from_corrupt);
        let backups_after: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("config.json.corrupt-"))
            })
            .collect();
        assert_eq!(backups_after.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_enforces_fan_duty_floor_zone_bounds_and_ipc_default() {
        use crate::geometry::{
            MAX_ZONE_FANS, MAX_ZONE_LEDS_PER_FAN, MAX_ZONE_MATRIX_DIM, MAX_ZONE_MATRIX_LEDS,
            MAX_ZONE_MATRIX_MAP_LEN, MAX_ZONE_STRIP_LEDS,
        };

        let mut cfg = AppConfig::default();
        assert!(cfg.settings.ipc_enabled);

        // Legacy JSON missing ipc_enabled defaults to true
        let mut legacy = serde_json::to_value(&cfg).unwrap();
        legacy["settings"]
            .as_object_mut()
            .unwrap()
            .remove("ipc_enabled");
        let parsed: AppConfig = serde_json::from_value(legacy).unwrap();
        assert!(parsed.settings.ipc_enabled);

        cfg.settings.fan_failsafe_duty = 0;
        cfg.fan_curves.insert(
            "zeroed".to_string(),
            vec![
                CurvePoint { temp: 30, duty: 0 },
                CurvePoint { temp: 70, duty: 10 },
            ],
        );
        cfg.fan_channels.insert(
            "/lpc/nct6701d/0/control/1".to_string(),
            FanChannelMode::Steady { duty: 0 },
        );
        cfg.zones = vec![
            ZoneConfig {
                id: "z-fans".to_string(),
                name: "Fans".to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Fans {
                    fans: 1_000_000_000,
                    leds_per_fan: 9999,
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    size: 0.2,
                    reverse: false,
                },
            },
            ZoneConfig {
                id: "z-strip".to_string(),
                name: "Strip".to_string(),
                enabled: true,
                color_order: ColorOrder::Grb,
                layout: ZoneLayout::Strip {
                    leds: 50_000,
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.8,
                    reverse: false,
                },
            },
            ZoneConfig {
                id: "z-matrix".to_string(),
                name: "Matrix".to_string(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Matrix {
                    leds: 99_999,
                    rows: 200,
                    cols: 200,
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.6,
                    reverse: false,
                    map: vec![0; MAX_ZONE_MATRIX_MAP_LEN + 50],
                },
            },
        ];

        cfg.normalize();

        assert_eq!(cfg.settings.fan_failsafe_duty, MIN_FAN_DUTY);
        assert!(
            cfg.fan_curves["zeroed"]
                .iter()
                .all(|pt| pt.duty == MIN_FAN_DUTY)
        );
        assert_eq!(
            cfg.fan_channels["/lpc/nct6701d/0/control/1"],
            FanChannelMode::Steady { duty: MIN_FAN_DUTY }
        );

        // Opting into 0% minimum fan speed preserves 0% curve points and steady duties
        // while keeping sensor-loss failsafe >= MIN_FAN_DUTY (20%).
        cfg.settings.fan_min_duty = 0;
        cfg.settings.fan_failsafe_duty = 0;
        cfg.fan_curves.insert(
            "zero_rpm".to_string(),
            vec![
                CurvePoint { temp: 35, duty: 0 },
                CurvePoint { temp: 65, duty: 55 },
            ],
        );
        cfg.fan_channels.insert(
            "/lpc/nct6701d/0/control/2".to_string(),
            FanChannelMode::Steady { duty: 0 },
        );
        cfg.normalize();
        assert_eq!(cfg.settings.fan_min_duty, 0);
        assert_eq!(cfg.settings.fan_failsafe_duty, MIN_FAN_DUTY);
        assert_eq!(cfg.fan_curves["zero_rpm"][0].duty, 0);
        assert_eq!(
            cfg.fan_channels["/lpc/nct6701d/0/control/2"],
            FanChannelMode::Steady { duty: 0 }
        );

        // Out-of-range fan_min_duty (> 20) clamps back to MIN_FAN_DUTY (20%).
        cfg.settings.fan_min_duty = 85;
        cfg.normalize();
        assert_eq!(cfg.settings.fan_min_duty, MIN_FAN_DUTY);
        assert_eq!(cfg.fan_curves["zero_rpm"][0].duty, MIN_FAN_DUTY);
        assert!(matches!(
            cfg.zones[0].layout,
            ZoneLayout::Fans {
                fans: MAX_ZONE_FANS,
                leds_per_fan: MAX_ZONE_LEDS_PER_FAN,
                ..
            }
        ));
        assert!(matches!(
            cfg.zones[1].layout,
            ZoneLayout::Strip {
                leds: MAX_ZONE_STRIP_LEDS,
                ..
            }
        ));
        match &cfg.zones[2].layout {
            ZoneLayout::Matrix {
                leds,
                rows,
                cols,
                map,
                ..
            } => {
                assert_eq!(*leds, MAX_ZONE_MATRIX_LEDS);
                assert_eq!(*rows, MAX_ZONE_MATRIX_DIM);
                assert_eq!(*cols, MAX_ZONE_MATRIX_DIM);
                assert_eq!(map.len(), MAX_ZONE_MATRIX_MAP_LEN);
            }
            _ => panic!("expected matrix"),
        }
    }

    #[test]
    fn partial_python_migration_preserves_existing_settings_and_warnings() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_partial_mig_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Missing config.json and state.json; corrupt overview.json; valid presets.json
        fs::write(dir.join("overview.json"), "{broken").unwrap();
        fs::write(
            dir.join("presets.json"),
            r##"[{ "id": "ember", "name": "Ember", "effect": "solid", "params": { "color": "#ff6600" }, "brightness": 70 }]"##,
        )
        .unwrap();

        let migrated = import_python_airglow(&dir).expect("partial migration succeeds");
        assert_eq!(migrated.warnings.len(), 1);

        let mut cfg = AppConfig {
            settings: AppSettings {
                design: DesignId::Midnight,
                openrgb_enabled: false,
                openrgb_host: "192.168.1.50".to_string(),
                openrgb_port: 7777,
                fan_failsafe_duty: 55,
                lights_off_on_lock: true,
                ..AppSettings::default()
            },
            active_curve: "performance".to_string(),
            active_preset: Some("gaming".to_string()),
            ..AppConfig::default()
        };

        apply_migrated_data(&mut cfg, &migrated);

        assert_eq!(cfg.settings.design, DesignId::Midnight);
        assert!(!cfg.settings.openrgb_enabled);
        assert_eq!(cfg.settings.openrgb_host, "192.168.1.50");
        assert_eq!(cfg.settings.openrgb_port, 7777);
        assert_eq!(cfg.settings.fan_failsafe_duty, 55);
        assert!(cfg.settings.lights_off_on_lock);
        assert_eq!(cfg.active_curve, "performance");
        assert_eq!(cfg.active_preset.as_deref(), Some("gaming"));
        assert_eq!(cfg.presets.len(), 1);
        assert_eq!(cfg.presets[0].id, "ember");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_writer_coalesces_flushes_and_store_skips_unchanged_saves() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_cfg_writer_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let mut writer = ConfigStore::new(&dir).into_writer();
        for brightness in [40u8, 55, 70, 88] {
            let mut cfg = AppConfig::default();
            cfg.scene.brightness = brightness;
            writer.submit(Arc::new(cfg));
        }
        writer.flush().expect("flush background config writes");
        let loaded = writer.store().load_or_default();
        assert_eq!(loaded.scene.brightness, 88);

        // Second identical save hits content-fingerprint skip path and preserves valid file.
        writer.store().save(&loaded).expect("noop save");
        assert_eq!(writer.store().load_or_default().scene.brightness, 88);

        // Static / cached slice helpers match Vec constructors.
        assert_eq!(
            OverviewTileKind::builtin_controls_slice(),
            OverviewTileKind::builtin_controls().as_slice()
        );
        assert_eq!(
            OverviewTileKind::builtin_sensors_slice(),
            OverviewTileKind::builtin_sensors().as_slice()
        );
        assert_eq!(
            OverviewWorkspace::starter_templates_slice(),
            OverviewWorkspace::starter_templates().as_slice()
        );

        drop(writer);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dismissed_zone_ids_default_omit_when_empty_normalize_and_roundtrip() {
        let mut cfg = AppConfig::default();
        assert!(cfg.dismissed_zone_ids.is_empty());

        // Empty list is omitted from serialized JSON for clean backwards compatibility
        let raw_default = serde_json::to_string(&cfg).expect("serialize default");
        assert!(!raw_default.contains("dismissed_zone_ids"));

        // Legacy JSON missing `dismissed_zone_ids` deserializes cleanly
        let parsed: AppConfig = serde_json::from_str(&raw_default).expect("deserialize legacy");
        assert!(parsed.dismissed_zone_ids.is_empty());

        // Dismissing dedups, trims, and roundtrips
        assert!(cfg.dismiss_zone_id(" asus-aura/argb3 "));
        assert!(!cfg.dismiss_zone_id("asus-aura/argb3"));
        assert!(!cfg.dismiss_zone_id("   "));
        cfg.dismissed_zone_ids.push("  nzxt-hub/ch4 ".to_string());
        cfg.dismissed_zone_ids.push("asus-aura/argb3".to_string());
        cfg.dismissed_zone_ids.push(String::new());
        cfg.normalize();
        assert_eq!(
            cfg.dismissed_zone_ids,
            vec!["asus-aura/argb3".to_string(), "nzxt-hub/ch4".to_string()]
        );

        let raw_with = serde_json::to_string(&cfg).expect("serialize with dismissed");
        assert!(raw_with.contains("dismissed_zone_ids"));
        let reloaded: AppConfig = serde_json::from_str(&raw_with).expect("deserialize with dismissed");
        assert_eq!(reloaded.dismissed_zone_ids, cfg.dismissed_zone_ids);

        assert!(cfg.clear_dismissed_zone_ids());
        assert!(!cfg.clear_dismissed_zone_ids());
        assert!(cfg.dismissed_zone_ids.is_empty());
    }

    #[test]
    fn corrupt_config_backup_failure_marks_unsaved_original_and_protects_file() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_corrupt_backup_fail_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let store = ConfigStore::new(&dir);
        // Simulate Ok(raw) read where config.json is absent/unmovable when backup runs so backup fails.
        let outcome = store.finish_load_with_report(Ok("{ invalid json".to_string()));
        assert!(outcome.loaded_from_corrupt);
        assert!(
            outcome
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("backup failed"))
        );
        assert!(store.unsaved_original.load(Ordering::SeqCst));

        // If config.json exists later and cannot be backed up (e.g., locked directory or missing
        // parent/unreadable), save_with_buf must back it up first once present.
        let cfg_path = dir.join("config.json");
        fs::write(&cfg_path, "{ user data }").unwrap();
        let mut defaults = AppConfig::default();
        defaults.normalize();
        store.save(&defaults).expect("save backs up original once available");
        assert!(!store.unsaved_original.load(Ordering::SeqCst));
        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("config.json.corrupt-"))
            })
            .collect();
        assert_eq!(backups.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsaved_original_clears_when_file_absent_so_save_two_does_not_backup_valid_config() {
        let dir = std::env::temp_dir().join(format!(
            "airglow_unsaved_orig_absent_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let store = ConfigStore::new(&dir);
        let outcome = store.finish_load_with_report(Ok("{ invalid".to_string()));
        assert!(outcome.loaded_from_corrupt);
        assert!(store.unsaved_original.load(Ordering::SeqCst));

        // File disappeared before save #1: save #1 creates a valid config and clears the flag.
        let mut cfg1 = AppConfig::default();
        cfg1.scene.brightness = 77;
        store.save(&cfg1).expect("first save succeeds");
        assert!(!store.unsaved_original.load(Ordering::SeqCst));

        // Save #2 must NOT rename the valid config created by save #1 to config.json.corrupt-*.
        let mut cfg2 = cfg1.clone();
        cfg2.scene.brightness = 88;
        store.save(&cfg2).expect("second save succeeds");
        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("config.json.corrupt-"))
            })
            .collect();
        assert!(backups.is_empty());
        assert_eq!(store.load_or_default().scene.brightness, 88);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_preset_normalizes_bounds_non_ascii_id_and_float_params() {
        let native = r#"{
            "id": "  ",
            "name": "  Overdrive  ",
            "description": "",
            "effect": "comet",
            "brightness": 255,
            "fan_curve": "balanced",
            "params": {
                "color": [255, 0, 0],
                "secondary": [0, 0, 0],
                "colors": [],
                "speed": 255,
                "angle": 400,
                "size": 200,
                "saturation": 255,
                "tail": 255,
                "reverse": false,
                "cool_temp": 5,
                "hot_temp": 200,
                "display": 0,
                "sensitivity": 200,
                "hue_shift": 725,
                "floor": 200
            },
            "studio_stack": {
                "name": "big",
                "master_speed": 255,
                "layers": [],
                "next_id": 0
            }
        }"#;
        let mut parsed = import_preset_json(native).expect("native import");
        assert_eq!(parsed.id, "overdrive");
        assert_eq!(parsed.brightness, 100);
        assert_eq!(parsed.params.speed, 100);
        assert_eq!(parsed.params.angle, 40);
        assert_eq!(parsed.params.saturation, 100);
        assert_eq!(parsed.params.cool_temp, 20);
        assert_eq!(parsed.params.hot_temp, 100);
        assert_eq!(parsed.params.display, 1);
        assert_eq!(parsed.params.hue_shift, 5);
        assert_eq!(parsed.studio_stack.as_ref().unwrap().master_speed, 200);
        assert_eq!(parsed.studio_stack.as_ref().unwrap().next_id, 1);

        // Unbounded studio_stack layers are capped.
        parsed.studio_stack.as_mut().unwrap().layers =
            (0..50).map(|i| Layer::preset(i, LayerKind::Solid)).collect();
        parsed.normalize();
        assert_eq!(
            parsed.studio_stack.as_ref().unwrap().layers.len(),
            MAX_PRESET_STUDIO_LAYERS
        );

        let py_a = r#"{"name":"東京ネオン","lighting":{"effect":"solid","brightness":80.0,"params":{"speed":30.0,"angle":90.0}}}"#;
        let py_b = r#"{"name":"京都ネオン","lighting":{"effect":"solid","brightness":80,"params":{"speed":30,"angle":90}}}"#;
        let a = import_preset_json(py_a).expect("non-ascii preset a");
        let b = import_preset_json(py_b).expect("non-ascii preset b");
        assert!(a.id.starts_with("preset-"));
        assert_ne!(a.id, b.id);
        assert_eq!(a.params.speed, 30);
        assert_eq!(a.params.angle, 90);
    }

    #[test]
    fn customized_default_workspace_is_not_overwritten_by_normalize() {
        let mut cfg = AppConfig::default();
        // Remove GpuLoad and make Profiles tall while keeping modern styles.
        cfg.overview_workspaces[0]
            .tiles
            .retain(|t| !matches!(t.kind, OverviewTileKind::GpuLoad));
        let prof = cfg.overview_workspaces[0]
            .tiles
            .iter_mut()
            .find(|t| matches!(t.kind, OverviewTileKind::Profiles))
            .unwrap();
        prof.rows = 2;
        prof.tall = true;
        let expected_tiles = cfg.overview_workspaces[0].tiles.clone();
        cfg.normalize();
        assert_eq!(cfg.overview_workspaces[0].tiles, expected_tiles);

        // Even with all Auto styles, a customized PowerDraw(span=2)/Fans(span=1) layout stays put.
        for t in &mut cfg.overview_workspaces[0].tiles {
            t.style = TileStyle::Auto;
        }
        let expected_auto = cfg.overview_workspaces[0].tiles.clone();
        cfg.normalize();
        assert_eq!(cfg.overview_workspaces[0].tiles, expected_auto);
    }

    #[test]
    fn migrated_preset_none_curve_stays_empty_and_warnings_are_emitted() {
        use crate::migrate::{MigratedAutomation, MigratedPreset};
        let mut cfg = AppConfig::default();
        let data = MigratedData {
            presets: vec![
                MigratedPreset {
                    id: "light-only".to_string(),
                    name: "Light Only".to_string(),
                    description: None,
                    effect: "solid".to_string(),
                    params: MigratedSceneParams::default(),
                    brightness: 80,
                    fan_curve: None,
                },
                MigratedPreset {
                    id: "bad-curve".to_string(),
                    name: "Bad Curve".to_string(),
                    description: None,
                    effect: "solid".to_string(),
                    params: MigratedSceneParams::default(),
                    brightness: 80,
                    fan_curve: Some("nonexistent".to_string()),
                },
            ],
            automations: vec![MigratedAutomation {
                id: "focus-rule".to_string(),
                enabled: true,
                trigger: MigratedTrigger::AppFocused {
                    exe: "game.exe".to_string(),
                },
                action: MigratedAction::LightsOff,
            }],
            ..MigratedData::default()
        };
        let warnings = apply_migrated_data_with_warnings(&mut cfg, &data);
        assert_eq!(cfg.presets[0].fan_curve, "");
        assert_eq!(cfg.presets[1].fan_curve, "");
        assert_eq!(warnings.len(), 2);
        assert!(warnings[0].contains("nonexistent"));
        assert!(warnings[1].contains("foreground-focus"));
    }

    #[test]
    fn absorb_notes_preserves_sibling_array_removal_reasons() {
        let mut notes = vec![
            (
                vec![JsonStep::Key("zones".to_string()), JsonStep::Index(0)],
                "removed zones[0] (first)".to_string(),
                "first".to_string(),
            ),
            (
                vec![
                    JsonStep::Key("zones".to_string()),
                    JsonStep::Index(0),
                    JsonStep::Key("layout".to_string()),
                ],
                "reset zones[0].layout (nested)".to_string(),
                "nested".to_string(),
            ),
        ];
        let absorbed = absorb_notes(
            &mut notes,
            &[JsonStep::Key("zones".to_string()), JsonStep::Index(0)],
        );
        assert_eq!(absorbed.as_deref(), Some("nested"));
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].2, "first");
        assert!((SAFETY_TEMP - 95.0).abs() < f32::EPSILON);
    }

    #[test]
    fn editor_studio_updates_only_the_loaded_effect_and_uses_unique_copy_ids() {
        let mut cfg = AppConfig::default();
        let defaults = cfg.studio_effects.clone();
        assert!(cfg.save_studio_effect("", None).is_err());
        assert!(cfg.save_studio_effect("Aurora Drift", None).is_err());
        assert!(
            cfg.save_studio_effect("Aurora Drift", Some("aurora-drift"))
                .is_err()
        );
        assert_eq!(cfg.studio_effects, defaults);

        cfg.save_studio_effect("Aurora-Drift", None).unwrap();
        assert_ne!(
            cfg.scene.active_studio_effect.as_deref(),
            Some("aurora-drift")
        );
        assert_eq!(&cfg.studio_effects[..defaults.len()], &defaults);
        assert_eq!(cfg.scene.studio_stack.name, "Aurora-Drift");
        // A stale new-save request cannot turn into an implicit update.
        assert!(cfg.save_studio_effect("Aurora-Drift", None).is_err());

        let ember = cfg
            .studio_effects
            .iter()
            .find(|item| item.id == "ember-coals")
            .unwrap();
        cfg.scene.studio_stack = ember.stack.clone();
        cfg.scene.active_studio_effect = Some(ember.id.clone());
        cfg.scene.studio_stack.master_speed = 88;
        let count = cfg.studio_effects.len();
        assert_eq!(cfg.studio_save_target(" Ember "), Ok(Some("ember-coals")));
        assert!(cfg.save_studio_effect("Ember", Some("wrong-id")).is_err());
        cfg.save_studio_effect(" Ember ", Some("ember-coals"))
            .unwrap();
        assert_eq!(cfg.studio_effects.len(), count);
        assert_eq!(
            cfg.studio_effects
                .iter()
                .find(|item| item.id == "ember-coals")
                .unwrap()
                .stack
                .master_speed,
            88
        );
        assert_eq!(
            cfg.duplicate_studio_effect("ember-coals").unwrap(),
            "Ember copy"
        );
        assert_eq!(
            cfg.duplicate_studio_effect("ember-coals").unwrap(),
            "Ember copy 2"
        );
        assert_ne!(
            cfg.studio_effects[count].id,
            cfg.studio_effects[count + 1].id
        );
        assert_eq!(
            cfg.scene.active_studio_effect.as_deref(),
            Some("ember-coals")
        );
    }

    #[test]
    fn editor_studio_effect_and_layer_limits_survive_reload_and_allow_updates() {
        let mut cfg = AppConfig::default();
        cfg.scene.studio_stack.next_id = u64::MAX;
        while cfg.scene.studio_stack.layers.len() < MAX_PRESET_STUDIO_LAYERS {
            cfg.add_studio_layer(LayerKind::Solid).unwrap();
        }
        let before = cfg.scene.studio_stack.clone();
        assert!(cfg.add_studio_layer(LayerKind::Plasma).is_err());
        assert_eq!(cfg.scene.studio_stack, before);
        let ids = before
            .layers
            .iter()
            .map(|layer| layer.id)
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(), MAX_PRESET_STUDIO_LAYERS);

        while !cfg.studio_library_full() {
            cfg.save_studio_effect(&format!("Custom {}", cfg.studio_effects.len()), None)
                .unwrap();
        }
        let active = cfg.scene.active_studio_effect.clone();
        let name = cfg.scene.studio_stack.name.clone();
        let library = cfg.studio_effects.clone();
        assert!(cfg.save_studio_effect("Overflow", None).is_err());
        assert!(cfg.duplicate_studio_effect("ember-coals").is_err());
        assert_eq!(cfg.scene.active_studio_effect, active);
        assert_eq!(cfg.scene.studio_stack.name, name);
        assert_eq!(cfg.studio_effects, library);
        cfg.scene.studio_stack.master_speed = 92;
        cfg.save_studio_effect(&name, active.as_deref()).unwrap();

        let mut reloaded: AppConfig =
            serde_json::from_slice(&serde_json::to_vec(&cfg).unwrap()).unwrap();
        reloaded.normalize();
        assert_eq!(reloaded.studio_effects.len(), MAX_CONFIG_STUDIO_EFFECTS);
        let last = reloaded.studio_effects.last().unwrap();
        assert_eq!(last.name, name);
        assert_eq!(last.stack.master_speed, 92);
        assert_eq!(last.stack.layers.len(), MAX_PRESET_STUDIO_LAYERS);
    }

    #[test]
    fn editor_automations_guard_capacity_stale_targets_and_reused_ids() {
        let mut cfg = AppConfig::default();
        let mut rule = AutomationRule {
            id: "rule-1-1".into(),
            enabled: true,
            trigger: Trigger::Locked,
            action: Action::ApplyPreset {
                preset: "deleted".into(),
            },
        };
        assert!(cfg.add_automation(rule.clone()).is_err());
        rule.action = Action::FanCurve {
            curve: "deleted".into(),
        };
        assert!(cfg.add_automation(rule.clone()).is_err());
        rule.action = Action::LightsOff;
        rule.trigger = Trigger::AppRunning { exe: "\"\"".into() };
        assert!(cfg.add_automation(rule.clone()).is_err());
        rule.trigger = Trigger::AppRunning { exe: "game".into() };
        cfg.add_automation(rule.clone()).unwrap();
        cfg.add_automation(rule.clone()).unwrap();
        let last = cfg.automations.last().unwrap();
        assert_ne!(last.id, rule.id);
        let expected = if cfg!(windows) { "game.exe" } else { "game" };
        assert!(matches!(&last.trigger, Trigger::AppRunning { exe } if exe == expected));
        while cfg.automations.len() < MAX_CONFIG_AUTOMATIONS {
            rule.id = format!("custom-{}", cfg.automations.len());
            cfg.add_automation(rule.clone()).unwrap();
        }
        let saved = cfg.automations.clone();
        assert!(cfg.can_add_automation(&rule.action).is_err());
        assert!(cfg.add_automation(rule).is_err());
        cfg.normalize();
        assert_eq!(cfg.automations, saved);
    }

    #[test]
    fn normalize_clamps_scene_presets_studio_automations_and_collection_caps() {
        let mut cfg = AppConfig::default();
        cfg.scene.brightness = 250;
        cfg.scene.params.speed = 200;
        cfg.scene.params.saturation = 255;
        cfg.scene.params.angle = 725;
        cfg.scene.studio_stack.master_speed = 255;
        cfg.scene.studio_stack.layers[0].opacity = 200;
        cfg.scene.zone_overrides.insert(
            "front-intake".to_string(),
            ZoneOverride {
                effect: EffectId::Studio,
                params: SceneParams {
                    saturation: 250,
                    speed: 180,
                    ..SceneParams::default()
                },
                studio_stack: Some(LayerStack {
                    name: "ov".to_string(),
                    master_speed: 1,
                    layers: vec![Layer {
                        opacity: 255,
                        ..Layer::preset(5, LayerKind::Solid)
                    }],
                    next_id: 0,
                }),
            },
        );
        cfg.presets = (0..80)
            .map(|i| {
                let mut p = AppConfig::default().presets[0].clone();
                p.id = format!("p-{i}");
                p.brightness = 220;
                p.params.saturation = 250;
                p
            })
            .collect();
        cfg.studio_effects = (0..80)
            .map(|i| {
                let mut fx = default_studio_effects()[0].clone();
                fx.id = format!("fx-{i}");
                fx.stack.master_speed = 250;
                fx.stack.layers[0].opacity = 240;
                fx
            })
            .collect();
        cfg.zones = (0..150)
            .map(|i| {
                let mut z = cfg.zones[0].clone();
                z.id = format!("z-{i}");
                z
            })
            .collect();
        cfg.saved_looks = (0..80)
            .map(|i| {
                let mut l = default_saved_looks()[0].clone();
                l.id = format!("l-{i}");
                l
            })
            .collect();
        cfg.automations = (0..150)
            .map(|i| AutomationRule {
                id: format!("r-{i}"),
                enabled: true,
                trigger: if i == 0 {
                    Trigger::TimeWindow {
                        start_hour: 99,
                        start_min: 88,
                        end_hour: 45,
                        end_min: 77,
                        days_mask: 0xFF,
                    }
                } else {
                    Trigger::AppRunning {
                        exe: r#" "C:\Games\EldenRing\eldenring" "#.to_string(),
                    }
                },
                action: Action::Dim { brightness: 200 },
            })
            .collect();
        cfg.overview_workspaces = (0..20)
            .map(|i| OverviewWorkspace {
                id: format!("ws-{i}"),
                cooling: false,
                name: format!("WS {i}"),
                tiles: (0..90)
                    .map(|t| OverviewTile::new(format!("t-{t}"), OverviewTileKind::CpuTemp))
                    .collect(),
            })
            .collect();

        cfg.normalize();

        assert_eq!(cfg.scene.brightness, 100);
        assert_eq!(cfg.scene.params.speed, 100);
        assert_eq!(cfg.scene.params.saturation, 100);
        assert_eq!(cfg.scene.params.angle, 5);
        assert_eq!(cfg.scene.studio_stack.master_speed, 200);
        assert_eq!(cfg.scene.studio_stack.layers[0].opacity, 100);
        let ov = &cfg.scene.zone_overrides["front-intake"];
        assert_eq!(ov.params.saturation, 100);
        assert_eq!(ov.studio_stack.as_ref().unwrap().master_speed, 10);
        assert_eq!(ov.studio_stack.as_ref().unwrap().layers[0].opacity, 100);
        assert_eq!(ov.studio_stack.as_ref().unwrap().next_id, 6);

        assert_eq!(cfg.zones.len(), MAX_CONFIG_ZONES);
        assert_eq!(cfg.presets.len(), MAX_CONFIG_PRESETS);
        assert_eq!(cfg.presets[0].brightness, 100);
        assert_eq!(cfg.presets[0].params.saturation, 100);
        assert_eq!(cfg.studio_effects.len(), MAX_CONFIG_STUDIO_EFFECTS);
        assert_eq!(cfg.studio_effects[0].stack.master_speed, 200);
        assert_eq!(cfg.studio_effects[0].stack.layers[0].opacity, 100);
        assert_eq!(cfg.saved_looks.len(), MAX_CONFIG_SAVED_LOOKS);
        assert_eq!(cfg.automations.len(), MAX_CONFIG_AUTOMATIONS);
        assert_eq!(cfg.overview_workspaces.len(), MAX_CONFIG_WORKSPACES);
        assert_eq!(cfg.overview_workspaces[0].tiles.len(), MAX_WORKSPACE_TILES);
        assert_eq!(
            cfg.automations[0].trigger,
            Trigger::TimeWindow {
                start_hour: 23,
                start_min: 59,
                end_hour: 23,
                end_min: 59,
                days_mask: ALL_DAYS_MASK,
            }
        );
        assert_eq!(cfg.automations[0].action, Action::Dim { brightness: 100 });
        assert_eq!(
            cfg.automations[1].trigger,
            Trigger::AppRunning {
                exe: "eldenring.exe".to_string()
            }
        );
    }

    #[test]
    fn repair_config_removes_100_bad_list_elements_in_single_round_each_and_caps_4_mib_file() {
        let mut doc = serde_json::to_value(AppConfig::default()).unwrap();
        let good_zone = doc["zones"][0].clone();
        let mut zones_arr = Vec::new();
        for i in 0..100 {
            zones_arr.push(serde_json::json!({
                "id": format!("bad-{i}"),
                "name": "Bad",
                "enabled": true,
                "color_order": "RGB",
                "layout": { "shape": "hologram", "leds": 10 }
            }));
        }
        zones_arr.push(good_zone);
        doc["zones"] = serde_json::Value::Array(zones_arr);
        doc["automations"] = serde_json::json!([
            {
                "id": "bad-trig",
                "enabled": true,
                "trigger": { "type": "telepathy" },
                "action": { "type": "lights_off" }
            },
            {
                "id": "good-lock",
                "enabled": true,
                "trigger": { "type": "locked" },
                "action": { "type": "lights_off" }
            }
        ]);

        let (repaired, notes) =
            repair_config_json(&doc.to_string()).expect("repairs 101 bad items within 256 rounds");
        assert_eq!(repaired.zones.len(), 1);
        assert_eq!(repaired.zones[0].id, "front-intake");
        assert_eq!(repaired.automations.len(), 1);
        assert_eq!(repaired.automations[0].id, "good-lock");
        // Exactly 100 zone removals + 1 automation removal = 101 notes (1 round each!).
        assert_eq!(notes.len(), 101);

        // Oversized (> 4 MiB) config.json is rejected safely and backed up by ConfigStore::load_with_report.
        let dir = repair_test_dir("oversize_4mib");
        fs::write(
            dir.join("config.json"),
            vec![b' '; (MAX_CONFIG_FILE_BYTES as usize) + 32],
        )
        .unwrap();
        let outcome = ConfigStore::new(&dir).load_with_report();
        assert!(outcome.loaded_from_corrupt);
        assert!(
            outcome
                .notice
                .as_deref()
                .is_some_and(|n| n.contains("4 MiB")),
            "notice: {:?}",
            outcome.notice
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn migration_resolves_fx_studio_stacks_applies_overview_and_warns_on_excess_leds() {
        use crate::migrate::{
            MigratedOverview, MigratedOverviewTile, MigratedPreset, MigratedScene,
            MigratedStudioEffect, MigratedStudioLayer, MigratedZone, MigratedZoneOverride,
        };

        let mut cfg = AppConfig::default();
        let data = MigratedData {
            studio_effects: vec![MigratedStudioEffect {
                id: "me.custom-wave".to_string(),
                name: "Custom Wave".to_string(),
                description: None,
                is_layered: true,
                layers: vec![MigratedStudioLayer {
                    kind: "wave".to_string(),
                    enabled: true,
                    opacity: 90,
                    blend: "normal".to_string(),
                    color: Some([12, 200, 150]),
                    secondary: None,
                    colors: Vec::new(),
                    speed: Some(42),
                    angle: Some(45),
                    scale: Some(60),
                    reverse: false,
                }],
                source_path: PathBuf::from("me.custom-wave.html"),
            }],
            zones: vec![MigratedZone {
                id: "big-strip".to_string(),
                name: "Big Strip".to_string(),
                enabled: true,
                color_order: "GRB".to_string(),
                layout: MigratedZoneLayout::Strip {
                    leds: 900,
                    x: 0.5,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.8,
                    reverse: false,
                },
                override_effect: Some(MigratedZoneOverride {
                    effect: "fx:me.custom-wave".to_string(),
                    params: MigratedSceneParams::default(),
                }),
                component_id: None,
                component_spot: None,
            }],
            presets: vec![MigratedPreset {
                id: "studio-preset".to_string(),
                name: "Studio Preset".to_string(),
                effect: "fx:me.custom-wave".to_string(),
                params: MigratedSceneParams::default(),
                brightness: 85,
                fan_curve: None,
                description: None,
            }],
            active_scene: Some(MigratedScene {
                effect: "fx:me.custom-wave".to_string(),
                params: MigratedSceneParams::default(),
                brightness: 95,
                on: true,
            }),
            overview: MigratedOverview {
                tiles: vec![MigratedOverviewTile {
                    id: "gpu-t".to_string(),
                    tile_type: "sensor".to_string(),
                    w: 2,
                    h: 1,
                    sensors: vec!["auto/gpu_temp".to_string()],
                    style: Some("spark".to_string()),
                    label: None,
                }],
                pins: vec!["auto/gpu_temp".to_string(), "auto/liquid_temp".to_string()],
                active_workspace: Some("Custom Desk".to_string()),
            },
            ..MigratedData::default()
        };

        let warnings = apply_migrated_data_with_warnings(&mut cfg, &data);
        assert_eq!(warnings.len(), 1, "warnings: {warnings:?}");
        assert!(warnings[0].contains("Big Strip") && warnings[0].contains("900"));
        assert_eq!(cfg.zones[0].layout.total_leds(), MAX_ZONE_STRIP_LEDS);

        // fx:me.custom-wave populated studio_stack across zone override, preset, and active scene!
        assert_eq!(cfg.scene.effect, EffectId::Studio);
        assert_eq!(
            cfg.scene.active_studio_effect.as_deref(),
            Some("me.custom-wave")
        );
        assert_eq!(cfg.scene.studio_stack.name, "Custom Wave");
        assert_eq!(cfg.scene.studio_stack.layers[0].kind, LayerKind::Wave);
        assert_eq!(
            cfg.presets[0]
                .studio_stack
                .as_ref()
                .map(|s| s.name.as_str()),
            Some("Custom Wave")
        );
        assert_eq!(
            cfg.scene.zone_overrides["big-strip"]
                .studio_stack
                .as_ref()
                .map(|s| s.name.as_str()),
            Some("Custom Wave")
        );

        // Overview pins, workspace, and tiles migrated cleanly.
        assert_eq!(
            cfg.appearance.header_pins,
            vec!["gpu_temp".to_string(), "liquid_temp".to_string()]
        );
        assert_eq!(cfg.active_workspace_id, "custom-desk");
        assert_eq!(cfg.active_workspace().name, "Custom Desk");
        assert_eq!(cfg.active_workspace().tiles.len(), 1);
        assert_eq!(
            cfg.active_workspace().tiles[0].kind,
            OverviewTileKind::GpuTemp
        );
        assert_eq!(cfg.active_workspace().tiles[0].style, TileStyle::Graph);
        assert_eq!(cfg.active_workspace().tiles[0].span, 2);
    }
}
