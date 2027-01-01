//! Zone shapes -> LED positions on the shared 1.6 x 1.0 PC case canvas.

use serde::{Deserialize, Serialize};
use std::f32::consts::PI;
use std::sync::Arc;

use crate::config::{ColorOrder, MAX_CONFIG_ZONES, ZoneConfig};

mod discovery;
mod layout;
pub(crate) use discovery::merge_hardware_zones;
pub use layout::{LayoutEdit, LayoutRect, LayoutSnapshot, PcLayout, PcPreset, PlacementEdit, ZoneMount};

pub const CANVAS_W: f32 = 1.6;
pub const CANVAS_H: f32 = 1.0;

pub const MAX_ZONE_FANS: usize = 32;
pub const MAX_ZONE_LEDS_PER_FAN: usize = 64;
pub const MAX_ZONE_STRIP_LEDS: usize = 512;
pub const MAX_ZONE_MATRIX_DIM: usize = 64;
pub const MAX_ZONE_MATRIX_LEDS: usize = MAX_ZONE_MATRIX_DIM * MAX_ZONE_MATRIX_DIM;
/// An SDK matrix has a u16 byte count, eight header bytes and one u32 per cell.
/// Sparse maps may have many more cells than addressable LEDs.
pub const MAX_ZONE_MATRIX_MAP_LEN: usize = (u16::MAX as usize - 8) / 4;

fn matrix_dimensions(rows: usize, cols: usize, map_len: usize) -> (usize, usize) {
    // Keep the true source stride for a complete wire map. The original 64×64
    // limit still applies to hand-entered and malformed dimensions.
    let limit = if rows.checked_mul(cols).is_some_and(|cells| {
        cells > 0 && cells <= MAX_ZONE_MATRIX_MAP_LEN && cells <= map_len
    }) {
        MAX_ZONE_MATRIX_MAP_LEN
    } else {
        MAX_ZONE_MATRIX_DIM
    };
    (rows.clamp(1, limit), cols.clamp(1, limit))
}

fn min_matrix_width(rows: usize, cols: usize) -> f32 {
    MIN_ZONE_LENGTH * (cols.max(1) as f32 / rows.max(1) as f32).min(1.0)
}

fn fan_row_span(fans: usize) -> f32 {
    1.0 + 1.14 * fans.min(MAX_ZONE_FANS).saturating_sub(1) as f32
}

const MIN_CANVAS_X: f32 = -1.0;
const MAX_CANVAS_X: f32 = CANVAS_W + 1.0;
const MIN_CANVAS_Y: f32 = -1.0;
const MAX_CANVAS_Y: f32 = CANVAS_H + 1.0;
const DEFAULT_CANVAS_X: f32 = CANVAS_W * 0.5;
const DEFAULT_CANVAS_Y: f32 = CANVAS_H * 0.5;
const MIN_FAN_SIZE: f32 = 0.02;
const MAX_FAN_SIZE: f32 = 2.0;
const DEFAULT_FAN_SIZE: f32 = 0.21;
const MIN_ZONE_LENGTH: f32 = 0.02;
const MAX_ZONE_LENGTH: f32 = CANVAS_W * 2.0;
const DEFAULT_ZONE_LENGTH: f32 = 0.5;

#[inline]
fn sanitize_coord(val: f32, default: f32, lo: f32, hi: f32) -> f32 {
    if val.is_finite() {
        val.clamp(lo, hi)
    } else {
        default
    }
}

#[inline]
fn sanitize_angle_deg(angle: f32) -> f32 {
    if !angle.is_finite() {
        return 0.0;
    }
    let wrapped = angle.rem_euclid(360.0);
    if wrapped.is_finite() && wrapped < 360.0 {
        wrapped
    } else {
        0.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "lowercase")]
pub enum ZoneLayout {
    Fans {
        fans: usize,
        leds_per_fan: usize,
        x: f32,
        y: f32,
        angle: f32,
        size: f32,
        reverse: bool,
    },
    Strip {
        leds: usize,
        x: f32,
        y: f32,
        angle: f32,
        length: f32,
        reverse: bool,
    },
    Matrix {
        leds: usize,
        rows: usize,
        cols: usize,
        x: f32,
        y: f32,
        angle: f32,
        length: f32,
        reverse: bool,
        #[serde(default)]
        map: Vec<i32>,
    },
}

impl ZoneLayout {
    /// Clamps LED/fan/matrix counts and spatial coordinates to safe finite bounds so corrupt
    /// configs cannot OOM, produce NaNs, or collapse to 0 LEDs.
    pub fn normalize(&mut self) {
        match self {
            Self::Fans {
                fans,
                leds_per_fan,
                x,
                y,
                angle,
                size,
                ..
            } => {
                *fans = (*fans).clamp(1, MAX_ZONE_FANS);
                *leds_per_fan = (*leds_per_fan).clamp(1, MAX_ZONE_LEDS_PER_FAN);
                *x = sanitize_coord(*x, DEFAULT_CANVAS_X, MIN_CANVAS_X, MAX_CANVAS_X);
                *y = sanitize_coord(*y, DEFAULT_CANVAS_Y, MIN_CANVAS_Y, MAX_CANVAS_Y);
                *angle = sanitize_angle_deg(*angle);
                *size = sanitize_coord(
                    *size,
                    DEFAULT_FAN_SIZE,
                    MIN_FAN_SIZE / fan_row_span(*fans),
                    MAX_FAN_SIZE,
                );
            }
            Self::Strip {
                leds,
                x,
                y,
                angle,
                length,
                ..
            } => {
                *leds = (*leds).clamp(1, MAX_ZONE_STRIP_LEDS);
                *x = sanitize_coord(*x, DEFAULT_CANVAS_X, MIN_CANVAS_X, MAX_CANVAS_X);
                *y = sanitize_coord(*y, DEFAULT_CANVAS_Y, MIN_CANVAS_Y, MAX_CANVAS_Y);
                *angle = sanitize_angle_deg(*angle);
                *length = sanitize_coord(
                    *length,
                    DEFAULT_ZONE_LENGTH,
                    MIN_ZONE_LENGTH,
                    MAX_ZONE_LENGTH,
                );
            }
            Self::Matrix {
                leds,
                rows,
                cols,
                x,
                y,
                angle,
                length,
                map,
                ..
            } => {
                (*rows, *cols) = matrix_dimensions(*rows, *cols, map.len());
                *leds = (*leds).clamp(1, MAX_ZONE_MATRIX_LEDS);
                *x = sanitize_coord(*x, DEFAULT_CANVAS_X, MIN_CANVAS_X, MAX_CANVAS_X);
                *y = sanitize_coord(*y, DEFAULT_CANVAS_Y, MIN_CANVAS_Y, MAX_CANVAS_Y);
                *angle = sanitize_angle_deg(*angle);
                *length = sanitize_coord(
                    *length,
                    DEFAULT_ZONE_LENGTH,
                    min_matrix_width(*rows, *cols),
                    MAX_ZONE_LENGTH,
                );
                if map.len() > MAX_ZONE_MATRIX_MAP_LEN {
                    map.truncate(MAX_ZONE_MATRIX_MAP_LEN);
                }
            }
        }
    }

    pub fn total_leds(&self) -> usize {
        match self {
            Self::Fans {
                fans,
                leds_per_fan,
                ..
            } => (*fans)
                .min(MAX_ZONE_FANS)
                .saturating_mul((*leds_per_fan).min(MAX_ZONE_LEDS_PER_FAN)),
            Self::Strip { leds, .. } => (*leds).min(MAX_ZONE_STRIP_LEDS),
            Self::Matrix { leds, .. } => (*leds).min(MAX_ZONE_MATRIX_LEDS),
        }
    }

