//! Zone shapes -> LED positions on the shared 1.6 x 1.0 PC case canvas.

use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

use crate::config::{ColorOrder, ZoneConfig};

pub const CANVAS_W: f32 = 1.6;
pub const CANVAS_H: f32 = 1.0;

pub const MAX_ZONE_FANS: usize = 32;
pub const MAX_ZONE_LEDS_PER_FAN: usize = 64;
pub const MAX_ZONE_STRIP_LEDS: usize = 512;
pub const MAX_ZONE_MATRIX_DIM: usize = 64;
pub const MAX_ZONE_MATRIX_LEDS: usize = MAX_ZONE_MATRIX_DIM * MAX_ZONE_MATRIX_DIM;
pub const MAX_ZONE_MATRIX_MAP_LEN: usize = 4096;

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
    /// Clamps LED/fan/matrix counts to safe upper bounds so corrupt configs cannot OOM or hang.
    pub fn normalize(&mut self) {
        match self {
            Self::Fans {
                fans,
                leds_per_fan,
                ..
            } => {
                *fans = (*fans).min(MAX_ZONE_FANS);
                *leds_per_fan = (*leds_per_fan).min(MAX_ZONE_LEDS_PER_FAN);
            }
            Self::Strip { leds, .. } => {
                *leds = (*leds).min(MAX_ZONE_STRIP_LEDS);
            }
            Self::Matrix {
                leds,
                rows,
                cols,
                map,
                ..
            } => {
                *rows = (*rows).clamp(1, MAX_ZONE_MATRIX_DIM);
                *cols = (*cols).clamp(1, MAX_ZONE_MATRIX_DIM);
                *leds = (*leds).min(MAX_ZONE_MATRIX_LEDS);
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
        let total = zone.layout.total_leds();
        let mut canvas_pos = Vec::with_capacity(total);
        let mut local = Vec::with_capacity(total);
        let mut fan_index = Vec::with_capacity(total);
        let mut fan_rings = Vec::new();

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
                fan_rings.reserve(fan_count);
                let (dy, dx) = angle.to_radians().sin_cos();
                let r = *size * 0.5;
                let gap = *size * 1.14;
                // Precompute per-LED ring offsets once and reuse across every fan in the zone.
                let mut ring_offsets = [([0.0f32; 2], 0.0f32); MAX_ZONE_LEDS_PER_FAN];
                let inv_per_fan = 1.0 / per_fan.max(1) as f32;
                for (i, slot) in ring_offsets.iter_mut().take(per_fan).enumerate() {
                    let t = i as f32 * inv_per_fan;
                    let (sth, cth) = (-PI * 0.5 + t * TAU).sin_cos();
                    *slot = ([r * cth, r * sth], t);
                }
                let half_span = (fan_count as f32 - 1.0) * 0.5;
                for f in 0..fan_count {
                    let off = (f as f32 - half_span) * gap;
                    let cx = *x + dx * off;
                    let cy = *y + dy * off;
                    fan_rings.push(([cx, cy], r));
                    for &([ox, oy], t) in ring_offsets.iter().take(per_fan) {
                        canvas_pos.push([cx + ox, cy + oy]);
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
                let (dy, dx) = angle.to_radians().sin_cos();
                let inv_denom = if led_count > 1 {
                    1.0 / (led_count - 1) as f32
                } else {
                    0.0
                };
                for i in 0..led_count {
                    let t = if led_count > 1 {
                        i as f32 * inv_denom
                    } else {
                        0.5
                    };
                    let off = (t - 0.5) * *length;
                    canvas_pos.push([*x + dx * off, *y + dy * off]);
                    local.push(t);
                    fan_index.push(0);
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
                let r_cnt = (*rows).clamp(1, MAX_ZONE_MATRIX_DIM);
                let c_cnt = (*cols).clamp(1, MAX_ZONE_MATRIX_DIM);
                let (dy, dx) = angle.to_radians().sin_cos();
                let inv_c = 1.0 / c_cnt as f32;
                let inv_r = 1.0 / r_cnt as f32;
                let height = *length * r_cnt as f32 * inv_c;
                let inv_local = 1.0 / c_cnt.saturating_sub(1).max(1) as f32;

                if map.is_empty() {
                    for led in 0..n {
                        let r = (led / c_cnt).min(r_cnt - 1);
                        let c = led % c_cnt;
                        let ox = ((c as f32 + 0.5) * inv_c - 0.5) * *length;
                        let oy = ((r as f32 + 0.5) * inv_r - 0.5) * height;
                        canvas_pos.push([*x + dx * ox - dy * oy, *y + dy * ox + dx * oy]);
                        local.push(c as f32 * inv_local);
                        fan_index.push(0);
                    }
                } else {
                    const UNSET: u16 = u16::MAX;
                    let mut cells = vec![(UNSET, UNSET); n];
                    for (idx, &led_val) in map.iter().take(MAX_ZONE_MATRIX_MAP_LEN).enumerate() {
                        if led_val >= 0 {
                            let led = led_val as usize;
                            if led < n && cells[led].0 == UNSET {
                                let r = (idx / c_cnt).min(r_cnt - 1) as u16;
                                let c = (idx % c_cnt) as u16;
                                cells[led] = (r, c);
                            }
                        }
                    }
                    let fallback = ((r_cnt - 1) as u16, (c_cnt - 1) as u16);
                    for &(raw_r, raw_c) in &cells {
                        let (r, c) = if raw_r == UNSET { fallback } else { (raw_r, raw_c) };
                        let ox = ((c as f32 + 0.5) * inv_c - 0.5) * *length;
                        let oy = ((r as f32 + 0.5) * inv_r - 0.5) * height;
                        canvas_pos.push([*x + dx * ox - dy * oy, *y + dy * ox + dx * oy]);
                        local.push(c as f32 * inv_local);
                        fan_index.push(0);
                    }
                }
                if *reverse {
                    canvas_pos.reverse();
                    local.reverse();
                    fan_index.reverse();
                }
            }
        }

        const INV_CANVAS_W: f32 = 1.0 / CANVAS_W;
        let norm_pos = canvas_pos
            .iter()
            .map(|[cx, cy]| [(cx * INV_CANVAS_W).clamp(0.0, 1.0), cy.clamp(0.0, 1.0)])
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

    /// Returns a copy translated by `(dx, dy)` in canvas units without recomputing trig or matrix maps.
    pub fn translated(&self, dx: f32, dy: f32) -> Self {
        const INV_CANVAS_W: f32 = 1.0 / CANVAS_W;
        let canvas_pos: Vec<[f32; 2]> = self
            .canvas_pos
            .iter()
            .map(|&[cx, cy]| [cx + dx, cy + dy])
            .collect();
        let norm_pos: Vec<[f32; 2]> = canvas_pos
            .iter()
            .map(|&[cx, cy]| [(cx * INV_CANVAS_W).clamp(0.0, 1.0), cy.clamp(0.0, 1.0)])
            .collect();
        let fan_rings: Vec<([f32; 2], f32)> = self
            .fan_rings
            .iter()
            .map(|&([cx, cy], r)| ([cx + dx, cy + dy], r))
            .collect();
        Self {
            zone_id: self.zone_id.clone(),
            zone_name: self.zone_name.clone(),
            canvas_pos: Arc::new(canvas_pos),
            norm_pos,
            local: self.local.clone(),
            fan_index: self.fan_index.clone(),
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
                leds_per_fan: 16,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_case_builds_normalized_leds() {
        let zones = sample_case_zones();
        let geoms: Vec<_> = zones.iter().map(ZoneGeometry::from_layout).collect();
        assert_eq!(geoms[0].len(), 48);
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
}