    pub fn shape_label(&self) -> &'static str {
        match self {
            Self::Fans { .. } => "Fans",
            Self::Strip { .. } => "Strip",
            Self::Matrix { .. } => "Matrix",
        }
    }

    pub fn center(&self) -> (f32, f32) {
        match self {
            Self::Fans { x, y, .. } | Self::Strip { x, y, .. } | Self::Matrix { x, y, .. } => {
                (*x, *y)
            }
        }
    }

    pub fn set_center(&mut self, cx: f32, cy: f32) {
        match self {
            Self::Fans { x, y, .. } | Self::Strip { x, y, .. } | Self::Matrix { x, y, .. } => {
                *x = cx;
                *y = cy;
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ZoneGeometry {
    pub zone_id: String,
    pub zone_name: String,
    /// Canvas coordinates `(0..CANVAS_W, 0..CANVAS_H)` for drawing on the case stage.
    pub canvas_pos: Arc<Vec<[f32; 2]>>,
    /// Normalized coordinates `(0..1, 0..1)` passed into lighting effects.
    pub norm_pos: Vec<[f32; 2]>,
    /// Normalized position `0..1` around each individual fan ring or along a strip/matrix row.
    pub local: Vec<f32>,
    /// Fan index within the zone.
    pub fan_index: Vec<usize>,
    /// Physical fan center coordinates in canvas units for drawing fan housing rings.
    pub fan_rings: Arc<Vec<([f32; 2], f32)>>,
}

impl ZoneGeometry {
    pub fn from_layout(zone: &ZoneConfig) -> Self {
        Self::mapped(zone, None)
    }

    pub(crate) fn from_accessory(
        zone: &ZoneConfig,
        accessory: Option<&crate::lighting_setup::AccessoryLayout>,
    ) -> Self {
        let map = accessory.filter(|a| a.matches(zone)).and_then(|a| a.physical_map());
        Self::mapped(zone, map)
    }

    /// Build in wire order. The effect samples the documented location for
    /// each signal position. Reversing the zone then reverses the whole chain
    /// once, just as it does for the generic case drawing.
    fn mapped(zone: &ZoneConfig, map: Option<crate::catalog::PhysicalLayout>) -> Self {
        let mut canvas_pos: Vec<[f32; 2]>;
        let mut local: Vec<f32>;
        let mut fan_index: Vec<usize>;
        let mut fan_rings: Vec<([f32; 2], f32)>;

        match &zone.layout {
            ZoneLayout::Fans {
                fans,
                leds_per_fan,
                x,
                y,
                angle,
                size,
                reverse,
            } => {
                let fan_count = (*fans).min(MAX_ZONE_FANS);
                let per_fan = (*leds_per_fan).min(MAX_ZONE_LEDS_PER_FAN);
                let total = fan_count * per_fan;
                canvas_pos = Vec::with_capacity(total);
                local = Vec::with_capacity(total);
                fan_index = Vec::with_capacity(total);
                fan_rings = Vec::with_capacity(fan_count);

                let (dy, dx) = angle.to_radians().sin_cos();
                let r = *size * 0.5;
                let gap = *size * 1.14;

                // Precompute the single-fan LED ring once on the stack (reused across all fans).
                let mut ring_off = [([0.0f32; 2], 0.0f32); MAX_ZONE_LEDS_PER_FAN];
                let inv_per = 1.0 / per_fan.max(1) as f32;
                let step = 2.0 * PI * inv_per;
                for (i, slot) in ring_off.iter_mut().take(per_fan).enumerate() {
                    let t = i as f32 * inv_per;
                    if let Some([px, py]) = map.and_then(|m| m.point(i)) {
                        let ox = (px - 0.5) * size;
                        let oy = (py - 0.5) * size;
                        *slot = ([dx * ox - dy * oy, dy * ox + dx * oy], t);
                    } else {
                        let (s, c) = (-PI * 0.5 + i as f32 * step).sin_cos();
                        *slot = ([r * c, r * s], t);
                    }
                }

                let half_span = (fan_count as f32 - 1.0) * 0.5;
                for f in 0..fan_count {
                    let off = (f as f32 - half_span) * gap;
                    let cx = *x + dx * off;
                    let cy = *y + dy * off;
                    fan_rings.push(([cx, cy], r));
                    for &([rx, ry], t) in &ring_off[..per_fan] {
                        canvas_pos.push([cx + rx, cy + ry]);
                        local.push(t);
                        fan_index.push(f);
                    }
                }
                if *reverse {
                    canvas_pos.reverse();
                    local.reverse();
                    fan_index.reverse();
                }
            }
            ZoneLayout::Strip {
                leds,
                x,
                y,
                angle,
                length,
                reverse,
            } => {
                let led_count = (*leds).min(MAX_ZONE_STRIP_LEDS);
                canvas_pos = Vec::with_capacity(led_count);
                local = Vec::with_capacity(led_count);
                fan_index = vec![0; led_count];
                fan_rings = Vec::new();

                let (dy, dx) = angle.to_radians().sin_cos();
                let inv_span = if led_count > 1 {
                    1.0 / (led_count - 1) as f32
                } else {
                    0.0
                };
                for i in 0..led_count {
                    // Preserve one pitch between units in a chain. A splitter
                    // has only one independently addressable copy of the map.
                    let mapped = map.and_then(|m| {
                        let width = m.order.len();
                        let offset = i.checked_rem(width)?;
                        let [px, py] = m.point(offset)?;
                        let span = (width - 1) as f32;
                        Some(((i - offset) as f32 + px * span, (py - 0.5) * span))
                    });
                    let (along, across) = mapped.unwrap_or((i as f32, 0.0));
                    let t = if led_count > 1 { along * inv_span } else { 0.5 };
                    let off = (t - 0.5) * *length;
                    let side = across * inv_span * *length;
                    canvas_pos.push([*x + dx * off - dy * side, *y + dy * off + dx * side]);
                    local.push(t);
                }
                if *reverse {
                    canvas_pos.reverse();
                    local.reverse();
                }
            }
            ZoneLayout::Matrix {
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
                let n = (*leds).min(MAX_ZONE_MATRIX_LEDS);
                let (r_cnt, c_cnt) = matrix_dimensions(*rows, *cols, map.len());
                canvas_pos = Vec::with_capacity(n);
                local = Vec::with_capacity(n);
                fan_index = vec![0; n];
                fan_rings = Vec::new();

                let (dy, dx) = angle.to_radians().sin_cos();
                let inv_c = 1.0 / c_cnt as f32;
                let inv_r = 1.0 / r_cnt as f32;
                let inv_c_local = 1.0 / c_cnt.saturating_sub(1).max(1) as f32;
                let height = *length * (r_cnt as f32 * inv_c);
                let len = *length;
                let cx0 = *x;
                let cy0 = *y;

                if map.is_empty() {
                    let max_r = r_cnt - 1;
                    for led in 0..n {
                        let r = (led / c_cnt).min(max_r);
                        let c = led % c_cnt;
                        let ox = ((c as f32 + 0.5) * inv_c - 0.5) * len;
                        let oy = ((r as f32 + 0.5) * inv_r - 0.5) * height;
                        canvas_pos.push([cx0 + dx * ox - dy * oy, cy0 + dy * ox + dx * oy]);
                        local.push(c as f32 * inv_c_local);
                    }
                } else {
                    const UNMAPPED: u32 = u32::MAX;
                    let default_cell = (((r_cnt - 1) as u32) << 16) | ((c_cnt - 1) as u32);
                    let max_r = r_cnt - 1;
                    let mut stack_cells = [UNMAPPED; 256];
                    let mut heap_cells: Vec<u32> = Vec::new();
                    let cells: &mut [u32] = if n <= stack_cells.len() {
                        &mut stack_cells[..n]
                    } else {
                        heap_cells.resize(n, UNMAPPED);
                        &mut heap_cells
                    };
                    for (idx, &led_val) in map.iter().take(MAX_ZONE_MATRIX_MAP_LEN).enumerate() {
                        if led_val >= 0 {
                            let led = led_val as usize;
                            if led < n && cells[led] == UNMAPPED {
                                let r = (idx / c_cnt).min(max_r);
                                let c = idx % c_cnt;
                                cells[led] = ((r as u32) << 16) | (c as u32);
                            }
                        }
                    }
                    for &packed in cells.iter() {
                        let rc = if packed == UNMAPPED { default_cell } else { packed };
                        let r = (rc >> 16) as usize;
                        let c = (rc & 0xFFFF) as usize;
                        let ox = ((c as f32 + 0.5) * inv_c - 0.5) * len;
                        let oy = ((r as f32 + 0.5) * inv_r - 0.5) * height;
                        canvas_pos.push([cx0 + dx * ox - dy * oy, cy0 + dy * ox + dx * oy]);
                        local.push(c as f32 * inv_c_local);
                    }
                }
                if *reverse {
                    canvas_pos.reverse();
                    local.reverse();
                }
            }
        }

        const INV_CANVAS_W: f32 = 1.0 / CANVAS_W;
        const INV_CANVAS_H: f32 = 1.0 / CANVAS_H;
        let norm_pos = canvas_pos
            .iter()
            .map(|&[cx, cy]| {
                [
                    if cx.is_finite() {
                        (cx * INV_CANVAS_W).clamp(0.0, 1.0)
                    } else {
                        0.5
                    },
                    if cy.is_finite() {
                        (cy * INV_CANVAS_H).clamp(0.0, 1.0)
                    } else {
                        0.5
                    },
                ]
            })
            .collect();

        Self {
            zone_id: zone.id.clone(),
            zone_name: zone.name.clone(),
            canvas_pos: Arc::new(canvas_pos),
            norm_pos,
            local,
            fan_index,
            fan_rings: Arc::new(fan_rings),
        }
    }

    pub fn len(&self) -> usize {
        self.norm_pos.len()
    }

    pub fn is_empty(&self) -> bool {
        self.norm_pos.is_empty()
    }
}

/// Default sample PC rig matching Airglow's side-view case stage.
pub fn sample_case_zones() -> Vec<ZoneConfig> {
    vec![
        ZoneConfig {
            id: "front-intake".to_string(),
            name: "Front intake (3×120mm)".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 3,
                leds_per_fan: 12,
                x: 1.36,
                y: 0.52,
                angle: 90.0,
                size: 0.21,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "top-radiator".to_string(),
            name: "Top radiator (2×140mm)".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 2,
                leds_per_fan: 16,
                x: 0.72,
                y: 0.17,
                angle: 0.0,
                size: 0.22,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "rear-exhaust".to_string(),
            name: "Rear exhaust (1×120mm)".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 1,
                leds_per_fan: 16,
                x: 0.22,
                y: 0.36,
                angle: 0.0,
                size: 0.21,
                reverse: false,
            },
        },
        ZoneConfig {
            id: "psu-strip".to_string(),
            name: "PSU shroud strip".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 24,
                x: 0.66,
                y: 0.83,
                angle: 0.0,
                length: 0.92,
                reverse: false,
            },
        },
    ]
}

const SAMPLE_ZONE_IDS: [&str; 4] = ["front-intake", "top-radiator", "rear-exhaust", "psu-strip"];

/// Returns `true` when `zones` only contains the built-in placeholder `sample_case_zones()`
/// (i.e. a fresh install that has not yet been bound to real hardware or customized).
pub fn is_sample_case_zones(zones: &[ZoneConfig]) -> bool {
    zones.is_empty()
        || zones
            .iter()
            .all(|z| SAMPLE_ZONE_IDS.contains(&z.id.as_str()))
}

/// Synthesizes hardware-bound zones (`nzxt-hub/ch*`, `asus-aura/argb*`, `asus-…/mainboard`, and
/// `openrgb:<slug>:<loc>/z<N>`) from discovered native HID and OpenRGB controllers, automatically
/// skipping OpenRGB controllers that duplicate an active native USB HID controller.
pub fn synthesize_hardware_zones(
    hid_specs: &[crate::devices::HidControllerSpec],
    openrgb_controllers: &[crate::openrgb::OpenRgbControllerMeta],
) -> Vec<ZoneConfig> {
    let mut zones = discover_hardware_zones(hid_specs, openrgb_controllers, &[], &[]);
    zones.truncate(MAX_CONFIG_ZONES);
    let hints = ZoneMount::sdk_hints(&zones, openrgb_controllers);
    let plan = PcLayout::with_mounts(PcLayout::suggest(&zones, &hints), &zones, &hints);
    plan.arrange(&mut zones, &hints);
    zones
}

/// Use exactly the instance prefixes chosen by the native writer, including
/// when a second controller is connected after the first was configured.
pub(crate) fn discover_hardware_zones(
    hid_specs: &[crate::devices::HidControllerSpec],
    openrgb_controllers: &[crate::openrgb::OpenRgbControllerMeta],
    existing: &[ZoneConfig],
    dismissed: &[String],
) -> Vec<ZoneConfig> {
    let mut zones = Vec::new();
    let native_vid_pids: Vec<(u16, u16)> = hid_specs
        .iter()
        .filter(|s| s.online && s.rgb_channels > 0)
        .map(|s| (s.vid, s.pid))
        .collect();

    let ids: Vec<_> = existing.iter().map(|z| z.id.clone()).collect();
    let prefixes = crate::devices::native_zone_prefixes(hid_specs, &ids, dismissed);
    let mut bound: Vec<_> = hid_specs.iter().zip(prefixes)
        .filter_map(|(spec, prefix)| prefix.map(|p| (spec, p)))
        .collect();
    bound.sort_by_key(|(spec, _)| (!spec.is_nzxt, spec.id.as_str()));
    let (mut nzxt_index, mut aura_index) = (0, 0);
    for (spec, prefix) in bound {
        let index = if spec.is_nzxt { &mut nzxt_index } else { &mut aura_index };
        *index += 1;
        let suffix = if matches!(prefix.as_str(), "nzxt-hub/ch" | "asus-aura/argb") {
            String::new()
        } else {
            format!(" #{index}")
        };
        let family = if spec.is_nzxt { "NZXT" } else { "ASUS Aura" };
        for output in spec.lighting_outputs(&prefix) {
            let layout = ZoneLayout::Strip {
                leds: output.initial_leds,
                x: DEFAULT_CANVAS_X, y: DEFAULT_CANVAS_Y, angle: 0.0,
                length: DEFAULT_ZONE_LENGTH, reverse: false,
            };
            zones.push(ZoneConfig {
                id: output.id,
                name: format!("{family}{suffix} {}", output.label),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout,
            });
        }
    }

    // OpenRGB controllers (excluding any controller already owned via native USB HID).
    // Positions are assigned together after filtering and merging, without cycling slots.
    let (cx, cy) = (DEFAULT_CANVAS_X, DEFAULT_CANVAS_Y);
    for ctrl in openrgb_controllers {
        if ctrl.link.native_owned || ctrl.matches_native_hid(&native_vid_pids) {
            continue;
        }
        let non_empty_zones: Vec<&crate::openrgb::OpenRgbZoneInfo> =
            ctrl.zones.iter().filter(|z| z.led_count > 0).collect();

        if !non_empty_zones.is_empty() {
            let multi = non_empty_zones.len() > 1;
            for z in non_empty_zones {
                let name = if multi {
                    format!("{} — {}", ctrl.name, z.name)
                } else {
                    ctrl.name.clone()
                };
                let layout = match z.zone_type {
                    crate::openrgb::OpenRgbZoneType::Matrix
                        if z.matrix_rows > 0 && z.matrix_cols > 0 =>
                    {
                        let (rows, cols) = matrix_dimensions(
                            z.matrix_rows, z.matrix_cols, z.matrix_map.len(),
                        );
                        ZoneLayout::Matrix {
                            leds: z.led_count.min(MAX_ZONE_MATRIX_LEDS),
                            rows,
                            cols,
                            x: cx,
                            y: cy,
                            angle: 0.0,
                            length: 0.56,
                            reverse: false,
                            map: z
                                .matrix_map
                                .iter()
                                .copied()
                                .take(MAX_ZONE_MATRIX_MAP_LEN)
                                .collect(),
                        }
                    }
                    _ => ZoneLayout::Strip {
                        leds: z.led_count.min(MAX_ZONE_STRIP_LEDS),
                        x: cx,
                        y: cy,
                        angle: 0.0,
                        length: if z.led_count <= 8 { 0.30 } else { 0.56 },
                        reverse: false,
                    },
                };
                zones.push(ZoneConfig {
                    id: ctrl.zone_id(z.index),
                    name,
                    enabled: true,
                    color_order: ColorOrder::Rgb,
                    layout,
                });
            }
        } else if ctrl.led_count > 0 {
            zones.push(ZoneConfig {
                id: ctrl.zone_id(0),
                name: ctrl.name.clone(),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: ctrl.led_count.min(MAX_ZONE_STRIP_LEDS),
                    x: cx,
                    y: cy,
                    angle: 0.0,
                    length: if ctrl.led_count <= 8 { 0.30 } else { 0.56 },
                    reverse: false,
                },
            });
        }
    }

    zones
}

/// Extracts the controller prefix of a hardware zone ID (everything before the last `/`,
/// e.g. `"nzxt-hub"` from `"nzxt-hub/ch1"`, `"asus-aura"` from `"asus-aura/argb2"`,
/// `"openrgb:gpu:i2c-0"` from `"openrgb:gpu:i2c-0/z0"`).
fn zone_controller_prefix(id: &str) -> Option<&str> {
    let (prefix, rest) = id.rsplit_once('/')?;
    if prefix.is_empty() || rest.is_empty() {
        None
    } else {
        Some(prefix)
    }
}

/// Extracts `(slug, zone_suffix)` from an OpenRGB zone ID:
/// - `"openrgb:my-gpu:loc/z2"` -> `Some(("my-gpu", "z2"))`
/// - `"openrgb:my-gpu/z2"` -> `Some(("my-gpu", "z2"))`
fn openrgb_slug_and_zone(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix("openrgb:")?;
    let (head, z_suffix) = rest.rsplit_once('/')?;
    if head.is_empty() || z_suffix.is_empty() {
        return None;
    }
    let slug = head.split_once(':').map_or(head, |(s, _)| s);
    (!slug.is_empty()).then_some((slug, z_suffix))
}

/// Counts `(zone_count, distinct_controller_count)` for an OpenRGB controller `slug` in `zones`.
fn openrgb_slug_stats(zones: &[ZoneConfig], slug: &str) -> (usize, usize) {
    let mut zone_count = 0usize;
    let mut prefixes: Vec<&str> = Vec::new();
    for z in zones {
        if let Some((s, _)) = openrgb_slug_and_zone(&z.id)
            && s == slug
        {
            zone_count += 1;
            if let Some(prefix) = zone_controller_prefix(&z.id)
                && !prefixes.contains(&prefix)
            {
                prefixes.push(prefix);
            }
        }
    }
    (zone_count, prefixes.len())
}

/// True when a discovered OpenRGB zone is already covered by an existing `openrgb:<slug>:*`
/// controller (preventing duplicates when an older config stored a slightly different location
/// segment, while still allowing genuinely additional physical controllers like a 2nd RAM stick).
fn openrgb_zone_already_covered(
    existing: &[ZoneConfig],
    discovered: &[ZoneConfig],
    z: &ZoneConfig,
    existing_prefixes: &[&str],
    include_siblings: bool,
) -> bool {
    let Some((slug, z_suffix)) = openrgb_slug_and_zone(&z.id) else {
        return false;
    };
    let (existing_zones, existing_ctrls) = openrgb_slug_stats(existing, slug);
    if existing_zones == 0 {
        return false;
    }
    // The caller already skipped identical ids. When the saved output on this
    // exact unit went dark, the number of active zones can stay the same even
    // though another output now has LEDs. A manual scan may add that sibling.
    let prefix_known = zone_controller_prefix(&z.id).is_some_and(|p| existing_prefixes.contains(&p));
    if include_siblings && prefix_known {
        return false;
    }
    let (discovered_zones, discovered_ctrls) = openrgb_slug_stats(discovered, slug);
    if existing_zones >= discovered_zones {
        return true;
    }
    if existing_ctrls >= discovered_ctrls {
        if !include_siblings {
            return true;
        }
        if existing
            .iter()
            .any(|cur| openrgb_slug_and_zone(&cur.id) == Some((slug, z_suffix)))
        {
            return true;
        }
    }
    false
}

fn merge_zones_impl(
    existing: &[ZoneConfig],
    discovered: &[ZoneConfig],
    dismissed: &[String],
    auto_new_controllers_only: bool,
    linked_prefixes: &[&str],
) -> Vec<ZoneConfig> {
    if discovered.is_empty() {
        return existing.to_vec();
    }
    // Onboard lights are opt-in. Their device-qualified IDs are independent
    // of legacy ARGB names, so an upgrade could mistake one for a new board.
    let skip = |z: &ZoneConfig| {
        dismissed.contains(&z.id)
            || (auto_new_controllers_only && crate::devices::is_aura_onboard_zone(&z.id))
    };
    if is_sample_case_zones(existing) {
        let filtered: Vec<ZoneConfig> = discovered
            .iter()
            .filter(|z| !skip(z))
            .take(MAX_CONFIG_ZONES)
            .cloned()
            .collect();
        return if filtered.is_empty() {
            existing.to_vec()
        } else {
            filtered
        };
    }

    let existing_prefixes: Vec<&str> = existing
        .iter()
        .filter_map(|cur| zone_controller_prefix(&cur.id))
        .chain(linked_prefixes.iter().copied())
        .collect();
    let mut added_prefixes: Vec<&str> = Vec::new();

    let mut merged = existing.to_vec();
    for z in discovered {
        if merged.len() >= MAX_CONFIG_ZONES {
            break;
        }
        if skip(z) {
            continue;
        }
        if merged.iter().any(|cur| cur.id == z.id) {
            continue;
        }
        let z_prefix = zone_controller_prefix(&z.id);
        if auto_new_controllers_only
            && let Some(prefix) = z_prefix
            && existing_prefixes.contains(&prefix)
        {
            continue;
        }
        let already_added_ctrl = z_prefix.is_some_and(|p| added_prefixes.contains(&p));
        if !already_added_ctrl
            && openrgb_zone_already_covered(
                &merged,
                discovered,
                z,
                &existing_prefixes,
                !auto_new_controllers_only,
            )
        {
            continue;
        }
        if let Some(prefix) = z_prefix
            && !added_prefixes.contains(&prefix)
        {
            added_prefixes.push(prefix);
        }
        merged.push(z.clone());
    }
    merged
}

/// Explicit hardware zone merge (used by manual "Rediscover zones"): replaces placeholder sample
/// zones on a fresh install, or preserves user-configured zones and appends any missing discovered
/// zones without duplicating an existing `openrgb:<slug>:*` controller whose zone count is already
/// covered under a different location segment.
pub fn merge_discovered_zones(
    existing: &[ZoneConfig],
    discovered: &[ZoneConfig],
) -> Vec<ZoneConfig> {
    merge_zones_impl(existing, discovered, &[], false, &[])
}

/// Automatic background hardware zone merge:
/// - When `is_sample_case_zones(existing)` is true, replaces placeholder sample zones with all
///   non-dismissed discovered zones except optional onboard LEDs.
/// - When `existing` already has custom or migrated zones, only appends zones belonging to
///   brand-new controllers (controller prefix not already present in `existing` and OpenRGB slug
///   not already covered) whose IDs are not in `dismissed_ids` — never re-adding intentionally
///   omitted sibling channels (e.g. unused `asus-aura/argb3` or `nzxt-hub/ch4`).
pub fn merge_discovered_zones_auto<I, S>(
    existing: &[ZoneConfig],
    discovered: &[ZoneConfig],
    dismissed_ids: I,
) -> Vec<ZoneConfig>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let dismissed: Vec<String> = dismissed_ids
        .into_iter()
        .map(|s| s.as_ref().to_string())
        .collect();
    merge_zones_impl(existing, discovered, &dismissed, true, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_coordinates_follow_wire_order_rotation_and_reverse() {
        let map = crate::catalog::PhysicalLayout {
            order: &[2, 0, 1],
            coordinates: &[[500, 500], [1000, 1000], [0, 0]],
            source: "fixture",
        };
        let mut zone = sample_case_zones().remove(0);
        zone.layout = ZoneLayout::Fans {
            fans: 2, leds_per_fan: 3, x: 0.8, y: 0.5, angle: 90.0, size: 0.2, reverse: false,
        };
        let first = ZoneGeometry::mapped(&zone, Some(map));
        assert_eq!(first.fan_index, [0, 0, 0, 1, 1, 1]);
        assert_eq!(first.canvas_pos[1], first.fan_rings[0].0);
        assert_eq!(first.canvas_pos[4], first.fan_rings[1].0);
        assert!((first.canvas_pos[0][0] - 0.9).abs() < 0.0001);
        assert!((first.canvas_pos[0][1] - 0.286).abs() < 0.0001);
        assert!((first.norm_pos[0][0] - 0.9 / CANVAS_W).abs() < 0.0001);
        if let ZoneLayout::Fans { reverse, .. } = &mut zone.layout { *reverse = true; }
        let reversed = ZoneGeometry::mapped(&zone, Some(map));
        assert!(first.canvas_pos.iter().eq(reversed.canvas_pos.iter().rev()));
        assert!(first.fan_index.iter().eq(reversed.fan_index.iter().rev()));
        // A chain of two mapped strips still has one pitch between units.
        zone.layout = ZoneLayout::Strip {
            leds: 6, x: 0.8, y: 0.5, angle: 0.0, length: 1.0, reverse: false,
        };
        let strip = ZoneGeometry::mapped(&zone, Some(map));
        for (i,p) in strip.canvas_pos.iter().enumerate() {
            assert!((p[0] - (0.3 + i as f32 * 0.2)).abs() < 0.0001);
            assert!((p[1] - (0.3 + (i % 3) as f32 * 0.2)).abs() < 0.0001);
        }
        assert!(map.point(3).is_none());
        assert_eq!(ZoneGeometry::from_accessory(&zone,None).canvas_pos,ZoneGeometry::from_layout(&zone).canvas_pos);
    }

    #[test]
    fn sample_case_builds_normalized_leds() {
        let zones = sample_case_zones();
        let geoms: Vec<_> = zones.iter().map(ZoneGeometry::from_layout).collect();
        assert_eq!(geoms[0].len(), 36);
        assert!(
            geoms.iter().all(|g| g.len() <= crate::devices::NZXT_MAX_LEDS),
            "sample case zones must fit within NZXT 40-LED channel limit"
        );
        assert_eq!(geoms[3].len(), 24);
        for g in &geoms {
            for [x, y] in &g.norm_pos {
                assert!((0.0..=1.0).contains(x));
                assert!((0.0..=1.0).contains(y));
            }
        }
    }

    #[test]
    fn matrix_layout_maps_cells_and_handles_holes() {
        let zone = ZoneConfig {
            id: "kb-matrix".to_string(),
            name: "Keyboard Matrix".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Matrix {
                leds: 4,
                rows: 2,
                cols: 3,
                x: 0.8,
                y: 0.5,
                angle: 0.0,
                length: 0.6,
                reverse: false,
                map: vec![0, -1, 1, 2, 3, -1],
            },
        };
        let geom = ZoneGeometry::from_layout(&zone);
        assert_eq!(geom.len(), 4);
        // LED 0 is col 0, row 0; LED 1 is col 2, row 0 -> x1 > x0, y1 == y0
        assert!(geom.canvas_pos[1][0] > geom.canvas_pos[0][0]);
        assert!((geom.canvas_pos[1][1] - geom.canvas_pos[0][1]).abs() < 1e-5);
        // LED 2 is col 0, row 1 -> y2 > y0
        assert!(geom.canvas_pos[2][1] > geom.canvas_pos[0][1]);
        assert_eq!(zone.layout.total_leds(), 4);
    }

    #[test]
    fn clamps_absurd_zone_counts_without_oom() {
        let huge_fans = ZoneConfig {
            id: "huge-fans".to_string(),
            name: "Corrupt Fans".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Fans {
                fans: 1_000_000_000,
                leds_per_fan: 500_000,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                size: 0.2,
                reverse: false,
            },
        };
        let geom = ZoneGeometry::from_layout(&huge_fans);
        assert_eq!(geom.fan_rings.len(), MAX_ZONE_FANS);
        assert_eq!(geom.len(), MAX_ZONE_FANS * MAX_ZONE_LEDS_PER_FAN);
        assert_eq!(huge_fans.layout.total_leds(), MAX_ZONE_FANS * MAX_ZONE_LEDS_PER_FAN);

        let mut huge_strip = ZoneConfig {
            id: "huge-strip".to_string(),
            name: "Corrupt Strip".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 1_000_000_000,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.8,
                reverse: false,
            },
        };
        assert_eq!(ZoneGeometry::from_layout(&huge_strip).len(), MAX_ZONE_STRIP_LEDS);
        huge_strip.layout.normalize();
        assert_eq!(huge_strip.layout.total_leds(), MAX_ZONE_STRIP_LEDS);

        let mut huge_matrix = ZoneConfig {
            id: "huge-matrix".to_string(),
            name: "Corrupt Matrix".to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Matrix {
                leds: 1_000_000_000,
                rows: 500,
                cols: 500,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.6,
                reverse: false,
                map: vec![0; MAX_ZONE_MATRIX_MAP_LEN + 100],
            },
        };
        assert_eq!(ZoneGeometry::from_layout(&huge_matrix).len(), MAX_ZONE_MATRIX_LEDS);
        huge_matrix.layout.normalize();
        match huge_matrix.layout {
            ZoneLayout::Matrix {
                leds,
                rows,
                cols,
                map,
                ..
            } => {
                assert_eq!(leds, MAX_ZONE_MATRIX_LEDS);
                assert_eq!(rows, MAX_ZONE_MATRIX_DIM);
                assert_eq!(cols, MAX_ZONE_MATRIX_DIM);
                assert_eq!(map.len(), MAX_ZONE_MATRIX_MAP_LEN);
            }
            _ => panic!("expected matrix layout"),
        }
    }

    #[test]
    fn discovery_respects_the_persistable_limit_after_dismissals_and_keeps_existing_zones() {
        let discovered: Vec<_> = (0..MAX_CONFIG_ZONES + 6)
            .map(|i| ZoneConfig {
                id: format!("openrgb:device-{i}:loc/z0"),
                name: format!("Device {i}"),
                enabled: true,
                color_order: ColorOrder::Rgb,
                layout: ZoneLayout::Strip {
                    leds: 8,
                    x: 0.8,
                    y: 0.5,
                    angle: 0.0,
                    length: 0.21,
                    reverse: false,
                },
            })
            .collect();
        let fresh = merge_discovered_zones_auto(
            &sample_case_zones(), &discovered, [&discovered[0].id],
        );
        assert_eq!(fresh, discovered[1..=MAX_CONFIG_ZONES]);
        let existing = &fresh[..MAX_CONFIG_ZONES - 1];
        let explicit = merge_discovered_zones(existing, &discovered);
        assert_eq!(explicit.len(), MAX_CONFIG_ZONES);
        assert_eq!(&explicit[..existing.len()], existing);
        assert_eq!(explicit.last().unwrap().id, discovered[0].id);
        assert_eq!(merge_discovered_zones(&fresh, &discovered), fresh);
    }

    #[test]
    fn native_instances_use_independent_channels_and_honor_existing_legacy_ids() {
        use crate::devices::{HidControllerSpec, NZXT_CONTROL_HUB_PID, NZXT_VID};
        let controller = |suffix: &str| HidControllerSpec {
            id: format!("nzxt-2022-{suffix}"),
            path_alias: None,
            name: "NZXT Control Hub".into(),
            vid: NZXT_VID,
            pid: NZXT_CONTROL_HUB_PID,
            rgb_channels: 5,
            fan_ports: 5,
            online: true,
            is_nzxt: true,
            is_asus_aura: false,
            aura_onboard_leds: 0,
        };
        let specs = [controller("b"), controller("a")];
        let fresh = synthesize_hardware_zones(&specs, &[]);
        assert_eq!(fresh.len(), 10);
        assert_eq!(fresh[0].id, "nzxt-2022-a/ch1");
        assert_eq!(fresh[5].id, "nzxt-2022-b/ch1");
        assert_ne!(fresh[0].name, fresh[5].name);
        assert_ne!(fresh[0].layout.center(), fresh[5].layout.center());
        let legacy = synthesize_hardware_zones(&specs[1..], &[]);
        let discovered = discover_hardware_zones(&specs, &[], &legacy, &[]);
        let merged = merge_discovered_zones(&legacy, &discovered);
        assert_eq!(&merged[..5], &legacy);
        assert_eq!(merged.len(), 10);
        assert_eq!(merged[5].id, "nzxt-2022-b/ch1");
        let remaining = discover_hardware_zones(&specs[..1], &[], &merged, &[]);
        assert_eq!(remaining[0].id, "nzxt-2022-b/ch1");

        let duplicates = [
            controller("11223344-aaaaaaaa"),
            controller("11223344-bbbbbbbb"),
        ];
        let saved = synthesize_hardware_zones(&duplicates, &[]);
        let mut survivor = controller("11223344");
        survivor.path_alias = Some(duplicates[1].id.clone());
        let current = discover_hardware_zones(&[survivor], &[], &saved, &[]);
        assert_eq!(current[0].id, "nzxt-2022-11223344-bbbbbbbb/ch1");
        assert_eq!(merge_discovered_zones(&saved, &current), saved);

        let mut bank: Vec<_> = (0..20).map(|i| controller(&format!("hub-{i:02}"))).collect();
        let zones = synthesize_hardware_zones(&bank, &[]);
        assert_eq!(zones.len(), 100);
        let centers: std::collections::BTreeSet<_> = zones.iter().map(|z| {
            let (x, y) = z.layout.center();
            (x.to_bits(), y.to_bits())
        }).collect();
        assert_eq!(centers.len(), zones.len());
        bank.reverse();
        assert_eq!(zones, synthesize_hardware_zones(&bank, &[]));
    }

    #[test]
    fn synthesizes_hardware_zones_and_deduplicates_native_hid_from_openrgb() {
        use crate::devices::{ASUS_AURA_19AF_PID, ASUS_VID, HidControllerSpec, NZXT_CONTROL_HUB_PID, NZXT_VID};
        use crate::openrgb::{OpenRgbControllerMeta, OpenRgbZoneInfo, OpenRgbZoneType};

        let hid = vec![
            HidControllerSpec {
                id: "nzxt-2022".to_string(),
                path_alias: None,
                name: "NZXT Control Hub".to_string(),
                vid: NZXT_VID,
                pid: NZXT_CONTROL_HUB_PID,
                rgb_channels: 5,
                fan_ports: 5,
                online: true,
                is_nzxt: true,
                is_asus_aura: false,
                aura_onboard_leds: 0,
            },
            HidControllerSpec {
                id: "asus-19af".to_string(),
                path_alias: None,
                name: "ASUS Aura USB".to_string(),
                vid: ASUS_VID,
                pid: ASUS_AURA_19AF_PID,
                rgb_channels: 3,
                fan_ports: 0,
                online: true,
                is_nzxt: false,
                is_asus_aura: true,
                aura_onboard_leds: 0,
            },
        ];

        let orgb = vec![
            // Duplicate of the native ASUS Aura HID controller -> MUST be skipped!
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 0,
                device_type: 0,
                name: "ASUS AURA LED Controller".to_string(),
                slug: "asus-aura-led-controller".to_string(),
                vendor: "ASUS".to_string(),
                description: String::new(),
                version: String::new(),
                serial: String::new(),
                location: r"HID: \\?\hid#vid_0b05&pid_19af&mi_02#7&1234".to_string(),
                location_key: "loc-1234".to_string(),
                led_count: 40,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "ARGB 1".to_string(),
                    zone_type: OpenRgbZoneType::Linear,
                    led_count: 40,
                    leds_min: 0,
                    leds_max: 120,
                    start_led: 0,
                    matrix_rows: 0,
                    matrix_cols: 0,
                    matrix_map: Vec::new(),
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((ASUS_VID, ASUS_AURA_19AF_PID)),
                remote_sdk: false,
            },
            // Distinct OpenRGB keyboard matrix -> MUST be included!
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 1,
                device_type: 5,
                name: "Keychron K2 HE".to_string(),
                slug: "keychron-k2-he".to_string(),
                vendor: "Keychron".to_string(),
                description: String::new(),
                version: String::new(),
                serial: "ABC123".to_string(),
                location: r"HID: \\?\hid#vid_3434&pid_0a21#...".to_string(),
                location_key: "abc123".to_string(),
                led_count: 84,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "Keyboard".to_string(),
                    zone_type: OpenRgbZoneType::Matrix,
                    led_count: 84,
                    leds_min: 84,
                    leds_max: 84,
                    start_led: 0,
                    matrix_rows: 6,
                    matrix_cols: 16,
                    matrix_map: vec![0, 1, -1, 2],
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((0x3434, 0x0A21)),
                remote_sdk: false,
            },
        ];

        let synth = synthesize_hardware_zones(&hid, &orgb);
        // 5 NZXT + 3 ASUS Aura + 1 Keychron (duplicate ASUS OpenRGB skipped!) = 9 zones
        assert_eq!(synth.len(), 9);
        assert!(synth.iter().any(|z| z.id == "nzxt-hub/ch5"));
        assert!(synth.iter().any(|z| z.id == "asus-aura/argb3"));
        assert!(synth.iter().any(|z| z.id == "openrgb:keychron-k2-he:abc123/z0"));
        assert!(!synth.iter().any(|z| z.id.contains("asus-aura-led-controller")));

        // An explicitly configured remote SDK can report the same USB model
        // as the locally owned motherboard. Both machines keep their zones.
        let mut remote = orgb[0].clone();
        remote.remote_sdk = true;
        let remote_id = remote.zone_id(0);
        let with_remote = synthesize_hardware_zones(&hid, &[remote]);
        assert!(with_remote.iter().any(|z| z.id == remote_id));
        assert!(with_remote.iter().any(|z| z.id == "asus-aura/argb3"));

        // Fresh install replaces sample_case_zones() cleanly
        let sample = sample_case_zones();
        assert!(is_sample_case_zones(&sample));
        let merged = merge_discovered_zones(&sample, &synth);
        assert_eq!(merged.len(), 9);
        assert!(!is_sample_case_zones(&merged));
    }

    #[test]
    fn auto_merge_preserves_omitted_siblings_dismissed_zones_and_legacy_openrgb_locations() {
        let strip = |id: &str, name: &str| ZoneConfig {
            id: id.to_string(),
            name: name.to_string(),
            enabled: true,
            color_order: ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 12,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.5,
                reverse: false,
            },
        };

        // Custom/migrated config intentionally omits asus-aura/argb3 and nzxt-hub/ch3, and has
        // 4 RTX 5080 zones whose location segment differs slightly from a newly synthesized ID.
        let existing = vec![
            strip("nzxt-hub/ch1", "Front"),
            strip("nzxt-hub/ch2", "Top"),
            strip("asus-aura/argb1", "Strimer"),
            strip("asus-aura/argb2", "Pump"),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:legacy-loc/z0",
                "Right fan",
            ),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:legacy-loc/z1",
                "Left fan",
            ),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:legacy-loc/z2",
                "Center fan",
            ),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:legacy-loc/z3",
                "Side",
            ),
            strip("openrgb:corsair-ram:addr-58/z0", "RAM 1"),
        ];

        let discovered = vec![
            strip("nzxt-hub/ch1", "NZXT Channel 1"),
            strip("nzxt-hub/ch2", "NZXT Channel 2"),
            strip("nzxt-hub/ch3", "NZXT Channel 3"),
            strip("asus-aura/argb1", "ASUS Aura ARGB 1"),
            strip("asus-aura/argb2", "ASUS Aura ARGB 2"),
            strip("asus-aura/argb3", "ASUS Aura ARGB 3"),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:i2c-nvidia-gpu-0/z0",
                "GPU 0",
            ),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:i2c-nvidia-gpu-0/z1",
                "GPU 1",
            ),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:i2c-nvidia-gpu-0/z2",
                "GPU 2",
            ),
            strip(
                "openrgb:gigabyte-geforce-rtx-5080-gaming-oc:i2c-nvidia-gpu-0/z3",
                "GPU 3",
            ),
            strip("openrgb:corsair-ram:addr-58/z0", "RAM 1"),
            strip("openrgb:corsair-ram:addr-59/z0", "RAM 2"),
            strip("openrgb:new-keyboard:sn1/z0", "Keyboard"),
            strip("openrgb:dismissed-mouse:sn2/z0", "Mouse"),
        ];

        let dismissed = vec!["openrgb:dismissed-mouse:sn2/z0".to_string()];
        let auto_merged = merge_discovered_zones_auto(&existing, &discovered, &dismissed);
        let auto_ids: Vec<&str> = auto_merged.iter().map(|z| z.id.as_str()).collect();

        // Must NOT re-add omitted siblings on already-configured HID controllers.
        assert!(!auto_ids.contains(&"nzxt-hub/ch3"));
        assert!(!auto_ids.contains(&"asus-aura/argb3"));
        // Must NOT duplicate RTX 5080 even with a different location segment.
        assert!(!auto_ids.iter().any(|id| id.contains("i2c-nvidia-gpu-0")));
        // Must NOT re-add dismissed controller.
        assert!(!auto_ids.contains(&"openrgb:dismissed-mouse:sn2/z0"));
        // MUST add genuinely new physical controllers (2nd RAM stick + new keyboard).
        assert!(auto_ids.contains(&"openrgb:corsair-ram:addr-59/z0"));
        assert!(auto_ids.contains(&"openrgb:new-keyboard:sn1/z0"));
        assert_eq!(auto_merged.len(), existing.len() + 2);

        // Explicit Rediscover (merge_discovered_zones) restores missing HID siblings & dismissed
        // hardware, while STILL never duplicating the already-covered RTX 5080 slug.
        let explicit_merged = merge_discovered_zones(&existing, &discovered);
        let explicit_ids: Vec<&str> = explicit_merged.iter().map(|z| z.id.as_str()).collect();
        assert!(explicit_ids.contains(&"nzxt-hub/ch3"));
        assert!(explicit_ids.contains(&"asus-aura/argb3"));
        assert!(explicit_ids.contains(&"openrgb:dismissed-mouse:sn2/z0"));
        assert!(!explicit_ids.iter().any(|id| id.contains("i2c-nvidia-gpu-0")));

        // Fresh sample install with one dismissed zone replaces samples with all non-dismissed.
        let sample = sample_case_zones();
        let fresh_auto = merge_discovered_zones_auto(&sample, &discovered, &dismissed);
        assert!(!is_sample_case_zones(&fresh_auto));
        assert!(!fresh_auto
            .iter()
            .any(|z| z.id == "openrgb:dismissed-mouse:sn2/z0"));
        assert!(fresh_auto
            .iter()
            .any(|z| z.id == "openrgb:new-keyboard:sn1/z0"));
    }

    #[test]
    fn fan_only_nzxt_and_external_asus_terminal_are_synthesized_from_openrgb() {
        use crate::devices::HidControllerSpec;
        use crate::openrgb::{OpenRgbControllerMeta, OpenRgbZoneInfo, OpenRgbZoneType};

        let hid = vec![
            HidControllerSpec {
                id: "nzxt-2011".to_string(),
                path_alias: None,
                name: "NZXT RGB & Fan Controller".to_string(),
                vid: 0x1E71,
                pid: 0x2011,
                rgb_channels: 0,
                fan_ports: 3,
                online: true,
                is_nzxt: true,
                is_asus_aura: false,
                aura_onboard_leds: 0,
            },
            HidControllerSpec {
                id: "asus-19af".to_string(),
                path_alias: None,
                name: "ASUS Aura USB".to_string(),
                vid: 0x0B05,
                pid: 0x19AF,
                rgb_channels: 3,
                fan_ports: 0,
                online: true,
                is_nzxt: false,
                is_asus_aura: true,
                aura_onboard_leds: 0,
            },
        ];

        let orgb = vec![
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 0,
                device_type: 1,
                name: "NZXT RGB & Fan Controller".to_string(),
                slug: "nzxt-rgb-fan-controller".to_string(),
                vendor: "NZXT".to_string(),
                description: String::new(),
                version: String::new(),
                serial: String::new(),
                location: r"HID: \\?\hid#vid_1e71&pid_2011#7&9999".to_string(),
                location_key: "hid-vid-1e71-pid-2011-7-9999".to_string(),
                led_count: 24,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "Channel 1".to_string(),
                    zone_type: OpenRgbZoneType::Linear,
                    led_count: 24,
                    leds_min: 0,
                    leds_max: 40,
                    start_led: 0,
                    matrix_rows: 0,
                    matrix_cols: 0,
                    matrix_map: Vec::new(),
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((0x1E71, 0x2011)),
                remote_sdk: false,
            },
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 1,
                device_type: 0,
                name: "ASUS AURA LED Controller".to_string(),
                slug: "asus-aura-led-controller".to_string(),
                vendor: "ASUS".to_string(),
                description: String::new(),
                version: String::new(),
                serial: String::new(),
                location: r"HID: \\?\hid#vid_0b05&pid_19af&mi_02#...".to_string(),
                location_key: "hid-vid-0b05-pid-19af".to_string(),
                led_count: 40,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "ARGB 1".to_string(),
                    zone_type: OpenRgbZoneType::Linear,
                    led_count: 40,
                    leds_min: 0,
                    leds_max: 120,
                    start_led: 0,
                    matrix_rows: 0,
                    matrix_cols: 0,
                    matrix_map: Vec::new(),
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((0x0B05, 0x19AF)),
                remote_sdk: false,
            },
            OpenRgbControllerMeta {
                link: Default::default(),
                index: 2,
                device_type: 1,
                name: "ASUS ROG Aura Terminal Addressable".to_string(),
                slug: "asus-rog-aura-terminal-addressable".to_string(),
                vendor: "ASUS".to_string(),
                description: String::new(),
                version: String::new(),
                serial: String::new(),
                location: r"HID: \\?\hid#vid_0b05&pid_1889&mi_00#...".to_string(),
                location_key: "hid-vid-0b05-pid-1889".to_string(),
                led_count: 20,
                zones: vec![OpenRgbZoneInfo {
                    setup: Default::default(),
                    index: 0,
                    name: "Channel 1".to_string(),
                    zone_type: OpenRgbZoneType::Linear,
                    led_count: 20,
                    leds_min: 0,
                    leds_max: 90,
                    start_led: 0,
                    matrix_rows: 0,
                    matrix_cols: 0,
                    matrix_map: Vec::new(),
                }],
                active_mode: 0,
                direct_mode_index: Some(0),
                has_direct_mode: true,
                usb_vid_pid: Some((0x0B05, 0x1889)),
                remote_sdk: false,
            },
        ];

        let synth = synthesize_hardware_zones(&hid, &orgb);
        // 3 native ASUS ARGB headers + 1 OpenRGB NZXT 0x2011 + 1 OpenRGB ASUS Terminal 0x1889 = 5
        // (native ASUS 0x19AF is deduplicated from OpenRGB; fan-only NZXT 0x2011 is NOT!)
        assert_eq!(synth.len(), 5);
        assert!(synth.iter().any(|z| z.id == "asus-aura/argb1"));
        assert!(synth
            .iter()
            .any(|z| z.id.starts_with("openrgb:nzxt-rgb-fan-controller:")));
        assert!(synth
            .iter()
            .any(|z| z.id.starts_with("openrgb:asus-rog-aura-terminal-addressable:")));
        assert!(!synth
            .iter()
            .any(|z| z.id.starts_with("openrgb:asus-aura-led-controller:")));
    }

    #[test]
    fn legacy_openrgb_location_plus_second_controller_does_not_duplicate() {
        let strip = |id: &str| ZoneConfig {
            id: id.to_string(),
            name: id.to_string(),
            enabled: true,
            color_order: crate::config::ColorOrder::Rgb,
            layout: ZoneLayout::Strip {
                leds: 10,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                length: 0.5,
                reverse: false,
            },
        };
        let existing = vec![strip("openrgb:corsair-ram:legacy-loc/z0")];
        let discovered = vec![
            strip("openrgb:corsair-ram:addr-58/z0"),
            strip("openrgb:corsair-ram:addr-59/z0"),
        ];
        let merged = merge_discovered_zones_auto(&existing, &discovered, Vec::<String>::new());
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "openrgb:corsair-ram:legacy-loc/z0");
        assert_eq!(merged[1].id, "openrgb:corsair-ram:addr-58/z0");

        let explicit = merge_discovered_zones(&existing, &discovered);
        assert_eq!(explicit.len(), 2);
    }

    #[test]
    fn normalize_sanitizes_non_finite_coordinates_wraps_angles_and_enforces_minimum_one_led() {
        // Sample case zones must be a strict fixed point under normalize().
        let orig_samples = sample_case_zones();
        let mut normalized_samples = orig_samples.clone();
        for z in &mut normalized_samples {
            z.layout.normalize();
        }
        assert_eq!(normalized_samples, orig_samples);

        let mut bad_fans = ZoneLayout::Fans {
            fans: 0,
            leds_per_fan: 0,
            x: f32::NAN,
            y: f32::INFINITY,
            angle: -90.0,
            size: -5.0,
            reverse: false,
        };
        bad_fans.normalize();
        match bad_fans {
            ZoneLayout::Fans {
                fans,
                leds_per_fan,
                x,
                y,
                angle,
                size,
                ..
            } => {
                assert_eq!(fans, 1);
                assert_eq!(leds_per_fan, 1);
                assert!((x - 0.8).abs() < 1e-6);
                assert!((y - 0.5).abs() < 1e-6);
                assert!((angle - 270.0).abs() < 1e-6);
                assert!((size - 0.02).abs() < 1e-6);
            }
            _ => panic!("expected fans"),
        }

        let mut bad_strip = ZoneLayout::Strip {
            leds: 0,
            x: 999.0,
            y: -999.0,
            angle: f32::NEG_INFINITY,
            length: f32::NAN,
            reverse: true,
        };
        bad_strip.normalize();
        match bad_strip {
            ZoneLayout::Strip {
                leds,
                x,
                y,
                angle,
                length,
                ..
            } => {
                assert_eq!(leds, 1);
                assert!((x - 2.6).abs() < 1e-6);
                assert!((y - (-1.0)).abs() < 1e-6);
                assert_eq!(angle, 0.0);
                assert!((length - 0.5).abs() < 1e-6);
            }
            _ => panic!("expected strip"),
        }

        // Tiny negative float (-1e-9) whose f32 rem_euclid(360.0) rounds to 360.0 must wrap to 0.0.
        let mut tiny_neg_angle = ZoneLayout::Matrix {
            leds: 0,
            rows: 0,
            cols: 0,
            x: 1.55,
            y: 0.95,
            angle: -1e-9,
            length: 0.0,
            reverse: false,
            map: Vec::new(),
        };
        tiny_neg_angle.normalize();
        match tiny_neg_angle {
            ZoneLayout::Matrix {
                leds,
                rows,
                cols,
                x,
                y,
                angle,
                length,
                ..
            } => {
                assert_eq!(leds, 1);
                assert_eq!(rows, 1);
                assert_eq!(cols, 1);
                assert!((x - 1.55).abs() < 1e-6);
                assert!((y - 0.95).abs() < 1e-6);
                assert!((0.0..360.0).contains(&angle));
                assert!((length - 0.02).abs() < 1e-6);
            }
            _ => panic!("expected matrix"),
        }
    }
}
