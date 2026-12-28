//! Interactive GPU-accelerated Living Rig stage canvas with smart multi-layer `canvas::Cache`
//! separation (static chassis/PCB/keycaps cached; dynamic LEDs, spinning blades, AIO LCD temp
//! screen, GPU micro-badge, airflow ribbons, hover Zone X-Ray tooltip, and Arrange snap
//! crosshairs rendered smoothly per frame).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};

/// Fast non-cryptographic 64-bit FNV-1a hasher for per-frame stage cache keys (~6× faster than SipHash).
struct Fnv1aHasher(u64);

impl Fnv1aHasher {
    #[inline]
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
}

impl Hasher for Fnv1aHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        self.0 = h;
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

type DefaultHasher = Fnv1aHasher;

use airglow_core::config::{DesignPalette, RigStyle, TempUnit, ZoneOverride};
use airglow_core::effects::EffectId;
use airglow_core::engine::ZoneFrame;
use airglow_core::geometry::{CANVAS_H, CANVAS_W, LayoutEdit, LayoutRect, PcLayout, PcPreset, ZoneLayout};
use iced::{Color, Point, Rectangle, Renderer, Size, Theme, keyboard, mouse, touch};
use iced::widget::canvas::{
    self, Action, Event, Fill, Frame, Geometry, Gradient, LineCap, LineDash, LineJoin, Path,
    Stroke, gradient, path::Arc,
};

use crate::theme::{rgb, rgba};
mod studio;

#[derive(Debug, Clone, PartialEq)]
pub enum StageMessage {
    SelectZone(Option<String>),
    MoveZone { zone_id: String, x: f32, y: f32 },
    EditLayout(LayoutEdit),
    CancelLayout,
}

pub struct CaseStageCanvas<'a> {
    pub pc_layout: Option<PcLayout>,
    pub frames: &'a [ZoneFrame],
    pub zone_overrides: &'a BTreeMap<String, ZoneOverride>,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub rig_style: RigStyle,
    pub airflow_lines: bool,
    pub spinning_fans: bool,
    pub ambient_bloom: bool,
    pub lights_on: bool,
    pub show_labels: bool,
    pub arrange_mode: bool,
    pub selected_zone: Option<&'a str>,
    pub active_effect: EffectId,
    pub temp_unit: TempUnit,
    pub anim_t: f32,
    pub fan_duty: u8,
    pub cpu_temp: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub ambient_rgb: [u8; 3],
    pub eyebrow: Option<&'a str>,
    pub animate_lighting: bool,
}

#[derive(Default)]
struct CachedStageLabels {
    key: Option<u64>,
    labels: Vec<ResolvedZoneLabel>,
}

struct CachedFanSeg {
    led0: usize,
    led1: usize,
    from: Point,
    to: Point,
    arc_path: Path,
}

struct CachedFanRing {
    center: Point,
    r: f32,
    led_indices: Vec<usize>,
    full_circle: Path,
    segs: Vec<CachedFanSeg>,
}

struct CachedStripRun {
    start_idx: usize,
    end_idx: usize,
    from: Point,
    to: Point,
    path: Path,
    offsets: [f32; 8],
    len: usize,
}

struct CachedStripChain {
    start_idx: usize,
    end_idx: usize,
    from: Point,
    to: Point,
    line_path: Path,
    pick_count: usize,
    picks: [usize; 8],
    offsets: [f32; 8],
    runs: Vec<CachedStripRun>,
}

struct CachedZoneTopo {
    screen_pts: Vec<Point>,
    anchor: Point,
    screen_aabb: Option<(f32, f32, f32, f32)>,
    world_center_x: f32,
    dense: bool,
    is_matrix: bool,
    led_r: f32,
    fan_rings: Vec<CachedFanRing>,
    all_leds_on_rings: bool,
    strip_chains: Vec<CachedStripChain>,
}

#[derive(Default)]
struct CachedStageTopo {
    key: Option<u64>,
    zones: Vec<CachedZoneTopo>,
    airflow_curves: Option<[([Point; 4], Path); 4]>,
}

type WorldBounds = (f32, f32, f32, f32);

#[derive(Default)]
pub struct StageDragState {
    dragging: Option<(String, [f32; 2], [f32; 2])>,
    hover_pos: Option<Point>,
    hovered_zone_id: Option<String>,
    last_hover_redraw_pos: Option<Point>,
    static_cache: canvas::Cache,
    static_key: Cell<u64>,
    board_overlay_cache: canvas::Cache,
    board_overlay_key: Cell<u64>,
    labels_geom_cache: canvas::Cache,
    labels_geom_key: Cell<u64>,
    hover_cache: canvas::Cache,
    hover_key: Cell<u64>,
    labels_cache: RefCell<CachedStageLabels>,
    world_bounds_cache: Cell<Option<(u64, WorldBounds)>>,
    topo_cache: RefCell<CachedStageTopo>,
}

/// Soft plum-lilac hardware tones (Firefly, and Aurora which shares its lilac family).
fn is_firefly_palette(p: DesignPalette) -> bool {
    p.ground == 0x221d30 || p.radius_panel >= 15.0
}

/// Aurora (frosted glass): the board becomes a deep translucent screen with etched light
/// hardware so the aurora backdrop glows faintly through; LEDs stay fully vivid.
fn is_aurora_palette(p: DesignPalette) -> bool {
    p.ground == 0x08070e && !p.is_light
}

/// White light at `alpha` (etched glass hardware lines and haze).
fn glass_light(alpha: f32) -> Color {
    Color::from_rgba(1.0, 1.0, 1.0, alpha)
}

/// Frosted glass pill (labels, tooltips, badges on the glass stage).
fn glass_stage_pill(frame: &mut Frame, origin: Point, size: Size, radius: f32, edge: Color) {
    let rad = iced::border::Radius::from(radius);
    frame.fill(
        &Path::rounded_rectangle(Point::new(origin.x, origin.y + 1.5), size, rad),
        Color::from_rgba(0.0, 0.0, 0.02, 0.24),
    );
    let body = Path::rounded_rectangle(origin, size, rad);
    frame.fill(&body, Color::from_rgba(0.04, 0.035, 0.07, 0.74));
    let sheen = gradient::Linear::new(origin, Point::new(origin.x, origin.y + size.height))
        .add_stop(0.0, glass_light(0.10))
        .add_stop(0.55, glass_light(0.025))
        .add_stop(1.0, glass_light(0.0));
    frame.fill(&body, Fill::from(Gradient::Linear(sheen)));
    frame.stroke(&body, Stroke::default().with_color(edge).with_width(1.0));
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
        (base, mix_color(base, Color::WHITE, 0.28))
    } else if is_firefly_palette(p) && !is_aurora_palette(p) {
        (Color::from_rgb8(242, 169, 196), rgb(p.brass_hi))
    } else {
        (rgb(p.brass), rgb(p.brass_hi))
    }
}

fn rig_style_id(style: RigStyle) -> u8 {
    match style {
        RigStyle::Living => 0,
        RigStyle::Architectural => 1,
        RigStyle::Minimal => 2,
    }
}

fn stage_world_bounds(frames: &[ZoneFrame], arrange_mode: bool) -> (f32, f32, f32, f32) {
    let mut x0 = 0.0_f32;
    let mut y0 = 0.0_f32;
    let mut x1 = CANVAS_W;
    let mut y1 = CANVAS_H;

    for z in frames {
        if !z.enabled && !arrange_mode {
            continue;
        }
        for &p in z.canvas_pos.iter() {
            x0 = x0.min(p[0] - 0.05);
            y0 = y0.min(p[1] - 0.05);
            x1 = x1.max(p[0] + 0.05);
            y1 = y1.max(p[1] + 0.05);
        }
        for &([cx, cy], r) in z.fan_rings.iter() {
            x0 = x0.min(cx - r - 0.04);
            y0 = y0.min(cy - r - 0.04);
            x1 = x1.max(cx + r + 0.04);
            y1 = y1.max(cy + r + 0.04);
        }
        if let ZoneLayout::Matrix {
            rows,
            cols,
            x,
            y,
            angle,
            length,
            ..
        } = &z.layout
        {
            let r_cnt = (*rows).max(1) as f32;
            let c_cnt = (*cols).max(1) as f32;
            let hw = *length * 0.5 + 0.055;
            let hh = (*length * r_cnt / c_cnt) * 0.5 + 0.055;
            let rad = angle.to_radians();
            let (ca, sa) = (rad.cos(), rad.sin());
            for &(lx, ly) in &[(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)] {
                let gx = *x + ca * lx - sa * ly;
                let gy = *y + sa * lx + ca * ly;
                x0 = x0.min(gx);
                y0 = y0.min(gy);
                x1 = x1.max(gx);
                y1 = y1.max(gy);
            }
        }
    }
    (x0, y0, x1, y1)
}

const TARGET_RIG_ASPECT: f32 = 1.62;

fn world_bounds_hash(frames: &[ZoneFrame], arrange_mode: bool) -> u64 {
    let mut h = DefaultHasher::new();
    arrange_mode.hash(&mut h);
    frames.len().hash(&mut h);
    for z in frames {
        z.enabled.hash(&mut h);
        (std::sync::Arc::as_ptr(&z.canvas_pos) as usize).hash(&mut h);
        z.canvas_pos.len().hash(&mut h);
        (std::sync::Arc::as_ptr(&z.fan_rings) as usize).hash(&mut h);
        z.fan_rings.len().hash(&mut h);
        if let Some(first) = z.canvas_pos.first() {
            first[0].to_bits().hash(&mut h);
            first[1].to_bits().hash(&mut h);
        }
        if let Some(last) = z.canvas_pos.last() {
            last[0].to_bits().hash(&mut h);
            last[1].to_bits().hash(&mut h);
        }
        let (lx, ly) = z.layout.center();
        lx.to_bits().hash(&mut h);
        ly.to_bits().hash(&mut h);
        if let ZoneLayout::Matrix {
            rows,
            cols,
            angle,
            length,
            ..
        } = &z.layout
        {
            (*rows, *cols, angle.to_bits(), length.to_bits()).hash(&mut h);
        }
    }
    h.finish()
}

fn viewport_from_bounds(
    bounds: Rectangle,
    has_eyebrow: bool,
    show_labels: bool,
    arrange_mode: bool,
    wb: (f32, f32, f32, f32),
) -> (f32, f32, f32, (f32, f32, f32, f32)) {
    let world_w = (wb.2 - wb.0).max(0.5);
    let world_h = (wb.3 - wb.1).max(0.5);
    let pad_top = if has_eyebrow {
        (bounds.height * 0.075).clamp(20.0, 30.0)
    } else if show_labels || arrange_mode {
        (bounds.height * 0.055).clamp(16.0, 24.0)
    } else {
        (bounds.height * 0.04).clamp(6.0, 14.0)
    };
    let pad_bot = (bounds.height * 0.04).clamp(6.0, 16.0);
    let avail_h = (bounds.height - pad_top - pad_bot)
        .min(bounds.height * 0.92)
        .max(36.0);
    let avail_w = (bounds.width * 0.90)
        .min(bounds.width - 16.0)
        .max(40.0);
    let scale = (avail_w / world_w).min(avail_h / world_h);
    let ox = (bounds.width - world_w * scale) * 0.5 - wb.0 * scale;
    let oy = pad_top + (avail_h - world_h * scale) * 0.5 - wb.1 * scale;
    (scale, ox, oy, wb)
}

#[cfg(test)]
fn viewport(
    bounds: Rectangle,
    has_eyebrow: bool,
    show_labels: bool,
    frames: &[ZoneFrame],
    arrange_mode: bool,
) -> (f32, f32, f32, (f32, f32, f32, f32)) {
    let wb = stage_world_bounds(frames, arrange_mode);
    viewport_from_bounds(bounds, has_eyebrow, show_labels, arrange_mode, wb)
}

fn cached_viewport(
    state: &StageDragState,
    bounds: Rectangle,
    has_eyebrow: bool,
    show_labels: bool,
    frames: &[ZoneFrame],
    arrange_mode: bool,
) -> (f32, f32, f32, (f32, f32, f32, f32), u64) {
    let wb_key = world_bounds_hash(frames, arrange_mode);
    let wb = match state.world_bounds_cache.get() {
        // Keep the grab transform fixed until release. Otherwise an edge drag
        // expands the viewport under the pointer and moves the zone twice.
        Some((k, cached_wb)) if k == wb_key || state.dragging.is_some() => cached_wb,
        _ => {
            let computed = stage_world_bounds(frames, arrange_mode);
            state.world_bounds_cache.set(Some((wb_key, computed)));
            computed
        }
    };
    let (scale, ox, oy, wb) =
        viewport_from_bounds(bounds, has_eyebrow, show_labels, arrange_mode, wb);
    (scale, ox, oy, wb, wb_key)
}

fn ensure_stage_topo<'a>(
    topo_cell: &'a RefCell<CachedStageTopo>,
    wb_key: u64,
    frames: &[ZoneFrame],
    ox: f32,
    oy: f32,
    scale: f32,
    layout: Option<PcLayout>,
) -> std::cell::Ref<'a, CachedStageTopo> {
    let mut h = DefaultHasher::new();
    wb_key.hash(&mut h);
    layout.hash(&mut h);
    ((ox * 4.0).round() as i32).hash(&mut h);
    ((oy * 4.0).round() as i32).hash(&mut h);
    ((scale * 4.0).round() as i32).hash(&mut h);
    for z in frames {
        z.colors.len().hash(&mut h);
        std::mem::discriminant(&z.layout).hash(&mut h);
    }
    let key = h.finish();

    {
        let borrowed = topo_cell.borrow();
        if borrowed.key == Some(key) && borrowed.zones.len() == frames.len() {
            return borrowed;
        }
    }

    let base_led_r = (scale * 0.0155).clamp(2.4, 9.2);
    let mut zones = Vec::with_capacity(frames.len());

    for zone in frames {
        let is_matrix = matches!(zone.layout, ZoneLayout::Matrix { .. });
        let led_r = if let ZoneLayout::Matrix { length, cols, .. } = &zone.layout {
            let pitch = *length * scale / (*cols).max(1) as f32;
            (base_led_r * 0.58).clamp(1.5, 5.2).min((pitch * 0.42).max(0.5))
        } else {
            base_led_r
        };

        let mut screen_pts = Vec::with_capacity(zone.canvas_pos.len());
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        let mut sum_wx = 0.0_f32;
        for pos in zone.canvas_pos.iter() {
            sum_wx += pos[0];
            let pt = Point::new(ox + pos[0] * scale, oy + pos[1] * scale);
            x0 = x0.min(pt.x);
            y0 = y0.min(pt.y);
            x1 = x1.max(pt.x);
            y1 = y1.max(pt.y);
            screen_pts.push(pt);
        }
        let world_center_x = if zone.canvas_pos.is_empty() {
            zone.layout.center().0
        } else {
            sum_wx / zone.canvas_pos.len() as f32
        };

        let mut fan_rings = Vec::with_capacity(zone.fan_rings.len());
        for &([cx, cy], r_norm) in zone.fan_rings.iter() {
            let center = Point::new(ox + cx * scale, oy + cy * scale);
            let r = r_norm * scale;
            x0 = x0.min(center.x - r);
            y0 = y0.min(center.y - r);
            x1 = x1.max(center.x + r);
            y1 = y1.max(center.y + r);

            let mut on_ring: Vec<(f32, usize)> = if r >= 3.0 {
                zone.canvas_pos
                    .iter()
                    .enumerate()
                    .filter_map(|(led_idx, pos)| {
                        let (dx, dy) = (pos[0] - cx, pos[1] - cy);
                        let d = (dx * dx + dy * dy).sqrt();
                        ((d - r_norm).abs() <= r_norm * 0.2).then(|| (dy.atan2(dx), led_idx))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            on_ring.sort_by(|a, b| a.0.total_cmp(&b.0));

            let led_indices: Vec<usize> = on_ring.iter().map(|&(_, idx)| idx).collect();
            let mut segs = Vec::with_capacity(on_ring.len());
            if on_ring.len() >= 2 {
                for i in 0..on_ring.len() {
                    let (a0, led0) = on_ring[i];
                    let (mut a1, led1) = on_ring[(i + 1) % on_ring.len()];
                    if a1 <= a0 {
                        a1 += 2.0 * PI;
                    }
                    let arc_path = Path::new(|b| {
                        b.arc(Arc {
                            center,
                            radius: r,
                            start_angle: iced::Radians(a0),
                            end_angle: iced::Radians(a1),
                        });
                    });
                    let (s0, c0) = a0.sin_cos();
                    let (s1, c1) = a1.sin_cos();
                    segs.push(CachedFanSeg {
                        led0,
                        led1,
                        from: Point::new(center.x + r * c0, center.y + r * s0),
                        to: Point::new(center.x + r * c1, center.y + r * s1),
                        arc_path,
                    });
                }
            }
            let full_circle = Path::circle(center, r.max(1.0));
            fan_rings.push(CachedFanRing {
                center,
                r,
                led_indices,
                full_circle,
                segs,
            });
        }

        let (cx, cy) = zone.layout.center();
        let anchor = Point::new(ox + cx * scale, oy + cy * scale);
        if let ZoneLayout::Matrix { rows, cols, length, angle, .. } = zone.layout {
            let (s, c) = angle.to_radians().sin_cos();
            let hw = length * scale * 0.5;
            let hh = hw * rows as f32 / cols.max(1) as f32;
            let dx = c.abs() * hw + s.abs() * hh;
            let dy = s.abs() * hw + c.abs() * hh;
            x0 = x0.min(anchor.x - dx);
            x1 = x1.max(anchor.x + dx);
            y0 = y0.min(anchor.y - dy);
            y1 = y1.max(anchor.y + dy);
        }
        let screen_aabb = if x0.is_finite() {
            Some((x0, y0, x1, y1))
        } else {
            None
        };

        let mut gaps: Vec<f32> = if screen_pts.len() >= 2 && !is_matrix {
            screen_pts.windows(2).map(|w| w[0].distance(w[1])).collect()
        } else {
            Vec::new()
        };
        let median_pitch = if !gaps.is_empty() {
            gaps.sort_by(f32::total_cmp);
            Some(gaps[gaps.len() / 2])
        } else {
            None
        };
        let dense = !is_matrix && median_pitch.is_some_and(|pitch| pitch < led_r * 3.2);

        let mut strip_chains = Vec::new();
        if matches!(zone.layout, ZoneLayout::Strip { .. }) && screen_pts.len() >= 2 {
            const MAX_STOPS: usize = 8;
            let pitch = median_pitch.unwrap_or(0.5).max(0.5);
            let max_gap2 = (pitch * 2.6) * (pitch * 2.6);
            let joined = |i: usize| {
                let dx = screen_pts[i + 1].x - screen_pts[i].x;
                let dy = screen_pts[i + 1].y - screen_pts[i].y;
                dx * dx + dy * dy <= max_gap2
            };
            let mut a = 0usize;
            while a + 1 < screen_pts.len() {
                if !joined(a) {
                    a += 1;
                    continue;
                }
                let mut b = a + 1;
                while b + 1 < screen_pts.len() && joined(b) {
                    b += 1;
                }
                let chain = &screen_pts[a..=b];
                let n = chain.len();
                let (from, to) = (chain[0], chain[n - 1]);
                let line_path = Path::new(|pb| {
                    pb.move_to(chain[0]);
                    for &p in &chain[1..] {
                        pb.line_to(p);
                    }
                });
                let pick_count = MAX_STOPS.min(n);
                let mut picks = [0usize; 8];
                let mut offsets = [0.0_f32; 8];
                let denom = (pick_count - 1).max(1);
                for j in 0..pick_count {
                    let local_idx = j * (n - 1) / denom;
                    picks[j] = a + local_idx;
                    offsets[j] = project_offset(from, to, chain[local_idx]);
                }

                let mut runs = Vec::new();
                let mut i = 0usize;
                while i + 1 < n {
                    let end = (i + MAX_STOPS - 1).min(n - 1);
                    let run = &chain[i..=end];
                    let (rf, rt) = (run[0], run[run.len() - 1]);
                    let path = Path::new(|pb| {
                        pb.move_to(run[0]);
                        for &p in &run[1..] {
                            pb.line_to(p);
                        }
                    });
                    let mut run_offsets = [0.0_f32; 8];
                    for (ri, &pt) in run.iter().enumerate() {
                        run_offsets[ri] = project_offset(rf, rt, pt);
                    }
                    runs.push(CachedStripRun {
                        start_idx: a + i,
                        end_idx: a + end,
                        from: rf,
                        to: rt,
                        path,
                        offsets: run_offsets,
                        len: run.len(),
                    });
                    i = end;
                }

                strip_chains.push(CachedStripChain {
                    start_idx: a,
                    end_idx: b,
                    from,
                    to,
                    line_path,
                    pick_count,
                    picks,
                    offsets,
                    runs,
                });
                a = b;
            }
        }

        // An arrangement can mix ring and standalone LEDs, or have overlapping
        // rings. Mark coverage once per topology change, never per frame.
        let all_leds_on_rings = if matches!(zone.layout, ZoneLayout::Fans { .. })
            && !fan_rings.is_empty()
            && zone.colors.len() == screen_pts.len()
        {
            let mut covered = vec![false; screen_pts.len()];
            for ring in &fan_rings {
                for segment in &ring.segs {
                    covered[segment.led0] = true;
                }
            }
            !covered.is_empty() && covered.iter().all(|&led| led)
        } else {
            false
        };
        zones.push(CachedZoneTopo {
            all_leds_on_rings,
            screen_pts,
            anchor,
            screen_aabb,
            world_center_x,
            dense,
            is_matrix,
            led_r,
            fan_rings,
            strip_chains,
        });
    }

    let to_pt = |nx: f32, ny: f32| {
        let (x, y) = layout.map_or((nx * CANVAS_W, ny * CANVAS_H), |l| l.project(nx, ny));
        Point::new(ox + x * scale, oy + y * scale)
    };
    let make_curve = |pts: [Point; 4]| {
        let path = Path::new(|b| {
            b.move_to(pts[0]);
            b.bezier_curve_to(pts[1], pts[2], pts[3]);
        });
        (pts, path)
    };
    let airflow_curves = Some([
        make_curve([
            to_pt(0.08, 0.31),
            to_pt(0.32, 0.28),
            to_pt(0.58, 0.22),
            to_pt(0.92, 0.24),
        ]),
        make_curve([
            to_pt(0.08, 0.50),
            to_pt(0.34, 0.47),
            to_pt(0.54, 0.31),
            to_pt(0.64, 0.06),
        ]),
        make_curve([
            to_pt(0.10, 0.69),
            to_pt(0.42, 0.68),
            to_pt(0.72, 0.52),
            to_pt(0.92, 0.30),
        ]),
        make_curve([
            to_pt(0.42, 0.86),
            to_pt(0.46, 0.66),
            to_pt(0.66, 0.48),
            to_pt(0.88, 0.28),
        ]),
    ]);

    {
        let mut borrowed = topo_cell.borrow_mut();
        borrowed.key = Some(key);
        borrowed.zones = zones;
        borrowed.airflow_curves = airflow_curves;
    }
    topo_cell.borrow()
}

fn rig_scale_factor(scale: f32) -> f32 {
    (scale / 260.0).clamp(0.55, 2.40)
}

fn zone_center(zone: &ZoneFrame) -> Option<[f32; 2]> {
    // Missing keys and partially populated fan rings bias the LED centroid.
    // Use the physical pivot so a grab, arrow nudge or Escape never jumps.
    let (x, y) = zone.layout.center();
    (x.is_finite() && y.is_finite()).then_some([x, y])
}

fn zone_bounds(zone: &ZoneFrame) -> Option<(f32, f32, f32, f32)> {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for p in zone.canvas_pos.iter() {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    for &([cx, cy], r) in zone.fan_rings.iter() {
        x0 = x0.min(cx - r);
        y0 = y0.min(cy - r);
        x1 = x1.max(cx + r);
        y1 = y1.max(cy + r);
    }
    if x0.is_finite() {
        Some((x0, y0, x1, y1))
    } else {
        None
    }
}

fn shorten_canvas_zone_label(name: &str, group_subzones: bool) -> String {
    let mut s = name.trim();
    for suffix in [" (case version)", " (Case Version)"] {
        if let Some(stripped) = s.strip_suffix(suffix) {
            s = stripped.trim();
        }
    }
    if group_subzones
        && let Some((prefix, _sub)) = s.split_once(": ")
        && prefix.trim().len() >= 3
    {
        s = prefix.trim();
    } else {
        for suffix in [
            ": Right fan",
            ": Center fan",
            ": Left fan",
            ": Top fan",
            ": Bottom fan",
            ": Front fan",
            ": Rear fan",
            ": Side",
            ": Logo",
            ": Backplate",
        ] {
            if let Some(stripped) = s.strip_suffix(suffix) {
                s = stripped.trim();
            }
        }
    }
    s.to_string()
}

fn arrangement_label(name: &str, number: usize) -> String {
    let name = name.trim();
    // Keep the size in the inspector. On the stage, retain the readable
    // location instead of ellipsizing the middle of labels like "Top radiator".
    let name = name.rsplit_once(" (")
        .filter(|(_, suffix)| suffix.ends_with("mm)") && suffix.starts_with(|c: char| c.is_ascii_digit()))
        .map_or(name, |(label, _)| label.trim());
    if name.chars().count() > 22 {
        let suffix = name.char_indices().rev().nth(7).map_or(0, |(idx, _)| idx);
        format!("{number} · {}…{}", name.chars().take(12).collect::<String>(), &name[suffix..])
    } else {
        format!("{number} · {name}")
    }
}

#[derive(Debug, Clone)]
struct ResolvedZoneLabel {
    tag: String,
    anchor: Point,
    rect: Rectangle,
    zone_indices: Vec<usize>,
    is_selected: bool,
    is_hovered: bool,
    has_override: bool,
    any_enabled: bool,
}

#[allow(clippy::too_many_arguments)]
fn stage_labels_hash(
    frames: &[ZoneFrame],
    zone_overrides: &BTreeMap<String, ZoneOverride>,
    selected_zone: Option<&str>,
    hovered_zone_id: Option<&str>,
    show_labels: bool,
    arrange_mode: bool,
    ox: f32,
    oy: f32,
    scale: f32,
    bounds: Rectangle,
    has_eyebrow: bool,
) -> u64 {
    let mut h = DefaultHasher::new();
    ((bounds.width * 2.0).round() as i32).hash(&mut h);
    ((bounds.height * 2.0).round() as i32).hash(&mut h);
    ((ox * 4.0).round() as i32).hash(&mut h);
    ((oy * 4.0).round() as i32).hash(&mut h);
    ((scale * 4.0).round() as i32).hash(&mut h);
    show_labels.hash(&mut h);
    arrange_mode.hash(&mut h);
    has_eyebrow.hash(&mut h);
    selected_zone.hash(&mut h);
    hovered_zone_id.hash(&mut h);
    frames.len().hash(&mut h);
    for z in frames {
        z.zone_id.hash(&mut h);
        z.zone_name.hash(&mut h);
        z.enabled.hash(&mut h);
        zone_overrides.contains_key(&z.zone_id).hash(&mut h);
        z.canvas_pos.len().hash(&mut h);
        if let Some(first) = z.canvas_pos.first() {
            ((first[0] * 1000.0).round() as i32).hash(&mut h);
            ((first[1] * 1000.0).round() as i32).hash(&mut h);
        }
        if let Some(last) = z.canvas_pos.last() {
            ((last[0] * 1000.0).round() as i32).hash(&mut h);
            ((last[1] * 1000.0).round() as i32).hash(&mut h);
        }
        let (lx, ly) = z.layout.center();
        ((lx * 1000.0).round() as i32).hash(&mut h);
        ((ly * 1000.0).round() as i32).hash(&mut h);
    }
    h.finish()
}

fn label_live_swatch_color(lbl: &ResolvedZoneLabel, frames: &[ZoneFrame], lights_on: bool) -> Color {
    if !lights_on {
        return Color::from_rgb8(146, 138, 164);
    }
    let (mut r, mut g, mut b, mut count) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
    for &idx in &lbl.zone_indices {
        if let Some(zone) = frames.get(idx)
            && zone.enabled
        {
            let c = zone_average_color(zone);
            r += c.r;
            g += c.g;
            b += c.b;
            count += 1.0;
        }
    }
    if count > 0.0 {
        Color::from_rgb(
            (r / count).clamp(0.0, 1.0),
            (g / count).clamp(0.0, 1.0),
            (b / count).clamp(0.0, 1.0),
        )
    } else {
        Color::from_rgb8(146, 138, 164)
    }
}

/// Groups duplicate device sub-zones (e.g. 4 `RTX 5080 Gaming OC: ...` strips -> 1 clean pill)
/// and runs a vertical + horizontal collision-avoidance solver enforcing >= 22px vertical pitch
/// so NO TWO LABELS EVER OVERLAP on any viewport!
#[allow(clippy::too_many_arguments)]
fn resolve_stage_labels(
    frames: &[ZoneFrame],
    zone_overrides: &BTreeMap<String, ZoneOverride>,
    selected_zone: Option<&str>,
    hovered_zone_id: Option<&str>,
    show_labels: bool,
    arrange_mode: bool,
    ox: f32,
    oy: f32,
    scale: f32,
    bounds: Rectangle,
    has_eyebrow: bool,
) -> Vec<ResolvedZoneLabel> {
    struct RawGroup {
        base_name: String,
        sum_x: f32,
        sum_y: f32,
        weight: f32,
        bx0: f32,
        by0: f32,
        bx1: f32,
        by1: f32,
        zone_indices: Vec<usize>,
        is_selected: bool,
        is_hovered: bool,
        has_override: bool,
        any_enabled: bool,
    }

    let mut groups: Vec<RawGroup> = Vec::new();
    // On dense rigs the numbered picker remains complete. Give the preview
    // to the selected device rather than covering its handles in callouts.
    let capacity = ((bounds.width * bounds.height / 26_000.0) as usize).clamp(2, 9);
    let focus_only = arrange_mode && frames.len() > capacity;

    for (frame_idx, zone) in frames.iter().enumerate() {
        if !zone.enabled && !arrange_mode {
            continue;
        }
        let is_sel = selected_zone == Some(zone.zone_id.as_str());
        if !(show_labels || arrange_mode || is_sel) || (focus_only && !is_sel) {
            continue;
        }
        let Some(center) = zone_center(zone) else {
            continue;
        };
        let is_hov = hovered_zone_id == Some(zone.zone_id.as_str());
        let has_ov = zone_overrides.contains_key(&zone.zone_id);
        let base_name = if arrange_mode {
            arrangement_label(&zone.zone_name, frame_idx + 1)
        } else {
            shorten_canvas_zone_label(&zone.zone_name, true)
        };
        let (zb_x0, zb_y0, zb_x1, zb_y1) = zone_bounds(zone).unwrap_or((
            center[0] - 0.035,
            center[1] - 0.035,
            center[0] + 0.035,
            center[1] + 0.035,
        ));
        let w = (zone.canvas_pos.len().max(1) as f32).sqrt();

        let existing = if !arrange_mode {
            groups.iter_mut().find(|g| g.base_name == base_name)
        } else {
            None
        };

        if let Some(g) = existing {
            g.sum_x += center[0] * w;
            g.sum_y += center[1] * w;
            g.weight += w;
            g.bx0 = g.bx0.min(zb_x0);
            g.by0 = g.by0.min(zb_y0);
            g.bx1 = g.bx1.max(zb_x1);
            g.by1 = g.by1.max(zb_y1);
            g.zone_indices.push(frame_idx);
            g.is_selected |= is_sel;
            g.is_hovered |= is_hov;
            g.has_override |= has_ov;
            g.any_enabled |= zone.enabled;
        } else {
            groups.push(RawGroup {
                base_name,
                sum_x: center[0] * w,
                sum_y: center[1] * w,
                weight: w,
                bx0: zb_x0,
                by0: zb_y0,
                bx1: zb_x1,
                by1: zb_y1,
                zone_indices: vec![frame_idx],
                is_selected: is_sel,
                is_hovered: is_hov,
                has_override: has_ov,
                any_enabled: zone.enabled,
            });
        }
    }

    if groups.is_empty() {
        return Vec::new();
    }

    let top_min_y = if has_eyebrow { 24.0 } else { 6.0 };
    let pill_h = 18.0_f32;
    let bot_max_y = (bounds.height - pill_h - 5.0).max(top_min_y);
    let mid_world_x = CANVAS_W * 0.56;

    struct WorkPill {
        tag: String,
        anchor: Point,
        pref_x: f32,
        pref_y: f32,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        zone_indices: Vec<usize>,
        is_selected: bool,
        is_hovered: bool,
        has_override: bool,
        any_enabled: bool,
        spine_rank: usize,
    }

    // Count how many zones cluster along the central motherboard/GPU spine so we can stagger X gently
    let mut spine_counter = 0usize;
    let mut pills: Vec<WorkPill> = groups
        .into_iter()
        .map(|g| {
            let cx_world = g.sum_x / g.weight.max(0.001);
            let cy_world = g.sum_y / g.weight.max(0.001);
            let anchor = Point::new(ox + cx_world * scale, oy + cy_world * scale);
            let z_top_px = oy + g.by0 * scale;
            let z_bot_px = oy + g.by1 * scale;

            let tag = if g.has_override {
                format!("{} *", g.base_name)
            } else if !g.any_enabled {
                format!("{} (off)", g.base_name)
            } else {
                g.base_name
            };

            let pw = (tag.chars().count() as f32 * 5.95 + 22.0)
                .clamp(50.0, (bounds.width - 16.0).clamp(50.0, 192.0));
            let max_x = (bounds.width - pw - 6.0).max(6.0);

            let on_center_spine = (cx_world - mid_world_x).abs() < 0.26
                && cy_world > 0.18
                && cy_world < 0.78;
            let rank = if on_center_spine {
                let r = spine_counter;
                spine_counter += 1;
                r
            } else {
                0
            };

            // Fan central spine callouts gently outward when horizontal canvas room permits
            let horiz_bias = if on_center_spine && bounds.width >= 540.0 {
                let spread = (bounds.width * 0.085).clamp(32.0, 96.0);
                if rank.is_multiple_of(2) { -spread } else { spread }
            } else if cx_world < 0.32 {
                -10.0
            } else if cx_world > 1.25 {
                10.0
            } else {
                0.0
            };

            let pref_x = (anchor.x - pw * 0.5 + horiz_bias).clamp(6.0, max_x);
            let pref_y = if arrange_mode {
                // Leave the central grab handle and LED run uncovered.
                let above = z_top_px - pill_h - 6.0;
                let below = z_bot_px + 6.0;
                if above >= top_min_y || below > bot_max_y {
                    above.clamp(top_min_y, bot_max_y)
                } else {
                    below.clamp(top_min_y, bot_max_y)
                }
            } else if cy_world <= 0.19 {
                (z_top_px - pill_h - 4.0).clamp(top_min_y, bot_max_y)
            } else if cy_world >= 0.80 {
                (z_bot_px + 5.0).clamp(top_min_y, bot_max_y)
            } else {
                (anchor.y - pill_h * 0.5).clamp(top_min_y, bot_max_y)
            };

            WorkPill {
                tag,
                anchor,
                pref_x,
                pref_y,
                x: pref_x,
                y: pref_y,
                w: pw,
                h: pill_h,
                zone_indices: g.zone_indices,
                is_selected: g.is_selected,
                is_hovered: g.is_hovered,
                has_override: g.has_override,
                any_enabled: g.any_enabled,
                spine_rank: rank,
            }
        })
        .collect();

    // Sort top-to-bottom by anchor Y for deterministic vertical ordering
    pills.sort_by(|a, b| {
        a.anchor
            .y
            .partial_cmp(&b.anchor.y)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| {
                a.anchor
                    .x
                    .partial_cmp(&b.anchor.x)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
    });

    const MIN_PITCH_Y: f32 = 22.0; // >= 22px center-to-center vertical separation!
    const MIN_GAP_X: f32 = 8.0;
    let n = pills.len();

    for iter in 0..42 {
        // Gentle anchor spring only in early passes; final 14 passes are pure hard separation
        if iter < 28 {
            let k = 0.06 * (1.0 - iter as f32 / 28.0);
            for p in &mut pills {
                let max_x = (bounds.width - p.w - 6.0).max(6.0);
                p.x = (p.x + (p.pref_x - p.x) * k).clamp(6.0, max_x);
                p.y = (p.y + (p.pref_y - p.y) * k).clamp(top_min_y, bot_max_y);
            }
        }

        let mut any_overlap = false;
        for i in 0..n {
            for j in (i + 1)..n {
                let cx_i = pills[i].x + pills[i].w * 0.5;
                let cy_i = pills[i].y + pills[i].h * 0.5;
                let cx_j = pills[j].x + pills[j].w * 0.5;
                let cy_j = pills[j].y + pills[j].h * 0.5;

                let req_dx = (pills[i].w + pills[j].w) * 0.5 + MIN_GAP_X;
                let dx = cx_j - cx_i;
                let dy = cy_j - cy_i;

                if dx.abs() < req_dx && dy.abs() < MIN_PITCH_Y {
                    any_overlap = true;
                    let overlap_y = MIN_PITCH_Y - dy.abs();
                    let dir_y = if dy.abs() > 0.25 {
                        dy.signum()
                    } else if pills[i].anchor.y <= pills[j].anchor.y {
                        1.0
                    } else {
                        -1.0
                    };

                    let (wi, wj) = match (pills[i].is_selected, pills[j].is_selected) {
                        (true, false) => (0.20, 0.80),
                        (false, true) => (0.80, 0.20),
                        _ => (0.50, 0.50),
                    };

                    let push_y = overlap_y + 0.35;
                    pills[i].y = (pills[i].y - dir_y * push_y * wi).clamp(top_min_y, bot_max_y);
                    pills[j].y = (pills[j].y + dir_y * push_y * wj).clamp(top_min_y, bot_max_y);

                    // If vertical clamping hit ceiling/floor and pair STILL overlaps vertically, separate horizontally!
                    let new_dy = (pills[j].y - pills[i].y).abs();
                    if new_dy < MIN_PITCH_Y - 0.25 {
                        let overlap_x = req_dx - dx.abs();
                        let dir_x = if dx.abs() > 1.0 {
                            dx.signum()
                        } else if (i + pills[i].spine_rank).is_multiple_of(2) {
                            1.0
                        } else {
                            -1.0
                        };
                        let max_xi = (bounds.width - pills[i].w - 6.0).max(6.0);
                        let max_xj = (bounds.width - pills[j].w - 6.0).max(6.0);
                        let push_x = overlap_x + 1.5;
                        pills[i].x = (pills[i].x - dir_x * push_x * wi).clamp(6.0, max_xi);
                        pills[j].x = (pills[j].x + dir_x * push_x * wj).clamp(6.0, max_xj);
                    }
                }
            }
        }
        if !any_overlap && iter >= 28 {
            break;
        }
    }

    pills
        .into_iter()
        .map(|p| ResolvedZoneLabel {
            tag: p.tag,
            anchor: p.anchor,
            rect: Rectangle::new(Point::new(p.x, p.y), Size::new(p.w, p.h)),
            zone_indices: p.zone_indices,
            is_selected: p.is_selected,
            is_hovered: p.is_hovered,
            has_override: p.has_override,
            any_enabled: p.any_enabled,
        })
        .collect()
}

fn zone_average_color(zone: &ZoneFrame) -> Color {
    if zone.colors.is_empty() {
        return Color::from_rgb8(165, 222, 206);
    }
    let (mut r, mut g, mut b) = (0u64, 0u64, 0u64);
    for c in &zone.colors {
        r += c[0] as u64;
        g += c[1] as u64;
        b += c[2] as u64;
    }
    let n = zone.colors.len() as u64;
    Color::from_rgb8((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

fn hit_test_zone_cached<'a>(
    frames: &'a [ZoneFrame],
    topo: &[CachedZoneTopo],
    arrange_mode: bool,
    scale: f32,
    pos: Point,
) -> Option<&'a ZoneFrame> {
    let s_fac = rig_scale_factor(scale);
    let led_hit_r = (18.0 * s_fac).clamp(14.0, 28.0);
    let led_hit_r2 = led_hit_r * led_hit_r;
    let ring_pad = 4.0 * s_fac;
    let mat_pad = 8.0 * s_fac;
    let aabb_pad = led_hit_r.max(mat_pad) + ring_pad;
    let mut best: Option<(&'a ZoneFrame, f32)> = None;

    for (z, tz) in frames.iter().zip(topo.iter()) {
        if !z.enabled && !arrange_mode {
            continue;
        }
        if arrange_mode && pos.distance(tz.anchor) <= 7.0 {
            let score = pos.distance(tz.anchor) - 7.0;
            if best.is_none_or(|(_, bd)| score < bd) {
                best = Some((z, score));
            }
        }
        // Fast screen-space AABB early reject skips >90% of LEDs on mouse move.
        if let Some((ax0, ay0, ax1, ay1)) = tz.screen_aabb
            && (pos.x < ax0 - aabb_pad
                || pos.x > ax1 + aabb_pad
                || pos.y < ay0 - aabb_pad
                || pos.y > ay1 + aabb_pad)
        {
            continue;
        }
        // Check LED proximity using squared distances (at most one sqrt per zone).
        let mut min_d2 = led_hit_r2 + 1.0;
        for &pt in &tz.screen_pts {
            let dx = pt.x - pos.x;
            let dy = pt.y - pos.y;
            let d2 = dx * dx + dy * dy;
            if d2 <= led_hit_r2 && d2 < min_d2 {
                min_d2 = d2;
            }
        }
        if min_d2 <= led_hit_r2 {
            let d = min_d2.sqrt();
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((z, d));
            }
        }
        // Also check inside fan ring discs
        for ring in &tz.fan_rings {
            let r = ring.r.max(7.0);
            let lim = r + ring_pad;
            let dx = ring.center.x - pos.x;
            let dy = ring.center.y - pos.y;
            let d2 = dx * dx + dy * dy;
            if d2 <= lim * lim {
                let score = (d2.sqrt() * 0.5).min(led_hit_r * 0.9);
                if best.is_none_or(|(_, bd)| score < bd) {
                    best = Some((z, score));
                }
            }
        }
        // A sparse rotated keyboard is pickable between keys, but leave the
        // empty corners of its screen-space bounding box available to neighbours.
        if let ZoneLayout::Matrix { rows, cols, length, angle, .. } = z.layout
        {
            let (s, c) = angle.to_radians().sin_cos();
            let (dx, dy) = (pos.x - tz.anchor.x, pos.y - tz.anchor.y);
            let hw = length * scale * 0.5;
            let hh = hw * rows as f32 / cols.max(1) as f32;
            if (dx * c + dy * s).abs() <= hw + mat_pad
                && (dy * c - dx * s).abs() <= hh + mat_pad
                && best.is_none_or(|(_, bd)| bd > 12.0)
            {
                best = Some((z, 12.0));
            }
        }
    }
    best.map(|(z, _)| z)
}

/// Soft radial glow. Iced canvases only have linear gradients, so the glow is built from nested
/// discs whose alphas are solved so the composited result follows a smooth bell-shaped falloff
/// (`peak_alpha` at the centre, zero at `max_r`) instead of showing stepped rings. `steps` is a
/// floor: big glows get more bands so no edge is ever visible.
fn fill_radial_bloom(
    frame: &mut Frame,
    center: Point,
    max_r: f32,
    color: Color,
    peak_alpha: f32,
    steps: usize,
) {
    fill_bloom_bands(frame, center, max_r, color, peak_alpha, steps.clamp(3, 10));
}

/// Same glow with roughly one band per 5 px, for large glows in cached layers where the extra
/// bands cost nothing per frame and keep wide washes free of visible steps.
fn fill_radial_bloom_fine(
    frame: &mut Frame,
    center: Point,
    max_r: f32,
    color: Color,
    peak_alpha: f32,
    steps: usize,
) {
    fill_bloom_bands(frame, center, max_r, color, peak_alpha, bloom_bands(max_r, steps));
}

fn fill_bloom_bands(
    frame: &mut Frame,
    center: Point,
    max_r: f32,
    color: Color,
    peak_alpha: f32,
    n: usize,
) {
    if max_r <= 0.5 || peak_alpha <= 0.002 || n == 0 {
        return;
    }
    let peak = peak_alpha.clamp(0.0, 0.95);
    // Transmission left after compositing every band from `j` outwards: T_j = 1 - A(mid_j).
    // Each band's own alpha is then 1 - T_j / T_(j+1), with T_(n+1) = 1.
    let mut outer_t = 1.0_f32;
    for j in (0..n).rev() {
        let mid = (j as f32 + 0.5) / n as f32;
        let t_here = 1.0 - peak * bloom_profile(mid);
        let a = (1.0 - t_here / outer_t.max(1e-4)).clamp(0.0, 1.0);
        outer_t = t_here;
        if a <= 0.0005 {
            continue;
        }
        frame.fill(
            &Path::circle(center, max_r * (j as f32 + 1.0) / n as f32),
            Color { a, ..color },
        );
    }
}

/// Band count for a glow of radius `r` px: about one band per 5 px, within sane limits.
fn bloom_bands(r: f32, floor: usize) -> usize {
    ((r / 5.0).ceil() as usize).clamp(floor.max(4), 22)
}

/// Bell-shaped glow falloff on 0..1 (1 at the centre, 0 at the rim, flat derivative at both ends).
fn bloom_profile(x: f32) -> f32 {
    let q = (1.0 - x * x).clamp(0.0, 1.0);
    q * q * q
}

/// Perceived "how lit" an LED is: its brightest channel, with a gentle lift for dim colours.
/// Backed by a 256-entry LUT to avoid calling `powf(0.8)` hundreds of times per frame.
#[inline]
fn led_glow_level(rgb: [u8; 3]) -> f32 {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let table = LUT.get_or_init(|| {
        let mut t = [0.0_f32; 256];
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = (i as f32 / 255.0).powf(0.8);
        }
        t
    });
    table[rgb[0].max(rgb[1]).max(rgb[2]) as usize]
}

fn led_color(rgb: [u8; 3], alpha: f32) -> Color {
    Color::from_rgba8(rgb[0], rgb[1], rgb[2], alpha.clamp(0.0, 1.0))
}

/// Tube layers as (width × LED radius, alpha × brightness, hot filament): halo, body, filament.
fn light_layers(bloom: bool) -> [(f32, f32, bool); 3] {
    if bloom {
        [(4.6, 0.13, false), (2.2, 0.55, false), (0.95, 1.0, true)]
    } else {
        [(4.0, 0.11, false), (2.1, 0.27, false), (0.95, 0.90, true)]
    }
}

/// Hot filament: a touch of white in bright sections, like a diffused LED strip.
fn hot_filament(c: [u8; 3], k: f32) -> [u8; 3] {
    let w = 0.43 * k * k;
    [
        (c[0] as f32 + (255.0 - c[0] as f32) * w) as u8,
        (c[1] as f32 + (255.0 - c[1] as f32) * w) as u8,
        (c[2] as f32 + (255.0 - c[2] as f32) * w) as u8,
    ]
}

/// One glowing tube section between two LEDs: a stroke whose colour (and brightness) blends
/// from one LED to the next, drawn in three widths for halo, body and hot filament.
#[allow(clippy::too_many_arguments)]
fn stroke_light_section(
    frame: &mut Frame,
    path: &Path,
    from: Point,
    to: Point,
    c0: [u8; 3],
    c1: [u8; 3],
    led_r: f32,
    bloom: bool,
) {
    let (k0, k1) = (led_glow_level(c0), led_glow_level(c1));
    if k0 < 0.02 && k1 < 0.02 {
        return;
    }
    for (w_mul, a_mul, filament) in light_layers(bloom) {
        let (a, b) = if filament {
            (hot_filament(c0, k0), hot_filament(c1, k1))
        } else {
            (c0, c1)
        };
        let grad = gradient::Linear::new(from, to)
            .add_stop(0.0, led_color(a, a_mul * k0))
            .add_stop(1.0, led_color(b, a_mul * k1));
        frame.stroke(
            path,
            Stroke {
                style: canvas::Style::Gradient(Gradient::Linear(grad)),
                width: (led_r * w_mul).max(1.0),
                line_cap: LineCap::Butt,
                line_join: LineJoin::Round,
                ..Stroke::default()
            },
        );
    }
}

/// Diffused-light rendering for a fan zone using precomputed ring topology & arc paths.
/// Uniform-color rings fast-path to 3 solid full-circle strokes instead of N×3 gradient arcs.
fn draw_fan_ring_light_cached(
    frame: &mut Frame,
    rings: &[CachedFanRing],
    colors: &[[u8; 3]],
    led_r: f32,
    bloom: bool,
) {
    for ring in rings {
        if ring.r < 3.0 || ring.led_indices.len() < 2 {
            continue;
        }
        let first = colors.get(ring.led_indices[0]).copied().unwrap_or([0, 0, 0]);
        let mut uniform = true;
        let (mut sr, mut sg, mut sb) = (0u32, 0u32, 0u32);
        for &idx in &ring.led_indices {
            let c = colors.get(idx).copied().unwrap_or([0, 0, 0]);
            if c != first {
                uniform = false;
            }
            sr += c[0] as u32;
            sg += c[1] as u32;
            sb += c[2] as u32;
        }
        let n = ring.led_indices.len() as u32;
        let avg = [(sr / n) as u8, (sg / n) as u8, (sb / n) as u8];
        let k = led_glow_level(avg);
        if k > 0.03 {
            fill_radial_bloom(
                frame,
                ring.center,
                ring.r * if bloom { 1.6 } else { 1.45 },
                led_color(avg, 1.0),
                if bloom { 0.18 } else { 0.22 } * k,
                6,
            );
        }

        if uniform {
            if k >= 0.02 {
                for (w_mul, a_mul, filament) in light_layers(bloom) {
                    let shown = if filament {
                        hot_filament(first, k)
                    } else {
                        first
                    };
                    frame.stroke(
                        &ring.full_circle,
                        Stroke {
                            style: canvas::Style::Solid(led_color(shown, a_mul * k)),
                            width: (led_r * w_mul).max(1.0),
                            line_cap: LineCap::Butt,
                            line_join: LineJoin::Round,
                            ..Stroke::default()
                        },
                    );
                }
            }
            continue;
        }

        for seg in &ring.segs {
            let c0 = colors.get(seg.led0).copied().unwrap_or([0, 0, 0]);
            let c1 = colors.get(seg.led1).copied().unwrap_or([0, 0, 0]);
            stroke_light_section(frame, &seg.arc_path, seg.from, seg.to, c0, c1, led_r, bloom);
        }
    }
}

/// Diffused-light rendering for a strip zone using precomputed chain paths & offsets.
/// Zero heap allocations per frame, with a 3-stroke solid fast path for uniform chains.
fn draw_strip_light_cached(
    frame: &mut Frame,
    chains: &[CachedStripChain],
    colors: &[[u8; 3]],
    led_r: f32,
    bloom: bool,
) {
    let layers = light_layers(bloom);
    let mut sampled = [[0u8; 3]; 8];

    for chain in chains {
        if chain.end_idx >= colors.len() {
            continue;
        }
        let chain_colors = &colors[chain.start_idx..=chain.end_idx];
        let first = chain_colors[0];
        let mut uniform = true;
        let mut any_lit = false;
        for &c in chain_colors {
            if c != first {
                uniform = false;
            }
            if led_glow_level(c) >= 0.02 {
                any_lit = true;
            }
        }
        if !any_lit {
            continue;
        }

        if uniform {
            let k = led_glow_level(first);
            for (w_mul, a_mul, filament) in layers {
                let shown = if filament {
                    hot_filament(first, k)
                } else {
                    first
                };
                frame.stroke(
                    &chain.line_path,
                    Stroke {
                        style: canvas::Style::Solid(led_color(shown, a_mul * k)),
                        width: (led_r * w_mul).max(1.0),
                        line_cap: if filament {
                            LineCap::Butt
                        } else {
                            LineCap::Round
                        },
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }
            continue;
        }

        for j in 0..chain.pick_count {
            sampled[j] = colors[chain.picks[j]];
        }
        for (w_mul, a_mul, _) in layers.into_iter().filter(|l| !l.2) {
            stroke_gradient(
                frame,
                &chain.line_path,
                chain.from,
                chain.to,
                &chain.offsets[..chain.pick_count],
                &sampled[..chain.pick_count],
                a_mul,
                false,
                led_r * w_mul,
                LineCap::Round,
            );
        }

        let (fil_w_mul, fil_a_mul, _) = layers[2];
        for run in &chain.runs {
            let run_colors = &colors[run.start_idx..=run.end_idx];
            if run_colors.iter().any(|&c| led_glow_level(c) >= 0.02) {
                stroke_gradient(
                    frame,
                    &run.path,
                    run.from,
                    run.to,
                    &run.offsets[..run.len],
                    run_colors,
                    fil_a_mul,
                    true,
                    led_r * fil_w_mul,
                    LineCap::Butt,
                );
            }
        }
    }
}

fn project_offset(from: Point, to: Point, p: Point) -> f32 {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let len2 = (dx * dx + dy * dy).max(1e-3);
    (((p.x - from.x) * dx + (p.y - from.y) * dy) / len2).clamp(0.0, 1.0)
}

/// Strokes `path` with a linear gradient carrying one stop per colour (at most eight).
#[allow(clippy::too_many_arguments)]
fn stroke_gradient(
    frame: &mut Frame,
    path: &Path,
    from: Point,
    to: Point,
    offsets: &[f32],
    colors: &[[u8; 3]],
    alpha: f32,
    filament: bool,
    width: f32,
    cap: LineCap,
) {
    let mut grad = gradient::Linear::new(from, to);
    for (&off, &c) in offsets.iter().zip(colors) {
        let k = led_glow_level(c);
        let shown = if filament { hot_filament(c, k) } else { c };
        grad = grad.add_stop(off, led_color(shown, alpha * k));
    }
    frame.stroke(
        path,
        Stroke {
            style: canvas::Style::Gradient(Gradient::Linear(grad)),
            width: width.max(1.0),
            line_cap: cap,
            line_join: LineJoin::Round,
            ..Stroke::default()
        },
    );
}


fn cubic_point(p0: Point, p1: Point, p2: Point, p3: Point, t: f32) -> Point {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    Point::new(
        uuu * p0.x + 3.0 * uu * t * p1.x + 3.0 * u * tt * p2.x + ttt * p3.x,
        uuu * p0.y + 3.0 * uu * t * p1.y + 3.0 * u * tt * p2.y + ttt * p3.y,
    )
}

fn draw_pcb_trace_static(frame: &mut Frame, pts: &[Point], trace_col: Color, s_fac: f32) {
    if pts.len() < 2 {
        return;
    }
    let trace_path = Path::new(|b| {
        b.move_to(pts[0]);
        for &pt in &pts[1..] {
            b.line_to(pt);
        }
    });
    frame.stroke(
        &trace_path,
        Stroke::default()
            .with_color(trace_col)
            .with_width((1.0 * s_fac).clamp(0.8, 1.9))
            .with_line_join(LineJoin::Bevel),
    );
    let pad_r = (1.6 * s_fac).clamp(1.2, 3.0);
    for &end_pt in &[pts[0], pts[pts.len() - 1]] {
        frame.fill(&Path::circle(end_pt, pad_r), trace_col);
    }
}

fn draw_pcb_trace_pulse(
    frame: &mut Frame,
    pts: &[Point],
    pulse_col: Color,
    phase: f32,
    s_fac: f32,
) {
    let seg_count = pts.len().saturating_sub(1);
    if seg_count == 0 || seg_count > 8 {
        return;
    }
    let mut seg_lens = [0.0_f32; 8];
    let mut total = 0.0f32;
    for (i, w) in pts.windows(2).enumerate() {
        let d = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
        seg_lens[i] = d;
        total += d;
    }
    if total < 4.0 {
        return;
    }
    let u = phase.fract();
    let sample_at = |dist_frac: f32| -> Point {
        let mut rem = dist_frac.clamp(0.0, 1.0) * total;
        for (i, &len) in seg_lens[..seg_count].iter().enumerate() {
            if rem <= len || i + 1 == seg_count {
                let f = if len > 0.001 {
                    (rem / len).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                return Point::new(
                    pts[i].x + (pts[i + 1].x - pts[i].x) * f,
                    pts[i].y + (pts[i + 1].y - pts[i].y) * f,
                );
            }
            rem -= len;
        }
        pts[pts.len() - 1]
    };

    let fade = (u * PI).sin().max(0.0).powf(0.8);
    let head = sample_at(u);
    let tail = sample_at((u - 0.14).max(0.0));
    frame.stroke(
        &Path::line(tail, head),
        Stroke::default()
            .with_color(Color {
                a: 0.40 * fade,
                ..pulse_col
            })
            .with_width((1.7 * s_fac).clamp(1.2, 3.2))
            .with_line_cap(LineCap::Round),
    );
    frame.fill(
        &Path::circle(head, (2.3 * s_fac).clamp(1.6, 4.2)),
        Color {
            a: 0.62 * fade,
            ..pulse_col
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_airflow_ribbon_cached(
    frame: &mut Frame,
    pts: &[Point; 4],
    base_curve: &Path,
    tint: Color,
    anim_t: f32,
    speed: f32,
    seed: f32,
    architectural: bool,
    s_fac: f32,
) {
    let [p0, p1, p2, p3] = *pts;
    if architectural {
        frame.stroke(
            base_curve,
            Stroke {
                style: canvas::Style::Solid(Color { a: 0.24, ..tint }),
                width: (1.0 * s_fac).clamp(0.8, 1.9),
                line_cap: LineCap::Round,
                line_dash: LineDash {
                    segments: &[4.0, 5.0],
                    offset: 0,
                },
                ..Stroke::default()
            },
        );
    } else {
        frame.stroke(
            base_curve,
            Stroke::default()
                .with_color(Color { a: 0.11, ..tint })
                .with_width((4.4 * s_fac).clamp(2.8, 8.8))
                .with_line_cap(LineCap::Round),
        );
        frame.stroke(
            base_curve,
            Stroke::default()
                .with_color(Color { a: 0.27, ..tint })
                .with_width((1.25 * s_fac).clamp(0.9, 2.5))
                .with_line_cap(LineCap::Round),
        );
    }

    // Traveling luminous energy pulses: evaluate (segs + 1) points once on the stack and
    // stroke as ONE gradient polyline per pulse (12 strokes instead of 84 Path::lines/frame).
    let pulse_count = if architectural { 2 } else { 3 };
    let span = if architectural { 0.14 } else { 0.21 };
    let segs: usize = if architectural { 5 } else { 7 };
    let width = if architectural {
        (1.3 * s_fac).clamp(0.9, 2.4)
    } else {
        (2.45 * s_fac).clamp(1.3, 4.8)
    };
    let mut sample_pts = [Point::ORIGIN; 8];

    for k in 0..pulse_count {
        let u = (anim_t * speed + seed + k as f32 / pulse_count as f32).fract();
        let envelope = (u * PI).sin();
        if envelope < 0.05 {
            continue;
        }
        let t_start = (u - span).clamp(0.0, 1.0);
        if u > t_start + 0.002 {
            let dt = (u - t_start) / segs as f32;
            for (s, slot) in sample_pts[..=segs].iter_mut().enumerate() {
                *slot = cubic_point(p0, p1, p2, p3, t_start + dt * s as f32);
            }
            let pulse_path = Path::new(|b| {
                b.move_to(sample_pts[0]);
                for &pt in &sample_pts[1..=segs] {
                    b.line_to(pt);
                }
            });
            let peak_a = (0.48 * envelope).clamp(0.0, 0.54);
            let grad = gradient::Linear::new(sample_pts[0], sample_pts[segs])
                .add_stop(0.0, Color { a: 0.0, ..tint })
                .add_stop(0.60, Color { a: peak_a * 0.36, ..tint })
                .add_stop(1.0, Color { a: peak_a, ..tint });
            frame.stroke(
                &pulse_path,
                Stroke {
                    style: canvas::Style::Gradient(Gradient::Linear(grad)),
                    width,
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                },
            );
        }
        let head = if u > t_start + 0.002 {
            sample_pts[segs]
        } else {
            cubic_point(p0, p1, p2, p3, u)
        };
        if !architectural {
            fill_radial_bloom(
                frame,
                head,
                (7.0 * s_fac).clamp(4.4, 14.0),
                tint,
                0.36 * envelope,
                3,
            );
        }
        frame.fill(
            &Path::circle(
                head,
                if architectural {
                    (1.9 * s_fac).clamp(1.3, 3.4)
                } else {
                    (2.3 * s_fac).clamp(1.5, 4.2)
                },
            ),
            Color {
                a: 0.78 * envelope,
                ..mix_color(tint, Color::WHITE, 0.55)
            },
        );
    }
}

// Swept impeller with a curved tip and a broad trailing edge. Only the
// rotation changes between frames, so keep its control points in unit space.
fn stage_fan_unit_blades() -> &'static [[(f32, f32); 7]; 7] {
    static BLADES: std::sync::OnceLock<[[(f32, f32); 7]; 7]> = std::sync::OnceLock::new();
    BLADES.get_or_init(|| {
        std::array::from_fn(|i| {
            let at = |angle: f32, radius: f32| {
                let (s, c) = (angle + i as f32 * (2.0 * PI / 7.0)).sin_cos();
                (c * radius, s * radius)
            };
            [
                at(0.0, 0.26),
                at(-0.15, 0.64),
                at(0.28, 0.86),
                at(0.55, 0.91),
                at(0.85, 0.86),
                at(0.38, 0.58),
                at(0.61, 0.26),
            ]
        })
    })
}

/// Batched 7-blade fan renderer driven by precomputed `(sin_theta, cos_theta)` —
/// 2 Paths per fan (fill + leading edge) instead of 14 Paths & 70 trig calls.
#[allow(clippy::too_many_arguments)]
fn draw_fan_blades_sc(
    frame: &mut Frame,
    center: Point,
    r: f32,
    st: f32,
    ct: f32,
    firefly: bool,
    architectural: bool,
    s_fac: f32,
) {
    let blade_fill = if architectural {
        Color::from_rgba8(140, 180, 215, 0.08)
    } else if firefly {
        Color::from_rgba8(198, 180, 216, 0.13)
    } else {
        Color::from_rgba8(156, 175, 204, 0.22)
    };
    let blade_edge = if architectural {
        Color::from_rgba8(165, 205, 240, 0.24)
    } else if firefly {
        Color::from_rgba8(226, 208, 240, 0.22)
    } else {
        Color::from_rgba8(214, 230, 255, 0.42)
    };
    let edge_w = (0.85 * s_fac).clamp(0.65, 1.75);
    let unit_blades = stage_fan_unit_blades();
    let rot = |(ux, uy): (f32, f32)| {
        Point::new(
            center.x + (ux * ct - uy * st) * r,
            center.y + (ux * st + uy * ct) * r,
        )
    };
    let blades_fill = Path::new(|pb| {
        for blade in unit_blades {
            pb.move_to(rot(blade[0]));
            pb.quadratic_curve_to(rot(blade[1]), rot(blade[2]));
            pb.quadratic_curve_to(rot(blade[3]), rot(blade[4]));
            pb.quadratic_curve_to(rot(blade[5]), rot(blade[6]));
            pb.close();
        }
    });
    let sheen = gradient::Linear::new(
        Point::new(center.x - r, center.y - r),
        Point::new(center.x + r, center.y + r),
    )
    .add_stop(
        0.0,
        Color {
            a: blade_fill.a * 2.0,
            ..blade_fill
        },
    )
    .add_stop(
        0.55,
        Color {
            a: blade_fill.a * 0.40,
            ..blade_fill
        },
    )
    .add_stop(1.0, blade_fill);
    frame.fill(&blades_fill, Fill::from(Gradient::Linear(sheen)));
    let blades_lead = Path::new(|pb| {
        for blade in unit_blades {
            pb.move_to(rot(blade[0]));
            pb.quadratic_curve_to(rot(blade[1]), rot(blade[2]));
        }
    });
    frame.stroke(
        &blades_lead,
        Stroke::default().with_color(blade_edge).with_width(edge_w),
    );
}

fn draw_fan_blades(
    frame: &mut Frame,
    center: Point,
    r: f32,
    theta: f32,
    firefly: bool,
    architectural: bool,
    s_fac: f32,
) {
    let (st, ct) = theta.sin_cos();
    draw_fan_blades_sc(frame, center, r, st, ct, firefly, architectural, s_fac);
}

fn thermal_color_for_temp(temp_c: f32, firefly: bool) -> Color {
    let cool = if firefly {
        Color::from_rgb8(165, 226, 208)
    } else {
        Color::from_rgb8(124, 192, 232)
    };
    let warm = if firefly {
        Color::from_rgb8(255, 208, 128)
    } else {
        Color::from_rgb8(232, 154, 68)
    };
    let hot = if firefly {
        Color::from_rgb8(255, 146, 152)
    } else {
        Color::from_rgb8(242, 92, 76)
    };
    if temp_c <= 62.0 {
        cool
    } else if temp_c <= 80.0 {
        mix_color(cool, warm, (temp_c - 62.0) / 18.0)
    } else {
        mix_color(warm, hot, ((temp_c - 80.0) / 14.0).clamp(0.0, 1.0))
    }
}

fn stage_static_hash(stage: &CaseStageCanvas<'_>, bounds: Rectangle) -> u64 {
    let mut h = DefaultHasher::new();
    ((bounds.width * 2.0).round() as i32).hash(&mut h);
    ((bounds.height * 2.0).round() as i32).hash(&mut h);
    stage.palette.ground.hash(&mut h);
    stage.palette.panel.hash(&mut h);
    stage.palette.well.hash(&mut h);
    stage.palette.line.hash(&mut h);
    stage.palette.brass.hash(&mut h);
    stage.palette.square_corners.hash(&mut h);
    stage.palette.radius_panel.to_bits().hash(&mut h);
    stage.accent_override.hash(&mut h);
    rig_style_id(stage.rig_style).hash(&mut h);
    stage.pc_layout.hash(&mut h);
    stage.arrange_mode.hash(&mut h);
    stage.show_labels.hash(&mut h);
    stage.animate_lighting.hash(&mut h);
    stage.blades_in_motion().hash(&mut h);
    stage.eyebrow.is_some().hash(&mut h);
    stage.frames.len().hash(&mut h);
    for z in stage.frames {
        z.zone_id.hash(&mut h);
        let (angle, size) = z.layout.angle_and_size();
        (angle.to_bits(), size.to_bits()).hash(&mut h);
        (std::sync::Arc::as_ptr(&z.canvas_pos) as usize).hash(&mut h);
        z.enabled.hash(&mut h);
        z.canvas_pos.len().hash(&mut h);
        z.fan_rings.len().hash(&mut h);
        for &([cx, cy], r) in z.fan_rings.iter() {
            ((cx * 1000.0).round() as i32).hash(&mut h);
            ((cy * 1000.0).round() as i32).hash(&mut h);
            ((r * 1000.0).round() as i32).hash(&mut h);
        }
        if let Some(first) = z.canvas_pos.first() {
            ((first[0] * 1000.0).round() as i32).hash(&mut h);
            ((first[1] * 1000.0).round() as i32).hash(&mut h);
        }
        if let Some(last) = z.canvas_pos.last() {
            ((last[0] * 1000.0).round() as i32).hash(&mut h);
            ((last[1] * 1000.0).round() as i32).hash(&mut h);
        }
        let (lx, ly) = z.layout.center();
        ((lx * 1000.0).round() as i32).hash(&mut h);
        ((ly * 1000.0).round() as i32).hash(&mut h);
    }
    h.finish()
}

fn stage_board_overlay_hash(
    stage: &CaseStageCanvas<'_>,
    bounds: Rectangle,
    hovered_zone_id: Option<&str>,
    hovered_pos: Option<Point>,
) -> u64 {
    let mut h = DefaultHasher::new();
    ((bounds.width * 2.0).round() as i32).hash(&mut h);
    ((bounds.height * 2.0).round() as i32).hash(&mut h);
    stage.palette.ground.hash(&mut h);
    stage.palette.panel.hash(&mut h);
    stage.palette.raised.hash(&mut h);
    stage.palette.well.hash(&mut h);
    stage.palette.brass.hash(&mut h);
    stage.palette.brass_hi.hash(&mut h);
    stage.palette.ink.hash(&mut h);
    stage.palette.ink_3.hash(&mut h);
    stage.palette.square_corners.hash(&mut h);
    stage.palette.radius_panel.to_bits().hash(&mut h);
    stage.accent_override.hash(&mut h);
    rig_style_id(stage.rig_style).hash(&mut h);
    stage.pc_layout.hash(&mut h);
    stage.ambient_bloom.hash(&mut h);
    stage.show_labels.hash(&mut h);
    matches!(stage.temp_unit, TempUnit::F).hash(&mut h);
    stage
        .cpu_temp
        .map(|t| stage.temp_unit.convert(t).round() as i32)
        .hash(&mut h);
    stage
        .gpu_temp
        .map(|t| stage.temp_unit.convert(t).round() as i32)
        .hash(&mut h);
    hovered_zone_id.hash(&mut h);
    if hovered_zone_id.is_some()
        && let Some(hp) = hovered_pos
    {
        ((hp.x / 8.0).round() as i32).hash(&mut h);
        ((hp.y / 8.0).round() as i32).hash(&mut h);
    }
    h.finish()
}

fn hover_swatch_color(lights_on: bool, zone: &ZoneFrame, palette: DesignPalette) -> Color {
    if lights_on && zone.enabled {
        zone_average_color(zone)
    } else {
        rgb(palette.ink_3)
    }
}

#[allow(clippy::too_many_arguments)]
fn static_overlay_hash(
    stage: &CaseStageCanvas<'_>,
    bounds: Rectangle,
    show_board_temps: bool,
    aio_c: Point,
    aio_r: f32,
    hovered_zone: Option<&ZoneFrame>,
    hovered_pos: Option<Point>,
    hovered_aabb: Option<(f32, f32, f32, f32)>,
    hover_swatch: Option<Color>,
) -> u64 {
    let mut oh = DefaultHasher::new();
    stage_board_overlay_hash(
        stage,
        bounds,
        hovered_zone.map(|hz| hz.zone_id.as_str()),
        hovered_pos,
    )
    .hash(&mut oh);
    false.hash(&mut oh);
    show_board_temps.hash(&mut oh);
    stage.eyebrow.is_some().hash(&mut oh);
    stage.lights_on.hash(&mut oh);
    ((aio_c.x * 2.0).round() as i32).hash(&mut oh);
    ((aio_c.y * 2.0).round() as i32).hash(&mut oh);
    ((aio_r * 2.0).round() as i32).hash(&mut oh);
    if let Some(hz) = hovered_zone {
        hz.zone_name.hash(&mut oh);
        hz.colors.len().hash(&mut oh);
        hz.enabled.hash(&mut oh);
        if let Some(sc) = hover_swatch {
            ((sc.r * 32.0).round() as u8).hash(&mut oh);
            ((sc.g * 32.0).round() as u8).hash(&mut oh);
            ((sc.b * 32.0).round() as u8).hash(&mut oh);
        }
        if let Some((ax, ay, aw, ah)) = hovered_aabb {
            true.hash(&mut oh);
            ((ax * 2.0).round() as i32).hash(&mut oh);
            ((ay * 2.0).round() as i32).hash(&mut oh);
            ((aw * 2.0).round() as i32).hash(&mut oh);
            ((ah * 2.0).round() as i32).hash(&mut oh);
        } else {
            false.hash(&mut oh);
        }
    }
    oh.finish()
}

#[allow(clippy::too_many_arguments)]
fn draw_board_temp_displays(
    frame: &mut Frame,
    p: DesignPalette,
    firefly: bool,
    accent: Color,
    aio_c: Point,
    aio_r: f32,
    gpu_tl: Point,
    gpu_w: f32,
    gpu_h: f32,
    s_fac: f32,
    temp_unit: TempUnit,
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    ambient_bloom: bool,
) {
    let cpu_temp = cpu_temp.filter(|value| value.is_finite());
    let cpu_col = cpu_temp.map_or_else(|| rgb(p.ink_3), |c| thermal_color_for_temp(c, firefly));
    let lcd_r = (aio_r * 0.86).clamp(11.0, 48.0);
    let bezel_w = (1.15 * s_fac.sqrt()).clamp(0.95, 2.2);
    let glass = is_aurora_palette(p);

    // Soft drop shadow + metallic outer bezel
    frame.fill(
        &Path::circle(Point::new(aio_c.x, aio_c.y + 1.5 * s_fac.sqrt()), aio_r + 1.0),
        Color::from_rgba(0.02, 0.01, 0.05, if glass { 0.40 } else { 0.65 }),
    );
    frame.fill(
        &Path::circle(aio_c, aio_r),
        if glass {
            Color::from_rgba8(20, 18, 32, 0.90)
        } else {
            Color::from_rgb8(26, 22, 38)
        },
    );
    frame.stroke(
        &Path::circle(aio_c, aio_r),
        Stroke::default()
            .with_color(if glass {
                glass_light(0.22)
            } else {
                Color { a: 0.48, ..accent }
            })
            .with_width(bezel_w),
    );
    // Deep obsidian OLED display face + subtle symmetric inner rim
    frame.fill(&Path::circle(aio_c, lcd_r), Color::from_rgb8(11, 9, 20));
    frame.stroke(
        &Path::circle(aio_c, lcd_r),
        Stroke::default()
            .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.12))
            .with_width((0.8 * s_fac.sqrt()).clamp(0.7, 1.4)),
    );
    if ambient_bloom {
        fill_radial_bloom(frame, aio_c, lcd_r * 1.18, cpu_col, 0.22, 3);
    }
    // Subtle top-left glass specular crescent
    let glass_arc = Path::new(|b| {
        b.arc(Arc {
            center: aio_c,
            radius: lcd_r * 0.72,
            start_angle: iced::Radians(205.0_f32.to_radians()),
            end_angle: iced::Radians(295.0_f32.to_radians()),
        });
    });
    frame.stroke(
        &glass_arc,
        Stroke::default()
            .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.15))
            .with_width((1.2 * s_fac.sqrt()).clamp(0.9, 2.2))
            .with_line_cap(LineCap::Round),
    );
    // 270° thermal progress ring around the OLED bezel
    let arc_start = 135.0_f32.to_radians();
    let arc_sweep = 270.0_f32.to_radians();
    let ring_w = (2.0 * s_fac.sqrt()).clamp(1.3, 3.8);
    let ring_r = (lcd_r - ring_w * 0.95).max(5.0);
    let track_arc = Path::new(|b| {
        b.arc(Arc {
            center: aio_c,
            radius: ring_r,
            start_angle: iced::Radians(arc_start),
            end_angle: iced::Radians(arc_start + arc_sweep),
        });
    });
    frame.stroke(
        &track_arc,
        Stroke::default()
            .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.20))
            .with_width(ring_w * 0.90)
            .with_line_cap(LineCap::Round),
    );
    let cpu_disp = if let Some(cpu_c) = cpu_temp {
        let temp_frac = ((cpu_c - 28.0) / 67.0).clamp(0.10, 1.0);
        let val_arc = Path::new(|b| {
            b.arc(Arc {
                center: aio_c,
                radius: ring_r,
                start_angle: iced::Radians(arc_start),
                end_angle: iced::Radians(arc_start + arc_sweep * temp_frac),
            });
        });
        frame.stroke(
            &val_arc,
            Stroke::default()
                .with_color(cpu_col)
                .with_width(ring_w)
                .with_line_cap(LineCap::Round),
        );
        format!("{:.0}°", temp_unit.convert(cpu_c))
    } else {
        "—".to_string()
    };
    let show_sub = lcd_r >= 19.0;
    let font_sz = (lcd_r * if show_sub { 0.54 } else { 0.64 }).clamp(8.5, 25.0)
        * if glass { 1.08 } else { 1.0 };
    frame.fill_text(canvas::Text {
        content: cpu_disp,
        position: Point::new(aio_c.x, aio_c.y - if show_sub { lcd_r * 0.13 } else { 0.0 }),
        color: mix_color(cpu_col, Color::WHITE, 0.62),
        size: iced::Pixels(font_sz),
        font: if glass {
            crate::theme::numeral_light(airglow_core::config::DesignId::Aurora)
        } else {
            crate::theme::mono_font()
        },
        align_x: iced::alignment::Horizontal::Center.into(),
        align_y: iced::alignment::Vertical::Center,
        ..canvas::Text::default()
    });
    if show_sub {
        frame.fill_text(canvas::Text {
            content: "CPU".to_string(),
            position: Point::new(aio_c.x, aio_c.y + lcd_r * 0.42),
            color: rgba(p.ink_3, 0.84),
            size: iced::Pixels((lcd_r * 0.27).clamp(6.8, 12.0)),
            font: if glass {
                crate::theme::ui_font(airglow_core::config::DesignId::Aurora)
            } else {
                crate::theme::mono_font()
            },
            align_x: iced::alignment::Horizontal::Center.into(),
            align_y: iced::alignment::Vertical::Center,
            ..canvas::Text::default()
        });
    }

    // GPU shroud live GPU temp micro-badge (scales smoothly from Mini-Mode to Fullscreen!)
    if let Some(gpu_c) = gpu_temp.filter(|value| value.is_finite())
        && gpu_w > 54.0
        && gpu_h > 12.0
    {
        let gpu_col = thermal_color_for_temp(gpu_c, firefly);
        let g_txt = if gpu_w > 106.0 {
            format!("GPU {:.0}°", temp_unit.convert(gpu_c))
        } else {
            format!("{:.0}°", temp_unit.convert(gpu_c))
        };
        let bh = (gpu_h * 0.72).clamp(13.0, 30.0);
        let font_sz = (bh * 0.54).clamp(8.2, 15.0);
        let dot_r = (bh * 0.13).clamp(1.8, 3.6);
        let pad_l = (bh * 0.36).clamp(5.0, 11.0);
        let bw = (g_txt.len() as f32 * font_sz * 0.62 + pad_l + dot_r * 2.8 + 8.0)
            .min(gpu_w * 0.58);
        let bx = gpu_tl.x + gpu_w - bw - (6.0 * s_fac.sqrt()).clamp(4.0, 12.0);
        let by = gpu_tl.y + (gpu_h - bh) * 0.5;
        let b_rad = (bh * 0.28).clamp(3.5, 8.0);
        if glass {
            glass_stage_pill(
                frame,
                Point::new(bx, by),
                Size::new(bw, bh),
                bh * 0.5,
                Color { a: 0.45, ..gpu_col },
            );
        } else {
            let badge = Path::rounded_rectangle(
                Point::new(bx, by),
                Size::new(bw, bh),
                iced::border::Radius::from(b_rad),
            );
            frame.fill(
                &Path::rounded_rectangle(
                    Point::new(bx, by + 1.5),
                    Size::new(bw, bh),
                    iced::border::Radius::from(b_rad),
                ),
                Color::from_rgba(0.02, 0.01, 0.05, 0.55),
            );
            frame.fill(&badge, Color::from_rgba8(14, 11, 24, 0.95));
            frame.stroke(
                &badge,
                Stroke::default()
                    .with_color(Color { a: 0.65, ..gpu_col })
                    .with_width((0.95 * s_fac.sqrt()).clamp(0.85, 1.8)),
            );
        }
        frame.fill(
            &Path::circle(Point::new(bx + pad_l, by + bh * 0.5), dot_r),
            gpu_col,
        );
        frame.fill_text(canvas::Text {
            content: g_txt,
            position: Point::new(bx + pad_l + dot_r * 2.2, by + bh * 0.5),
            color: mix_color(gpu_col, Color::WHITE, 0.62),
            size: iced::Pixels(font_sz),
            font: crate::theme::mono_font(),
            align_y: iced::alignment::Vertical::Center,
            ..canvas::Text::default()
        });
    }
}

fn draw_hover_zone_outline_aabb(
    frame: &mut Frame,
    aabb: Option<(f32, f32, f32, f32)>,
    accent: Color,
) {
    if let Some((bx0, by0, bx1, by1)) = aabb {
        let pad = 8.0;
        let rx = bx0 - pad;
        let ry = by0 - pad;
        let rw = (bx1 - bx0) + pad * 2.0;
        let rh = (by1 - by0) + pad * 2.0;
        let sel_rect = Path::rounded_rectangle(
            Point::new(rx, ry),
            Size::new(rw.max(16.0), rh.max(16.0)),
            iced::border::Radius::from(6.0),
        );
        frame.stroke(
            &sel_rect,
            Stroke::default()
                .with_color(Color { a: 0.78, ..accent })
                .with_width(1.3),
        );
    }
}

fn hover_tooltip_width(tip_len: usize, bounds_width: f32) -> Option<f32> {
    let max_w = bounds_width - 16.0;
    if max_w < 60.0 {
        return None;
    }
    let min_w = 110.0_f32.min(max_w);
    Some((tip_len as f32 * 5.9 + 26.0).clamp(min_w, max_w))
}

#[allow(clippy::too_many_arguments)]
fn draw_hover_zone_tooltip(
    frame: &mut Frame,
    bounds: Rectangle,
    hz: &ZoneFrame,
    hpos: Point,
    eff_label: Option<&str>,
    swatch_col: Color,
    p: DesignPalette,
    firefly: bool,
    accent: Color,
) {
    let tip = if let Some(eff) = eff_label {
        format!("{} · {} LEDs · {}", hz.zone_name, hz.colors.len(), eff)
    } else {
        format!("{} · {} LEDs", hz.zone_name, hz.colors.len())
    };
    let pill_h = 22.0;
    if bounds.height < pill_h + 16.0 {
        return;
    }
    let Some(pill_w) = hover_tooltip_width(tip.len(), bounds.width) else {
        return;
    };
    let tx = if hpos.x + 14.0 + pill_w > bounds.width - 8.0 {
        (hpos.x - pill_w - 12.0).max(8.0)
    } else {
        hpos.x + 14.0
    };
    let ty = if hpos.y - pill_h - 10.0 < 8.0 {
        (hpos.y + 14.0).min(bounds.height - pill_h - 8.0)
    } else {
        hpos.y - pill_h - 10.0
    };
    if is_aurora_palette(p) {
        glass_stage_pill(
            frame,
            Point::new(tx, ty),
            Size::new(pill_w, pill_h),
            pill_h * 0.5,
            glass_light(0.18),
        );
    } else {
        let pill_rect = Path::rounded_rectangle(
            Point::new(tx, ty),
            Size::new(pill_w, pill_h),
            iced::border::Radius::from(7.0),
        );
        frame.fill(
            &Path::rounded_rectangle(
                Point::new(tx, ty + 2.0),
                Size::new(pill_w, pill_h),
                iced::border::Radius::from(7.0),
            ),
            Color::from_rgba(0.02, 0.01, 0.05, 0.45),
        );
        let pill_bg = if firefly {
            Color::from_rgba8(44, 34, 58, 0.93)
        } else {
            rgba(p.raised, 0.94)
        };
        frame.fill(&pill_rect, pill_bg);
        frame.stroke(
            &pill_rect,
            Stroke::default()
                .with_color(Color { a: 0.72, ..accent })
                .with_width(1.1),
        );
    }
    frame.fill(
        &Path::circle(Point::new(tx + 10.0, ty + pill_h * 0.5), 3.6),
        swatch_col,
    );
    frame.fill_text(canvas::Text {
        content: tip,
        position: Point::new(tx + 18.0, ty + 4.5),
        color: if firefly {
            Color::from_rgb8(255, 244, 228)
        } else {
            rgb(p.ink)
        },
        size: iced::Pixels(10.5),
        ..canvas::Text::default()
    });
}

/// The rig chassis on the stage: left, top, right, width and height in canvas pixels, and its
/// corner radius.
#[derive(Debug, Clone, Copy)]
struct Chassis {
    x: f32,
    y: f32,
    r: f32,
    w: f32,
    h: f32,
    radius: f32,
}

/// Draw in normalized, motherboard-local coordinates so a flip/quarter turn
/// moves the backing hardware and the LEDs together. Only the static cache calls this.
fn draw_layout_hardware(
    frame: &mut Frame,
    layout: PcLayout,
    origin: Point,
    scale: f32,
    tint: Color,
    minimal: bool,
) {
    let screen = |(x, y): (f32, f32)| Point::new(origin.x + x * scale, origin.y + y * scale);
    let point = |x, y| screen(layout.project(x, y));
    let mut line = |a: Point, b: Point, alpha: f32, width| {
        frame.stroke(
            &Path::line(a, b),
            Stroke::default().with_color(Color { a: alpha, ..tint })
                .with_width(width).with_line_cap(LineCap::Round),
        );
    };
    if layout.has_case() && !minimal {
        for (x, y, w, h) in [
            (0.22, 0.21, 0.51, 0.52),
            (0.24, 0.25, 0.055, 0.26),
            (0.32, 0.235, 0.22, 0.04),
            (0.23, 0.605, 0.47, 0.095),
        ] {
            let (a, b, c, d) = (point(x, y), point(x + w, y), point(x + w, y + h), point(x, y + h));
            for (p, q) in [(a, b), (b, c), (c, d), (d, a)] {
                line(p, q, 0.25, 1.0);
            }
        }
        for i in 0..4 {
            let x = 0.56 + i as f32 * 0.027;
            line(point(x, 0.29), point(x, 0.53), 0.26, 1.6);
        }
        for i in 0..6 {
            let x = 0.27 + i as f32 * 0.04;
            line(point(x, 0.625), point(x + 0.02, 0.68), 0.20, 1.2);
        }
        match layout.preset {
            PcPreset::DualChamber => {
                for x in [0.61, 0.77] {
                    line(point(x, 0.04), point(x, 0.96), 0.36, 1.6);
                }
                for i in 0..8 {
                    let y = 0.12 + i as f32 * 0.105;
                    line(point(0.65, y), point(0.735, y), 0.18, 1.4);
                }
            }
            PcPreset::OpenBench => {
                for x in [0.11, 0.86] {
                    line(point(x, 0.05), point(x, 0.95), 0.34, 3.2);
                }
            }
            PcPreset::Rackmount => {
                for y in [0.045, 0.955] {
                    line(point(0.18, y), point(0.82, y), 0.44, 2.8);
                }
                for i in 0..17 {
                    let y = 0.11 + i as f32 * 0.049;
                    line(point(0.82, y), point(0.93, y), 0.22, 1.2);
                }
            }
            _ => {
                line(point(0.03, 0.78), point(0.76, 0.78), 0.31, 1.2);
                line(point(0.77, 0.04), point(0.77, 0.96), 0.20, 0.9);
                for i in 0..8 {
                    let x = 0.08 + i as f32 * 0.048;
                    line(point(x, 0.83), point(x + 0.026, 0.83), 0.27, 1.6);
                }
            }
        }
    }
    if let Some(desk) = layout.desk_bounds() {
        let at = |x, y| screen(desk.point(x, y));
        match layout.preset {
            PcPreset::Laptop => {
                line(at(0.05, 0.48), at(0.95, 0.48), 0.46, 2.2);
                for x in [0.07, 0.93] {
                    for i in 0..6 {
                        let y = 0.61 + i as f32 * 0.021;
                        line(at(x - 0.012, y), at(x + 0.012, y), 0.26, 1.2);
                    }
                }
            }
            PcPreset::Handheld => {
                for x in [0.18, 0.82] {
                    line(at(x, 0.025), at(x, 0.975), 0.39, 1.4);
                }
                line(at(0.058, 0.69), at(0.135, 0.69), 0.38, 3.2);
                line(at(0.0965, 0.60), at(0.0965, 0.78), 0.38, 3.2);
            }
            PcPreset::Keyboard => {
                for x in [0.88, 0.91, 0.94] {
                    line(at(x, 0.058), at(x + 0.013, 0.058), 0.49, 2.0);
                }
            }
            _ => {
                line(at(0.415, 0.445), at(0.415, 0.49), 0.37, 2.0);
                line(at(0.30, 0.49), at(0.53, 0.49), 0.40, 1.6);
            }
        }
        let edge = Stroke::default().with_color(Color { a: 0.33, ..tint }).with_width(1.0);
        let mut outline = |x, y, w, h, radius: f32| {
            let size = Size::new(w * desk.w * scale, h * desk.h * scale);
            frame.stroke(
                &Path::rounded_rectangle(at(x, y), size, radius.min(size.height * 0.45).into()),
                edge,
            );
        };
        match layout.preset {
            PcPreset::Laptop => {
                outline(0.042, 0.034, 0.916, 0.415, 5.0);
                outline(0.108, 0.516, 0.784, 0.30, 4.0);
                outline(0.362, 0.834, 0.276, 0.10, 4.0);
                return;
            }
            PcPreset::Handheld => {
                outline(0.202, 0.066, 0.596, 0.868, 5.0);
                for (x, y) in [(0.0965, 0.30), (0.9035, 0.70)] {
                    for r in [0.083, 0.115] {
                        frame.stroke(&Path::circle(at(x, y), r * desk.h * scale), edge);
                    }
                }
                for (x, y) in [(0.9035, 0.21), (0.9035, 0.39), (0.865, 0.30), (0.942, 0.30)] {
                    frame.stroke(&Path::circle(at(x, y), 0.034 * desk.h * scale), edge);
                }
                return;
            }
            PcPreset::Keyboard => {
                outline(0.03, 0.10, 0.94, 0.81, 5.0);
                return;
            }
            _ => {}
        }
        outline(0.03, 0.025, 0.77, 0.42, 4.0);
        outline(0.025, 0.52, 0.735, 0.36, 4.0);
        outline(0.79, 0.54, 0.18, 0.32, desk.w * scale * 0.085);
        outline(0.82, 0.04, 0.15, 0.39, 3.0);
    }
    if layout.has_case() && !minimal {
        let LayoutRect { w, h, .. } = layout.case_bounds();
        let radius = (scale * w.min(h) * 0.094).clamp(2.5, 50.0);
        let socket = point(0.42, 0.40);
        for r in [radius, radius * 0.76] {
            frame.stroke(
                &Path::circle(socket, r),
                Stroke::default().with_color(Color { a: 0.35, ..tint }).with_width(1.1),
            );
        }
        for (x, y) in [(0.235, 0.23), (0.715, 0.23), (0.235, 0.71), (0.715, 0.71)] {
            frame.fill(&Path::circle(point(x, y), 1.4), Color { a: 0.4, ..tint });
        }
    }
}

impl<'a> CaseStageCanvas<'a> {
    fn blades_in_motion(&self) -> bool {
        self.spinning_fans && self.animate_lighting && self.fan_duty > 0
    }

    /// Where the chassis sits for the given viewport (`viewport(..)`'s output).
    fn chassis(
        &self,
        bounds: Rectangle,
        scale: f32,
        ox: f32,
        oy: f32,
        wb: (f32, f32, f32, f32),
    ) -> Chassis {
        if let Some(layout) = self.pc_layout {
            let rect = layout.case_bounds();
            let x = ox + rect.x * scale;
            let y = oy + rect.y * scale;
            let (w, h) = (rect.w * scale, rect.h * scale);
            let radius = if self.palette.square_corners || self.rig_style == RigStyle::Architectural {
                2.0
            } else {
                (w.min(h) * 0.055).clamp(3.0, 14.0)
            };
            return Chassis { x, y, w, h, r: x + w, radius };
        }
        let pad_ch_x = (scale * 0.024).clamp(5.0, 14.0);
        let pad_ch_y = (scale * 0.014).clamp(3.0, 9.0);
        let mut ch_x = (ox + wb.0 * scale - pad_ch_x).max(8.0);
        let ch_y = (oy + wb.1 * scale - pad_ch_y).max(if self.eyebrow.is_some() {
            22.0
        } else if self.show_labels || self.arrange_mode {
            14.0
        } else {
            5.0
        });
        let mut ch_r = (ox + wb.2 * scale + pad_ch_x).min(bounds.width - 8.0);
        let ch_b = (oy + wb.3 * scale + pad_ch_y).min(bounds.height - 6.0);
        let ch_h = (ch_b - ch_y).max(36.0);
        let mut ch_w = (ch_r - ch_x).max(40.0);
        // Preserve sleek 1.62:1 rig proportions whenever horizontal canvas space allows
        let max_ch_w = (bounds.width * 0.90).min(bounds.width - 16.0).max(40.0);
        let target_ch_w = (ch_h * TARGET_RIG_ASPECT).min(max_ch_w);
        if ch_w < target_ch_w {
            let extra = (target_ch_w - ch_w) * 0.5;
            ch_x = (ch_x - extra).max(8.0);
            ch_r = (ch_r + extra).min(bounds.width - 8.0);
            ch_w = (ch_r - ch_x).max(40.0);
        }
        let radius = if self.palette.square_corners || self.rig_style == RigStyle::Architectural
        {
            2.0
        } else {
            (10.0 * rig_scale_factor(scale).sqrt()).clamp(7.0, 16.0)
        };
        Chassis {
            x: ch_x,
            y: ch_y,
            r: ch_r,
            w: ch_w,
            h: ch_h,
            radius,
        }
    }

    /// The stage with a lighting-change flare drawn over it (see [`StageFlare`]).
    pub fn with_flare(self, flare: StageFlare) -> FlaredStage<'a> {
        FlaredStage { stage: self, flare }
    }
}

/// One-shot light across the rig when the lighting changes (profile, effect, colour, lights
/// on): a soft band in the new colours sweeps over the chassis while the board blooms, then
/// everything settles. `level` is the motion engine's flare (1 at the change, 0 at rest).
#[derive(Debug, Clone, Copy)]
pub struct StageFlare {
    pub level: f32,
    pub color: [u8; 3],
    pub secondary: [u8; 3],
    /// Full motion: the band travels across the board; otherwise only the bloom shows.
    pub sweep: bool,
}

/// A [`CaseStageCanvas`] with a [`StageFlare`] on top. Identical to the plain stage at rest.
pub struct FlaredStage<'a> {
    pub stage: CaseStageCanvas<'a>,
    pub flare: StageFlare,
}

impl FlaredStage<'_> {
    fn draw_flare(
        &self,
        state: &StageDragState,
        renderer: &Renderer,
        bounds: Rectangle,
    ) -> Geometry {
        let st = &self.stage;
        let (scale, ox, oy, wb, _) = cached_viewport(
            state,
            bounds,
            st.eyebrow.is_some(),
            st.show_labels,
            st.frames,
            st.arrange_mode,
        );
        let ch = st.chassis(bounds, scale, ox, oy, wb);
        let mut frame = Frame::new(renderer, bounds.size());
        // The engine eases the flare as (1 - t)²; recover linear time.
        let t = (1.0 - self.flare.level.clamp(0.0, 1.0).sqrt()).clamp(0.0, 1.0);
        let primary =
            Color::from_rgb8(self.flare.color[0], self.flare.color[1], self.flare.color[2]);
        let secondary = Color::from_rgb8(
            self.flare.secondary[0],
            self.flare.secondary[1],
            self.flare.secondary[2],
        );
        let body = Path::rounded_rectangle(
            Point::new(ch.x, ch.y),
            Size::new(ch.w, ch.h),
            iced::border::Radius::from(ch.radius),
        );

        // Bloom: the board swells with the new colour at once and lets it go.
        let bloom = if t < 0.1 {
            crate::motion::ease_out(t / 0.1)
        } else {
            (1.0 - (t - 0.1) / 0.9).powi(2)
        };
        // Many thin rings so the bloom reads as a smooth swell rather than banded halos.
        fill_radial_bloom(
            &mut frame,
            Point::new(ch.x + ch.w * 0.5, ch.y + ch.h * 0.52),
            (ch.w.max(ch.h) * 0.62).max(40.0),
            mix_color(primary, Color::WHITE, 0.15),
            0.17 * bloom,
            14,
        );

        // Sweep: a soft diagonal band of light crosses the chassis in the first 0.9 s.
        const SWEEP_END: f32 = 0.65;
        if self.flare.sweep && t < SWEEP_END {
            let k = crate::motion::ease_in_out(t / SWEEP_END);
            let strength = (PI * (t / SWEEP_END)).sin();
            // Band centre runs past both edges so it enters and leaves softly.
            const HALF: f32 = 0.16;
            let c = -HALF + (1.0 + 2.0 * HALF) * k;
            let tint = mix_color(mix_color(primary, secondary, k), Color::WHITE, 0.45);
            let peak_a = 0.30 * strength;
            // Triangular band profile; stops are clipped to 0..1 with their true alpha so the
            // band enters and leaves the chassis without a hard edge.
            let at = |x: f32| Color {
                a: peak_a * (1.0 - (x - c).abs() / HALF).max(0.0),
                ..tint
            };
            // Across the chassis diagonal, leaning like light through glass.
            let from = Point::new(ch.x, ch.y);
            let to = Point::new(ch.x + ch.w, ch.y + ch.h * 0.6);
            let (lo, hi) = (
                (c - HALF).clamp(0.0, 1.0),
                (c + HALF).clamp(0.0, 1.0),
            );
            let mut band = gradient::Linear::new(from, to);
            if lo > 0.0 {
                band = band.add_stop(0.0, at(0.0));
            }
            band = band.add_stop(lo, at(lo));
            if c > lo && c < hi {
                band = band.add_stop(c, at(c));
            }
            band = band.add_stop(hi, at(hi));
            if hi < 1.0 {
                band = band.add_stop(1.0, at(1.0));
            }
            frame.fill(&body, Fill::from(Gradient::Linear(band)));
            // The chassis edge catches the light as the band passes.
            frame.stroke(
                &body,
                Stroke::default()
                    .with_color(Color {
                        a: 0.30 * strength,
                        ..tint
                    })
                    .with_width(1.2),
            );
        }
        frame.into_geometry()
    }
}

impl canvas::Program<StageMessage> for FlaredStage<'_> {
    type State = StageDragState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<StageMessage>> {
        self.stage.update(state, event, bounds, cursor)
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut layers = self.stage.draw(state, renderer, theme, bounds, cursor);
        if self.flare.level > 0.001 && self.stage.lights_on {
            layers.push(self.draw_flare(state, renderer, bounds));
        }
        layers
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        self.stage.mouse_interaction(state, bounds, cursor)
    }
}

impl<'a> CaseStageCanvas<'a> {
    fn handle_pointer_press(
        &self,
        state: &mut StageDragState,
        bounds: Rectangle,
        pos: Point,
    ) -> (Option<StageMessage>, bool, bool) {
        let (scale, ox, oy, _wb, wb_key) = cached_viewport(
            state,
            bounds,
            self.eyebrow.is_some(),
            self.show_labels,
            self.frames,
            self.arrange_mode,
        );
        let hit_zone = {
            let topo = ensure_stage_topo(&state.topo_cache, wb_key, self.frames, ox, oy, scale, self.pc_layout);
            hit_test_zone_cached(self.frames, &topo.zones, self.arrange_mode, scale, pos)
        };
        if let Some(zone) = hit_zone {
            let zid = zone.zone_id.clone();
            let center = zone_center(zone).unwrap_or([0.5, 0.5]);
            if self.arrange_mode {
                let cx = (pos.x - ox) / scale;
                let cy = (pos.y - oy) / scale;
                state.dragging = Some((zid.clone(), [center[0] - cx, center[1] - cy], center));
            }
            return (Some(StageMessage::SelectZone(Some(zid))), false, true);
        }
        if self.selected_zone.is_some() {
            return (Some(StageMessage::SelectZone(None)), false, false);
        }
        (None, false, false)
    }

    fn handle_event(
        &self,
        state: &mut StageDragState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (Option<StageMessage>, bool, bool) {
        if !self.arrange_mode && state.dragging.is_some() {
            state.dragging = None;
        }
        match event {
            Event::Window(iced::window::Event::Unfocused) => {
                let had_drag = state.dragging.take().is_some();
                let had_hover = state.hovered_zone_id.take().is_some();
                state.hover_pos = None;
                state.last_hover_redraw_pos = None;
                if had_drag || had_hover {
                    return (None, true, false);
                }
                (None, false, false)
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                if state.dragging.take().is_some() {
                    return (None, true, false);
                }
                (None, false, false)
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                state.hover_pos = None;
                state.last_hover_redraw_pos = None;
                if state.hovered_zone_id.take().is_some() {
                    return (None, true, false);
                }
                (None, false, false)
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let pos_in_bounds = cursor.position_in(bounds);
                if self.arrange_mode
                    && let Some((zid, offset, _)) = &state.dragging
                    && let Some(pos) = cursor.position_from(bounds.position())
                {
                    let (scale, ox, oy, _wb, _) = cached_viewport(
                        state,
                        bounds,
                        self.eyebrow.is_some(),
                        self.show_labels,
                        self.frames,
                        self.arrange_mode,
                    );
                    state.hover_pos = pos_in_bounds;
                    let cx = ((pos.x - ox) / scale + offset[0]).clamp(0.0, CANVAS_W);
                    let cy = ((pos.y - oy) / scale + offset[1]).clamp(0.0, CANVAS_H);
                    return (
                        Some(StageMessage::MoveZone {
                            zone_id: zid.clone(),
                            x: cx,
                            y: cy,
                        }),
                        false,
                        true,
                    );
                }
                if pos_in_bounds == state.hover_pos {
                    return (None, false, false);
                }
                state.hover_pos = pos_in_bounds;
                let Some(pos) = pos_in_bounds else {
                    state.last_hover_redraw_pos = None;
                    if state.hovered_zone_id.take().is_some() {
                        return (None, true, false);
                    }
                    return (None, false, false);
                };
                let (scale, ox, oy, _wb, wb_key) = cached_viewport(
                    state,
                    bounds,
                    self.eyebrow.is_some(),
                    self.show_labels,
                    self.frames,
                    self.arrange_mode,
                );
                let next_id = {
                    let topo =
                        ensure_stage_topo(&state.topo_cache, wb_key, self.frames, ox, oy, scale, self.pc_layout);
                    hit_test_zone_cached(self.frames, &topo.zones, self.arrange_mode, scale, pos)
                        .map(|z| z.zone_id.as_str())
                };
                if next_id != state.hovered_zone_id.as_deref() {
                    state.hovered_zone_id = next_id.map(str::to_string);
                    state.last_hover_redraw_pos = next_id.map(|_| pos);
                    return (None, true, false);
                }
                if next_id.is_some() {
                    let moved_enough = state.last_hover_redraw_pos.is_none_or(|prev| {
                        let dx = pos.x - prev.x;
                        let dy = pos.y - prev.y;
                        dx * dx + dy * dy >= 16.0
                    });
                    if moved_enough {
                        state.last_hover_redraw_pos = Some(pos);
                        return (None, true, false);
                    }
                }
                (None, false, false)
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                if self.arrange_mode
                    && let Some((zid, offset, _)) = &state.dragging
                {
                    let pos = Point::new(position.x - bounds.x, position.y - bounds.y);
                    let (scale, ox, oy, _wb, _) = cached_viewport(
                        state,
                        bounds,
                        self.eyebrow.is_some(),
                        self.show_labels,
                        self.frames,
                        self.arrange_mode,
                    );
                    let cx = ((pos.x - ox) / scale + offset[0]).clamp(0.0, CANVAS_W);
                    let cy = ((pos.y - oy) / scale + offset[1]).clamp(0.0, CANVAS_H);
                    return (
                        Some(StageMessage::MoveZone {
                            zone_id: zid.clone(),
                            x: cx,
                            y: cy,
                        }),
                        false,
                        true,
                    );
                }
                (None, false, false)
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                if state.dragging.take().is_some() {
                    return (None, true, true);
                }
                (None, false, false)
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let Some(pos) = cursor.position_in(bounds) else {
                    return (None, false, false);
                };
                self.handle_pointer_press(state, bounds, pos)
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    let pos = Point::new(position.x - bounds.x, position.y - bounds.y);
                    return self.handle_pointer_press(state, bounds, pos);
                }
                (None, false, false)
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape))
                    && let Some((zid, _, orig)) = state.dragging.take()
                {
                    return (
                        Some(StageMessage::MoveZone {
                            zone_id: zid,
                            x: orig[0],
                            y: orig[1],
                        }),
                        true,
                        true,
                    );
                }
                if self.arrange_mode
                    && !modifiers.command()
                    && !modifiers.alt()
                    && let Some(sel_id) = self.selected_zone
                    && let Some(zone) = self.frames.iter().find(|z| z.zone_id == sel_id)
                {
                    let step = if modifiers.shift() { 0.06 } else { 0.02 };
                    let delta = match key {
                        keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => Some((-step, 0.0)),
                        keyboard::Key::Named(keyboard::key::Named::ArrowRight) => Some((step, 0.0)),
                        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => Some((0.0, -step)),
                        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => Some((0.0, step)),
                        _ => None,
                    };
                    if let Some((dx, dy)) = delta {
                        let center = zone_center(zone).unwrap_or([0.5, 0.5]);
                        let nx = (center[0] + dx).clamp(0.0, CANVAS_W);
                        let ny = (center[1] + dy).clamp(0.0, CANVAS_H);
                        return (
                            Some(StageMessage::MoveZone {
                                zone_id: sel_id.to_string(),
                                x: nx,
                                y: ny,
                            }),
                            true,
                            true,
                        );
                    }
                }
                (None, false, false)
            }
            _ => (None, false, false),
        }
    }
}

impl<'a> canvas::Program<StageMessage> for CaseStageCanvas<'a> {
    type State = StageDragState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<StageMessage>> {
        let (msg, redraw, capture) = self.handle_event(state, event, bounds, cursor);
        let has_msg = msg.is_some();
        let mut act = if let Some(m) = msg {
            Some(Action::publish(m))
        } else if redraw {
            Some(Action::request_redraw())
        } else if capture {
            Some(Action::capture())
        } else {
            None
        };
        if capture && (has_msg || redraw) {
            act = act.map(Action::and_capture);
        }
        act
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let p = self.palette;
        let firefly = is_firefly_palette(p);
        let glass = is_aurora_palette(p);
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);
        let (scale, ox, oy, wb, wb_key) = cached_viewport(
            state,
            bounds,
            self.eyebrow.is_some(),
            self.show_labels,
            self.frames,
            self.arrange_mode,
        );
        let topo = ensure_stage_topo(&state.topo_cache, wb_key, self.frames, ox, oy, scale, self.pc_layout);
        let s_fac = rig_scale_factor(scale);
        let stage_w = self.pc_layout.map_or(CANVAS_W, |p| p.case_bounds().w) * scale;
        let stage_h = self.pc_layout.map_or(CANVAS_H, |p| p.case_bounds().h) * scale;
        let to_pt = |nx: f32, ny: f32| {
            let (x, y) = self.pc_layout.map_or((nx * CANVAS_W, ny * CANVAS_H), |p| p.project(nx, ny));
            Point::new(ox + x * scale, oy + y * scale)
        };
        let has_case = self.pc_layout.is_none_or(PcLayout::has_case);

        let Chassis {
            x: ch_x,
            y: ch_y,
            r: ch_r,
            w: ch_w,
            h: ch_h,
            radius: ch_rad,
        } = self.chassis(bounds, scale, ox, oy, wb);
        let wide_margin = (bounds.width - ch_w) * 0.5;
        let is_wide_stage = wide_margin > 28.0;

        let trace_a = [
            to_pt(0.32, 0.24),
            to_pt(0.38, 0.24),
            to_pt(0.42, 0.28),
            to_pt(0.42, 0.48),
            to_pt(0.47, 0.53),
            to_pt(0.68, 0.53),
        ];
        let trace_b = [
            to_pt(0.64, 0.24),
            to_pt(0.70, 0.24),
            to_pt(0.70, 0.42),
            to_pt(0.65, 0.47),
            to_pt(0.34, 0.47),
        ];
        let (aio_c, aio_r, gpu_tl, gpu_w, gpu_h) = if self.pc_layout.is_some() {
            let a = to_pt(0.23, 0.605);
            let b = to_pt(0.70, 0.70);
            (
                to_pt(0.42, 0.40),
                (stage_w.min(stage_h) * 0.094).clamp(2.5, 50.0),
                Point::new(a.x.min(b.x), a.y.min(b.y)),
                (b.x - a.x).abs(),
                (b.y - a.y).abs(),
            )
        } else {
            (
                to_pt(0.47, 0.39), (stage_h * 0.098).clamp(13.0, 56.0),
                to_pt(0.27, 0.57), stage_w * 0.47, stage_h * 0.105,
            )
        };
        let show_board_temps = self.rig_style == RigStyle::Living
            && !self.show_labels && has_case && aio_r >= 13.0;

        // =========================================================================
        // LAYER 1 (CACHED): Static glass backdrop, widescreen atmospheric staging,
        // dot-grid, sheen, chassis, PCB, VRM heatsink, AIO housing/hoses, GPU shroud,
        // PSU bulkhead, fan housings, and Keychron K2 HE keycap matrix!
        // =========================================================================
        let mut static_hasher = DefaultHasher::new();
        stage_static_hash(self, bounds).hash(&mut static_hasher);
        (ox.to_bits(), oy.to_bits(), scale.to_bits()).hash(&mut static_hasher);
        let key = static_hasher.finish();
        if state.static_key.get() != key {
            state.static_cache.clear();
            state.static_key.set(key);
        }

        let eff_spinning_fans = self.blades_in_motion();
        let contact = studio::suits(self, &topo);

        let static_geom = state.static_cache.draw(renderer, bounds.size(), |frame| {
            if contact {
                return studio::cabinet(frame, self, &topo, bounds,
                    Rectangle { x: ch_x, y: ch_y, width: ch_w, height: ch_h },
                    s_fac, !eff_spinning_fans);
            }
            let architectural = self.rig_style == RigStyle::Architectural;
            let minimal = self.rig_style == RigStyle::Minimal;

            // 1. Deep velvet-instrument glass backdrop (rich across full widescreen bounds — zero dead black bars!)
            let bg_grad = if glass {
                // Deep translucent screen: dark enough for vivid LEDs, clear enough that the
                // aurora behind the glass card still glows faintly through.
                let tint = if architectural {
                    Color::from_rgb8(8, 16, 30)
                } else {
                    Color::from_rgb8(10, 9, 18)
                };
                gradient::Linear::new(Point::ORIGIN, Point::new(bounds.width * 0.40, bounds.height))
                    .add_stop(0.0, Color { a: 0.50, ..mix_color(tint, Color::WHITE, 0.03) })
                    .add_stop(0.55, Color { a: 0.62, ..tint })
                    .add_stop(1.0, Color { a: 0.72, ..mix_color(tint, Color::BLACK, 0.3) })
            } else if architectural {
                gradient::Linear::new(Point::ORIGIN, Point::new(bounds.width * 0.45, bounds.height))
                    .add_stop(0.0, Color::from_rgb8(13, 24, 42))
                    .add_stop(0.52, Color::from_rgb8(9, 18, 34))
                    .add_stop(1.0, Color::from_rgb8(7, 13, 25))
            } else if firefly {
                gradient::Linear::new(Point::ORIGIN, Point::new(bounds.width * 0.42, bounds.height))
                    .add_stop(0.0, Color::from_rgb8(34, 27, 48))
                    .add_stop(0.50, Color::from_rgb8(25, 20, 38))
                    .add_stop(1.0, Color::from_rgb8(19, 16, 30))
            } else {
                gradient::Linear::new(Point::ORIGIN, Point::new(bounds.width * 0.40, bounds.height))
                    .add_stop(0.0, Color::from_rgb8(16, 19, 25))
                    .add_stop(0.55, Color::from_rgb8(11, 14, 19))
                    .add_stop(1.0, Color::from_rgb8(8, 10, 15))
            };
            let stage_rad = iced::border::Radius::from(if p.square_corners {
                0.0
            } else if glass {
                14.0
            } else {
                11.0
            });
            let screen = Path::rounded_rectangle(Point::ORIGIN, bounds.size(), stage_rad);
            frame.fill(&screen, Fill::from(Gradient::Linear(bg_grad)));
            if glass {
                // Glass screen edge: light catching the top rim, fading down the sides.
                let rim = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, bounds.height))
                    .add_stop(0.0, glass_light(0.16))
                    .add_stop(0.35, glass_light(0.06))
                    .add_stop(1.0, glass_light(0.04));
                frame.stroke(
                    &screen,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(rim)),
                        width: 1.0,
                        ..Stroke::default()
                    },
                );
            }

            // 1b. Widescreen architectural blueprint framing & lush studio wings (zero dead side margins!)
            let line_tint = if architectural {
                Color::from_rgb8(118, 192, 250)
            } else if firefly {
                mix_color(accent_hi, Color::from_rgb8(204, 182, 232), 0.48)
            } else {
                mix_color(accent, Color::from_rgb8(152, 172, 194), 0.55)
            };

            let blueprint = !glass || architectural || self.arrange_mode;
            if is_wide_stage && blueprint {
                let stage_cx = ch_x + ch_w * 0.5;
                let stage_cy = ch_y + ch_h * 0.52;
                let desk_y = (ch_y + ch_h + 2.0 * s_fac).min(bounds.height - 4.0);

                // Lush ambient studio washes across center + left & right wings
                let halo_col = if architectural {
                    Color::from_rgb8(64, 148, 226)
                } else if firefly {
                    mix_color(accent, Color::from_rgb8(162, 122, 202), 0.52)
                } else {
                    mix_color(accent, Color::from_rgb8(96, 128, 158), 0.58)
                };
                let wing_tint_l = if firefly && self.accent_override.is_none() {
                    Color::from_rgb8(165, 222, 206)
                } else {
                    halo_col
                };
                let wing_tint_r = if firefly && self.accent_override.is_none() {
                    Color::from_rgb8(242, 169, 196)
                } else {
                    accent
                };

                fill_radial_bloom_fine(
                    frame,
                    Point::new(stage_cx, stage_cy),
                    (ch_w * 0.80).min(bounds.width * 0.52),
                    halo_col,
                    if minimal { 0.06 } else { 0.11 },
                    3,
                );
                fill_radial_bloom_fine(
                    frame,
                    Point::new(wide_margin * 0.55, bounds.height * 0.46),
                    (wide_margin * 1.15).max(90.0),
                    wing_tint_l,
                    if minimal { 0.045 } else { 0.085 },
                    3,
                );
                fill_radial_bloom_fine(
                    frame,
                    Point::new(bounds.width - wide_margin * 0.55, bounds.height * 0.54),
                    (wide_margin * 1.15).max(90.0),
                    wing_tint_r,
                    if minimal { 0.045 } else { 0.085 },
                    3,
                );

                // Full-width architectural datum gridlines extending cleanly across the wide viewport
                for (idx, &frac) in [0.18_f32, 0.38, 0.58, 0.78].iter().enumerate() {
                    let ly = ch_y + ch_h * frac;
                    let peak_a = if idx == 1 || idx == 2 { 0.15 } else { 0.095 };
                    let h_grad = gradient::Linear::new(
                        Point::new(0.0, ly),
                        Point::new(bounds.width, ly),
                    )
                    .add_stop(0.0, Color { a: peak_a * 0.45, ..line_tint })
                    .add_stop(0.18, Color { a: peak_a, ..line_tint })
                    .add_stop(0.50, Color { a: peak_a * 0.55, ..line_tint })
                    .add_stop(0.82, Color { a: peak_a, ..line_tint })
                    .add_stop(1.0, Color { a: peak_a * 0.45, ..line_tint });
                    frame.stroke(
                        &Path::line(Point::new(8.0, ly), Point::new(bounds.width - 8.0, ly)),
                        Stroke {
                            style: canvas::Style::Gradient(Gradient::Linear(h_grad)),
                            width: (0.85 * s_fac.sqrt()).clamp(0.75, 1.35),
                            ..Stroke::default()
                        },
                    );
                }

                // Grounded illuminated studio desk horizon shelf spanning edge-to-edge
                let horizon_grad = gradient::Linear::new(
                    Point::new(0.0, desk_y),
                    Point::new(bounds.width, desk_y),
                )
                .add_stop(0.0, Color { a: 0.06, ..line_tint })
                .add_stop(0.16, Color { a: 0.20, ..line_tint })
                .add_stop(0.50, Color { a: 0.36, ..line_tint })
                .add_stop(0.84, Color { a: 0.20, ..line_tint })
                .add_stop(1.0, Color { a: 0.06, ..line_tint });
                frame.stroke(
                    &Path::line(Point::new(6.0, desk_y), Point::new(bounds.width - 6.0, desk_y)),
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(horizon_grad)),
                        width: (1.25 * s_fac.sqrt()).clamp(1.0, 2.0),
                        ..Stroke::default()
                    },
                );

                // Flanking architectural wing columns, graduation ticks & reticle crosses
                if !minimal && ch_x > 42.0 && bounds.width - ch_r > 42.0 {
                    let wing_cols = [
                        (wide_margin * 0.34).clamp(18.0, ch_x - 16.0),
                        (wide_margin * 0.72).clamp(24.0, ch_x - 10.0),
                        (ch_r + wide_margin * 0.28).clamp(ch_r + 10.0, bounds.width - 24.0),
                        (ch_r + wide_margin * 0.66).clamp(ch_r + 16.0, bounds.width - 18.0),
                    ];
                    for (ci, &wx) in wing_cols.iter().enumerate() {
                        let is_outer = ci == 0 || ci == 3;
                        let v_grad = gradient::Linear::new(
                            Point::new(wx, 10.0),
                            Point::new(wx, bounds.height - 10.0),
                        )
                        .add_stop(0.0, Color { a: 0.02, ..line_tint })
                        .add_stop(
                            0.5,
                            Color {
                                a: if is_outer { 0.16 } else { 0.10 },
                                ..line_tint
                            },
                        )
                        .add_stop(1.0, Color { a: 0.02, ..line_tint });
                        frame.stroke(
                            &Path::line(Point::new(wx, 10.0), Point::new(wx, bounds.height - 10.0)),
                            Stroke {
                                style: canvas::Style::Gradient(Gradient::Linear(v_grad)),
                                width: 0.85,
                                line_dash: if is_outer {
                                    LineDash::default()
                                } else {
                                    LineDash {
                                        segments: &[3.0, 5.0],
                                        offset: 0,
                                    }
                                },
                                ..Stroke::default()
                            },
                        );

                        // Crisp calibration micro-ticks along outer wing stanchions
                        if is_outer {
                            let dir = if ci == 0 { 1.0_f32 } else { -1.0_f32 };
                            let mut ty = ch_y + 12.0;
                            let mut step_i = 0usize;
                            while ty < desk_y - 8.0 {
                                let tl = if step_i.is_multiple_of(3) { 6.5 } else { 3.5 };
                                frame.stroke(
                                    &Path::line(
                                        Point::new(wx, ty),
                                        Point::new(wx + dir * tl, ty),
                                    ),
                                    Stroke::default()
                                        .with_color(Color {
                                            a: if step_i.is_multiple_of(3) { 0.26 } else { 0.14 },
                                            ..line_tint
                                        })
                                        .with_width(0.9),
                                );
                                ty += 16.0;
                                step_i += 1;
                            }
                        } else {
                            // Precision '+' reticles at datum intersections in inner wings
                            for &frac in &[0.18_f32, 0.38, 0.58, 0.78] {
                                let ry = ch_y + ch_h * frac;
                                let arm = 3.2_f32;
                                let ret_c = Color { a: 0.24, ..line_tint };
                                frame.stroke(
                                    &Path::line(
                                        Point::new(wx - arm, ry),
                                        Point::new(wx + arm, ry),
                                    ),
                                    Stroke::default().with_color(ret_c).with_width(0.85),
                                );
                                frame.stroke(
                                    &Path::line(
                                        Point::new(wx, ry - arm),
                                        Point::new(wx, ry + arm),
                                    ),
                                    Stroke::default().with_color(ret_c).with_width(0.85),
                                );
                            }
                        }
                    }
                }
            }

            // 2. Full-bounds architectural blueprint grid, top/bottom scale rulers & outer corner brackets
            if architectural {
                let pitch = 20.0;
                let minor = Color::from_rgba8(106, 178, 236, 0.08);
                let major = Color::from_rgba8(106, 178, 236, 0.16);
                let mut gx = pitch;
                let mut col_idx = 1;
                while gx < bounds.width {
                    frame.stroke(
                        &Path::line(Point::new(gx, 0.0), Point::new(gx, bounds.height)),
                        Stroke::default()
                            .with_color(if col_idx % 4 == 0 { major } else { minor })
                            .with_width(0.8),
                    );
                    gx += pitch;
                    col_idx += 1;
                }
                let mut gy = pitch;
                let mut row_idx = 1;
                while gy < bounds.height {
                    frame.stroke(
                        &Path::line(Point::new(0.0, gy), Point::new(bounds.width, gy)),
                        Stroke::default()
                            .with_color(if row_idx % 4 == 0 { major } else { minor })
                            .with_width(0.8),
                    );
                    gy += pitch;
                    row_idx += 1;
                }
            } else if blueprint && (!minimal || self.arrange_mode) {
                // Subtle architectural blueprint major lines + constellation dot matrix across full bounds
                let major_pitch = 64.0_f32;
                let major_col = Color {
                    a: if self.arrange_mode { 0.09 } else { 0.048 },
                    ..line_tint
                };
                let mut mx = major_pitch;
                while mx < bounds.width {
                    frame.stroke(
                        &Path::line(Point::new(mx, 0.0), Point::new(mx, bounds.height)),
                        Stroke::default().with_color(major_col).with_width(0.75),
                    );
                    mx += major_pitch;
                }
                let mut my = major_pitch;
                while my < bounds.height {
                    frame.stroke(
                        &Path::line(Point::new(0.0, my), Point::new(bounds.width, my)),
                        Stroke::default().with_color(major_col).with_width(0.75),
                    );
                    my += major_pitch;
                }

                let pitch = if self.arrange_mode { 18.0 } else { 16.0 };
                let dot_col = if self.arrange_mode {
                    Color { a: 0.22, ..line_tint }
                } else {
                    Color { a: 0.11, ..line_tint }
                };
                let dots = Path::new(|b| {
                    let mut gx = pitch * 0.5;
                    while gx < bounds.width {
                        let mut gy = pitch * 0.5;
                        while gy < bounds.height {
                            b.circle(Point::new(gx, gy), 0.8);
                            gy += pitch;
                        }
                        gx += pitch;
                    }
                });
                frame.fill(&dots, dot_col);
            }

            // Edge-to-edge top & bottom precision telemetry ruler ticks + outer stage corner brackets
            if blueprint && !minimal && bounds.width >= 260.0 {
                let mut rx = 20.0_f32;
                let mut idx = 0usize;
                while rx < bounds.width - 16.0 {
                    let is_maj = idx.is_multiple_of(4);
                    let th = if is_maj { 4.8 } else { 2.4 };
                    let tc = Color {
                        a: if is_maj { 0.22 } else { 0.10 },
                        ..line_tint
                    };
                    if self.eyebrow.is_none() {
                        frame.stroke(
                            &Path::line(Point::new(rx, 2.0), Point::new(rx, 2.0 + th)),
                            Stroke::default().with_color(tc).with_width(0.85),
                        );
                    }
                    frame.stroke(
                        &Path::line(
                            Point::new(rx, bounds.height - 2.0 - th),
                            Point::new(rx, bounds.height - 2.0),
                        ),
                        Stroke::default().with_color(tc).with_width(0.85),
                    );
                    rx += 16.0;
                    idx += 1;
                }

                let brk = 11.0_f32;
                let brk_c = Color { a: 0.30, ..line_tint };
                for (bx, by, dx, dy) in [
                    (6.0_f32, 6.0_f32, 1.0_f32, 1.0_f32),
                    (bounds.width - 6.0, 6.0, -1.0, 1.0),
                    (6.0, bounds.height - 6.0, 1.0, -1.0),
                    (bounds.width - 6.0, bounds.height - 6.0, -1.0, -1.0),
                ] {
                    let corner = Path::new(|b| {
                        b.move_to(Point::new(bx, by + dy * brk));
                        b.line_to(Point::new(bx, by));
                        b.line_to(Point::new(bx + dx * brk, by));
                    });
                    frame.stroke(&corner, Stroke::default().with_color(brk_c).with_width(1.0));
                }
            }

            // 3. Tempered glass top-left diagonal reflection sheen (Living mode)
            if !glass && self.rig_style == RigStyle::Living {
                let sheen = Path::new(|b| {
                    b.move_to(Point::ORIGIN);
                    b.line_to(Point::new(bounds.width * 0.52, 0.0));
                    b.line_to(Point::new(bounds.width * 0.22, bounds.height));
                    b.line_to(Point::new(0.0, bounds.height));
                    b.close();
                });
                let sheen_grad = gradient::Linear::new(
                    Point::ORIGIN,
                    Point::new(bounds.width * 0.42, bounds.height * 0.72),
                )
                .add_stop(0.0, Color::from_rgba(1.0, 0.96, 1.0, 0.042))
                .add_stop(0.55, Color::from_rgba(1.0, 0.96, 1.0, 0.015))
                .add_stop(1.0, Color::from_rgba(1.0, 0.96, 1.0, 0.0));
                frame.fill(&sheen, Fill::from(Gradient::Linear(sheen_grad)));

                // Secondary subtle crisp specular reflection streak
                let streak = Path::new(|b| {
                    b.move_to(Point::new(bounds.width * 0.58, 0.0));
                    b.line_to(Point::new(bounds.width * 0.63, 0.0));
                    b.line_to(Point::new(bounds.width * 0.35, bounds.height));
                    b.line_to(Point::new(bounds.width * 0.30, bounds.height));
                    b.close();
                });
                let streak_grad = gradient::Linear::new(
                    Point::new(bounds.width * 0.58, 0.0),
                    Point::new(bounds.width * 0.32, bounds.height),
                )
                .add_stop(0.0, Color::from_rgba(1.0, 0.97, 1.0, 0.022))
                .add_stop(1.0, Color::from_rgba(1.0, 0.97, 1.0, 0.0));
                frame.fill(&streak, Fill::from(Gradient::Linear(streak_grad)));
            }

            // 4. Outer PC Chassis Plate + 4 Corner L-Bracket Registration Ticks
            let chassis = Path::rounded_rectangle(
                Point::new(ch_x, ch_y),
                Size::new(ch_w, ch_h),
                iced::border::Radius::from(ch_rad),
            );
            if !minimal && !self.pc_layout.is_some_and(|p| p.preset == PcPreset::OpenBench) {
                let plate_grad = if glass && !architectural {
                    gradient::Linear::new(
                        Point::new(ch_x, ch_y),
                        Point::new(ch_x + ch_w, ch_y + ch_h),
                    )
                    .add_stop(0.0, glass_light(0.045))
                    .add_stop(0.45, Color::from_rgba(0.0, 0.0, 0.02, 0.16))
                    .add_stop(1.0, glass_light(0.025))
                } else if architectural {
                    gradient::Linear::new(
                        Point::new(ch_x, ch_y),
                        Point::new(ch_x + ch_w, ch_y + ch_h),
                    )
                    .add_stop(0.0, Color::from_rgba8(18, 34, 58, 0.36))
                    .add_stop(1.0, Color::from_rgba8(10, 20, 38, 0.42))
                } else if firefly {
                    gradient::Linear::new(
                        Point::new(ch_x, ch_y),
                        Point::new(ch_x + ch_w, ch_y + ch_h),
                    )
                    .add_stop(0.0, Color::from_rgba8(44, 36, 58, 0.52))
                    .add_stop(0.45, Color::from_rgba8(20, 17, 30, 0.58))
                    .add_stop(1.0, Color::from_rgba8(32, 26, 44, 0.52))
                } else {
                    gradient::Linear::new(
                        Point::new(ch_x, ch_y),
                        Point::new(ch_x + ch_w, ch_y + ch_h),
                    )
                    .add_stop(0.0, Color::from_rgba8(32, 37, 43, 0.48))
                    .add_stop(0.45, Color::from_rgba8(12, 16, 20, 0.55))
                    .add_stop(1.0, Color::from_rgba8(21, 25, 30, 0.48))
                };
                frame.fill(&chassis, Fill::from(Gradient::Linear(plate_grad)));
            }
            let chassis_rim = if architectural {
                Color::from_rgba8(116, 190, 248, 0.58)
            } else if glass {
                glass_light(if minimal { 0.10 } else { 0.17 })
            } else if minimal {
                Color::from_rgba8(106, 94, 124, 0.28)
            } else if firefly {
                Color::from_rgba8(106, 90, 124, 0.56)
            } else {
                Color::from_rgba8(68, 76, 86, 0.56)
            };
            frame.stroke(
                &chassis,
                Stroke::default()
                    .with_color(chassis_rim)
                    .with_width((1.05 * s_fac.sqrt()).clamp(0.9, 1.8)),
            );
            if !self.animate_lighting && !minimal {
                // Crisp anodized glass rim highlight + subtle studio sheen when lighting animation is Off
                let inner_rim = Path::rounded_rectangle(
                    Point::new(ch_x + 1.4, ch_y + 1.4),
                    Size::new((ch_w - 2.8).max(20.0), (ch_h - 2.8).max(20.0)),
                    iced::border::Radius::from((ch_rad - 1.0).max(1.0)),
                );
                frame.stroke(
                    &inner_rim,
                    Stroke::default()
                        .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.13))
                        .with_width(0.95),
                );
                let top_lip = gradient::Linear::new(
                    Point::new(ch_x + 12.0, ch_y + 1.5),
                    Point::new(ch_r - 12.0, ch_y + 1.5),
                )
                .add_stop(0.0, Color { a: 0.0, ..accent_hi })
                .add_stop(0.5, Color { a: 0.42, ..accent_hi })
                .add_stop(1.0, Color { a: 0.0, ..accent_hi });
                frame.stroke(
                    &Path::line(
                        Point::new(ch_x + 12.0, ch_y + 1.5),
                        Point::new(ch_r - 12.0, ch_y + 1.5),
                    ),
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(top_lip)),
                        width: 1.2,
                        ..Stroke::default()
                    },
                );
                // Soft subtle architectural highlight across motherboard & hardware silhouettes
                let glass_sheen = gradient::Linear::new(
                    Point::new(ch_x, ch_y),
                    Point::new(ch_x + ch_w * 0.55, ch_y + ch_h * 0.65),
                )
                .add_stop(0.0, Color::from_rgba(1.0, 1.0, 1.0, 0.055))
                .add_stop(0.45, Color::from_rgba(1.0, 1.0, 1.0, 0.015))
                .add_stop(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0));
                frame.fill(&chassis, Fill::from(Gradient::Linear(glass_sheen)));
            }

            if !minimal {
                let tick_len = (ch_w / 18.0).clamp(7.0, 22.0);
                let tick_col = if architectural {
                    Color::from_rgba8(144, 212, 255, 0.78)
                } else if glass {
                    glass_light(0.36)
                } else if firefly {
                    Color::from_rgba8(158, 140, 176, 0.66)
                } else {
                    Color::from_rgba8(124, 133, 142, 0.65)
                };
                let corners = [
                    (ch_x, ch_y, 1.0_f32, 1.0_f32),
                    (ch_x + ch_w, ch_y, -1.0, 1.0),
                    (ch_x, ch_y + ch_h, 1.0, -1.0),
                    (ch_x + ch_w, ch_y + ch_h, -1.0, -1.0),
                ];
                for (cx, cy, dx, dy) in corners {
                    let tick = Path::new(|b| {
                        b.move_to(Point::new(cx + dx * 5.0, cy + dy * (5.0 + tick_len)));
                        b.line_to(Point::new(cx + dx * 5.0, cy + dy * 5.0));
                        b.line_to(Point::new(cx + dx * (5.0 + tick_len), cy + dy * 5.0));
                    });
                    frame.stroke(
                        &tick,
                        Stroke::default()
                            .with_color(tick_col)
                            .with_width((1.1 * s_fac.sqrt()).clamp(0.9, 2.0)),
                    );
                }
            }

            // 5. Architectural PC Internals (Living & Architectural modes only)
            if let Some(layout) = self.pc_layout {
                draw_layout_hardware(frame, layout, Point::new(ox, oy), scale, line_tint, minimal);
            } else if !minimal {
                let hw_fill = if architectural {
                    Color::from_rgba8(20, 40, 68, 0.24)
                } else if glass {
                    glass_light(0.03)
                } else if firefly {
                    Color::from_rgba8(34, 28, 48, 0.44)
                } else {
                    Color::from_rgba8(22, 26, 32, 0.44)
                };
                let hw_stroke = if architectural {
                    Color::from_rgba8(116, 188, 246, 0.42)
                } else if glass {
                    glass_light(0.15)
                } else if firefly {
                    Color::from_rgba8(96, 82, 116, 0.38)
                } else {
                    Color::from_rgba8(64, 74, 86, 0.38)
                };
                let trace_col = if architectural {
                    Color::from_rgba8(126, 198, 255, 0.24)
                } else if glass {
                    glass_light(0.09)
                } else if firefly {
                    Color::from_rgba8(186, 166, 206, 0.15)
                } else {
                    Color::from_rgba8(130, 146, 162, 0.15)
                };

                // Glass etches hardware in faint light: scale the per-part accents down.
                let hw_tone = |a: f32| Color {
                    a: if glass { a * 0.38 } else { a },
                    ..hw_stroke
                };

                // Motherboard PCB tray
                let mb_tl = to_pt(0.24, 0.13);
                let mb_size = Size::new(stage_w * 0.50, stage_h * 0.59);
                let mb = Path::rounded_rectangle(
                    mb_tl,
                    mb_size,
                    iced::border::Radius::from(if architectural { 1.5 } else { 4.0 }),
                );
                frame.fill(&mb, hw_fill);
                frame.stroke(&mb, Stroke::default().with_color(hw_stroke).with_width(0.9));

                // Refined VRM heatsink block (top-left of motherboard) with milled cooling fins
                let vrm_tl = to_pt(0.26, 0.16);
                let vrm_w = stage_w * 0.056;
                let vrm_h = stage_h * 0.23;
                let vrm = Path::rounded_rectangle(
                    vrm_tl,
                    Size::new(vrm_w, vrm_h),
                    iced::border::Radius::from(2.0),
                );
                frame.fill(&vrm, hw_fill);
                frame.stroke(&vrm, Stroke::default().with_color(hw_stroke).with_width(0.85));
                for fin in 1..7 {
                    let fy = vrm_tl.y + vrm_h * (fin as f32 / 7.0);
                    frame.stroke(
                        &Path::line(
                            Point::new(vrm_tl.x + 2.0, fy),
                            Point::new(vrm_tl.x + vrm_w - 2.0, fy),
                        ),
                        Stroke::default()
                            .with_color(hw_tone(0.28))
                            .with_width(0.75),
                    );
                }

                // Top VRM heatsink bar above CPU socket
                let top_vrm = Path::rounded_rectangle(
                    to_pt(0.34, 0.155),
                    Size::new(stage_w * 0.22, stage_h * 0.042),
                    iced::border::Radius::from(2.0),
                );
                frame.fill(&top_vrm, hw_fill);
                frame.stroke(
                    &top_vrm,
                    Stroke::default().with_color(hw_stroke).with_width(0.8),
                );

                // 2 vertical RAM DIMM slots to the right of CPU block
                for i in 0..2 {
                    let rx = 0.595 + i as f32 * 0.022;
                    let dimm = Path::rounded_rectangle(
                        to_pt(rx, 0.19),
                        Size::new(stage_w * 0.013, stage_h * 0.25),
                        iced::border::Radius::from(1.5),
                    );
                    frame.fill(&dimm, hw_fill);
                    frame.stroke(
                        &dimm,
                        Stroke::default().with_color(hw_stroke).with_width(0.75),
                    );
                }

                // Static chamfered 45° motherboard PCB traces
                draw_pcb_trace_static(frame, &trace_a, trace_col, s_fac);
                draw_pcb_trace_static(frame, &trace_b, trace_col, s_fac);

                // CPU AIO waterblock housing + curved coolant hoses
                frame.fill(&Path::circle(aio_c, aio_r), hw_fill);
                frame.stroke(
                    &Path::circle(aio_c, aio_r),
                    Stroke::default()
                        .with_color(hw_stroke)
                        .with_width((1.2 * s_fac.sqrt()).clamp(0.95, 2.2)),
                );
                for dx in [-0.012_f32, 0.014_f32] {
                    let h0 = Point::new(
                        aio_c.x + aio_r * 0.55 + dx * stage_w,
                        aio_c.y - aio_r * 0.45,
                    );
                    let h1 = to_pt(0.58 + dx, 0.22);
                    let h2 = to_pt(0.66 + dx, 0.14);
                    let h3 = to_pt(0.61 + dx, 0.06);
                    let hose = Path::new(|b| {
                        b.move_to(h0);
                        b.bezier_curve_to(h1, h2, h3);
                    });
                    frame.stroke(
                        &hose,
                        Stroke::default()
                            .with_color(hw_tone(0.45))
                            .with_width(if architectural {
                                (2.0 * s_fac).clamp(1.3, 3.6)
                            } else {
                                (3.4 * s_fac).clamp(2.0, 6.2)
                            })
                            .with_line_cap(LineCap::Round),
                    );
                }

                // GPU shroud silhouette + angled ventilation slats
                let gpu = Path::rounded_rectangle(
                    gpu_tl,
                    Size::new(gpu_w, gpu_h),
                    iced::border::Radius::from(if architectural { 1.5 } else { 4.0 }),
                );
                frame.fill(&gpu, hw_fill);
                frame.stroke(&gpu, Stroke::default().with_color(hw_stroke).with_width(1.0));
                for i in 0..4 {
                    let sx = gpu_tl.x + gpu_w * (0.10 + i as f32 * 0.15);
                    let slat = Path::line(
                        Point::new(sx, gpu_tl.y + gpu_h * 0.24),
                        Point::new(sx + gpu_w * 0.055, gpu_tl.y + gpu_h * 0.76),
                    );
                    frame.stroke(
                        &slat,
                        Stroke::default()
                            .with_color(hw_tone(0.24))
                            .with_width(0.85),
                    );
                }

                // PSU bulkhead divider + slotted vents
                let psu_y = oy + stage_h * 0.765;
                frame.stroke(
                    &Path::line(
                        Point::new(ch_x + 8.0, psu_y),
                        Point::new(ch_x + ch_w * 0.78, psu_y),
                    ),
                    Stroke::default().with_color(hw_stroke).with_width(1.0),
                );
                for i in 0..7 {
                    let vx = ch_x + 18.0 + i as f32 * (ch_w * 0.055);
                    frame.stroke(
                        &Path::line(
                            Point::new(vx, psu_y + 7.0),
                            Point::new(vx + ch_w * 0.032, psu_y + 7.0),
                        ),
                        Stroke::default()
                            .with_color(hw_tone(0.26))
                            .with_width(1.6)
                            .with_line_cap(LineCap::Round),
                    );
                }
            }

            // 6. Static Zone Housings: Fan Wells/Shrouds, Keychron K2 HE Keycaps, Strip Backing Tracks
            let base_ring_col = if architectural {
                Color::from_rgba8(120, 192, 248, 0.50)
            } else if glass {
                glass_light(if minimal { 0.16 } else { 0.24 })
            } else if minimal {
                Color::from_rgba8(116, 102, 134, 0.34)
            } else if firefly {
                Color::from_rgba8(112, 96, 130, 0.46)
            } else {
                Color::from_rgba8(74, 82, 92, 0.46)
            };

            let ring_tone = |a: f32| Color {
                a: if glass { a * 0.45 } else { a },
                ..base_ring_col
            };
            for zone in self.frames {
                if !zone.enabled && !self.arrange_mode {
                    continue;
                }

                // Fan housings (static disc + shrouds; plus static blades if !spinning_fans)
                for &([cx, cy], r_norm) in zone.fan_rings.iter() {
                    let center = Point::new(ox + cx * scale, oy + cy * scale);
                    let r = (r_norm * scale).max(5.5);
                    let hub_r = r * 0.29;
                    let disc_col = if architectural {
                        Color::from_rgba8(10, 22, 38, 0.80)
                    } else if glass {
                        Color::from_rgba8(6, 5, 12, 0.62)
                    } else if firefly {
                        Color::from_rgba8(22, 18, 32, 0.88)
                    } else {
                        Color::from_rgba8(12, 16, 20, 0.88)
                    };
                    if glass && !minimal && !architectural {
                        // Static housing, recessed seat and the four mounting screws.
                        let half = r * 1.13;
                        let housing = Path::rounded_rectangle(
                            Point::new(center.x - half, center.y - half),
                            Size::new(half * 2.0, half * 2.0),
                            (half * 0.22).into(),
                        );
                        frame.fill(&housing, Color::from_rgba8(12, 14, 21, 0.94));
                        frame.stroke(&housing, Stroke::default().with_color(glass_light(0.15)));
                        if r >= 16.0 {
                            let screws = Path::new(|b| {
                                for x in [-0.93, 0.93] {
                                    for y in [-0.93, 0.93] {
                                        b.circle(
                                            Point::new(center.x + x * r, center.y + y * r),
                                            r * 0.043,
                                        );
                                    }
                                }
                            });
                            frame.fill(&screws, glass_light(0.35));
                        }
                    }
                    frame.fill(&Path::circle(center, r), disc_col);
                    if !minimal {
                        frame.fill(
                            &Path::circle(
                                Point::new(center.x - r * 0.14, center.y - r * 0.18),
                                r * 0.65,
                            ),
                            Color::from_rgba(1.0, 0.97, 1.0, 0.03),
                        );
                    }
                    if !eff_spinning_fans && !minimal {
                        draw_fan_blades(frame, center, r, 0.35, firefly, architectural, s_fac);
                    }
                    frame.stroke(
                        &Path::circle(center, r),
                        Stroke::default()
                            .with_color(base_ring_col)
                            .with_width((1.0 * s_fac.sqrt()).clamp(0.85, 1.9)),
                    );
                    if !minimal {
                        frame.stroke(
                            &Path::circle(center, r * 0.76),
                            Stroke::default()
                                .with_color(ring_tone(0.35))
                                .with_width((0.8 * s_fac.sqrt()).clamp(0.7, 1.4)),
                        );
                    }
                    if !eff_spinning_fans {
                        frame.fill(
                            &Path::circle(center, hub_r),
                            if firefly {
                                Color::from_rgb8(26, 22, 37)
                            } else {
                                Color::from_rgb8(20, 24, 30)
                            },
                        );
                        frame.stroke(
                            &Path::circle(center, hub_r),
                            Stroke::default()
                                .with_color(base_ring_col)
                                .with_width((0.9 * s_fac.sqrt()).clamp(0.75, 1.6)),
                        );
                    }
                }

                // Keychron K2 HE / Matrix keyboard frame + individual keycaps (cached!)
                if let ZoneLayout::Matrix {
                    rows,
                    cols,
                    x,
                    y,
                    angle,
                    length,
                    ..
                } = &zone.layout
                {
                    let r_cnt = (*rows).max(1) as f32;
                    let c_cnt = (*cols).max(1) as f32;
                    let w = *length;
                    let h = w * r_cnt / c_cnt;
                    let pad_c = 0.024;
                    let hw = w * 0.5 + pad_c;
                    let hh = h * 0.5 + pad_c;
                    let rad = angle.to_radians();
                    let (ca, sa) = (rad.cos(), rad.sin());
                    let mat_corners = [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)];
                    let mat_path = Path::new(|b| {
                        for (i, &(lx, ly)) in mat_corners.iter().enumerate() {
                            let gx = *x + ca * lx - sa * ly;
                            let gy = *y + sa * lx + ca * ly;
                            let sp = Point::new(ox + gx * scale, oy + gy * scale);
                            if i == 0 {
                                b.move_to(sp);
                            } else {
                                b.line_to(sp);
                            }
                        }
                        b.close();
                    });
                    frame.fill(
                        &mat_path,
                        if architectural {
                            Color::from_rgba8(10, 22, 38, 0.90)
                        } else if glass {
                            Color::from_rgba8(6, 5, 12, 0.66)
                        } else if firefly {
                            Color::from_rgba8(20, 17, 30, 0.92)
                        } else {
                            Color::from_rgba8(14, 17, 22, 0.92)
                        },
                    );
                    frame.stroke(
                        &mat_path,
                        Stroke::default()
                            .with_color(base_ring_col)
                            .with_width((1.1 * s_fac.sqrt()).clamp(0.9, 2.0)),
                    );
                    let cell_w = ((w / c_cnt) * scale * 0.78).clamp(0.9, 20.0);
                    let cell_h = ((h / r_cnt) * scale * 0.78).clamp(0.9, 20.0);
                    let cap_stroke = ring_tone(0.35);
                    for pos in zone.canvas_pos.iter() {
                        let pt = Point::new(ox + pos[0] * scale, oy + pos[1] * scale);
                        let cap = Path::rounded_rectangle(
                            Point::new(pt.x - cell_w * 0.5, pt.y - cell_h * 0.5),
                            Size::new(cell_w, cell_h),
                            iced::border::Radius::from((1.5 * s_fac.sqrt()).clamp(1.0, 3.0)),
                        );
                        frame.fill(
                            &cap,
                            if glass {
                                glass_light(0.05)
                            } else {
                                Color::from_rgba8(32, 28, 44, 0.65)
                            },
                        );
                        frame.stroke(
                            &cap,
                            Stroke::default().with_color(cap_stroke).with_width(0.6),
                        );
                    }
                } else {
                    if let ZoneLayout::Strip { .. } = &zone.layout {
                        if zone.canvas_pos.len() >= 2 {
                            let track = Path::new(|b| {
                                for (i, pos) in zone.canvas_pos.iter().enumerate() {
                                    let pt = Point::new(ox + pos[0] * scale, oy + pos[1] * scale);
                                    if i == 0 {
                                        b.move_to(pt);
                                    } else {
                                        b.line_to(pt);
                                    }
                                }
                            });
                            frame.stroke(
                                &track,
                                Stroke::default()
                                    .with_color(if glass {
                                        glass_light(0.07)
                                    } else if firefly {
                                        Color::from_rgba8(48, 40, 62, 0.75)
                                    } else {
                                        Color::from_rgba8(36, 42, 48, 0.75)
                                    })
                                    .with_width((5.2 * s_fac).clamp(3.2, 10.5))
                                    .with_line_cap(LineCap::Round)
                                    .with_line_join(LineJoin::Round),
                            );
                        } else if let Some(&pt0) = zone.canvas_pos.first() {
                            let pt = Point::new(ox + pt0[0] * scale, oy + pt0[1] * scale);
                            frame.fill(
                                &Path::circle(pt, (5.2 * s_fac).clamp(3.2, 10.5)),
                                if glass {
                                    glass_light(0.08)
                                } else if firefly {
                                    Color::from_rgba8(44, 36, 58, 0.85)
                                } else {
                                    Color::from_rgba8(36, 42, 48, 0.85)
                                },
                            );
                        }
                    }

                    // Subtle dormant dark LED sockets on fan rings & strips when lighting animation is Off
                    if !self.animate_lighting {
                        let sock_r = (scale * 0.0125).clamp(1.8, 6.2);
                        let sock_fill = if glass {
                            Color::from_rgba8(14, 12, 22, 0.80)
                        } else if firefly {
                            Color::from_rgba8(34, 28, 46, 0.86)
                        } else {
                            Color::from_rgba8(22, 26, 32, 0.86)
                        };
                        let sock_rim = ring_tone(0.34);
                        for pos in zone.canvas_pos.iter() {
                            let pt = Point::new(ox + pos[0] * scale, oy + pos[1] * scale);
                            frame.fill(&Path::circle(pt, sock_r), sock_fill);
                            frame.stroke(
                                &Path::circle(pt, sock_r),
                                Stroke::default().with_color(sock_rim).with_width(0.65),
                            );
                        }
                    }
                }
            }
        });

        // =========================================================================
        // LAYER 2+ (DYNAMIC + SPLIT CACHED OVERLAYS): Ambient wash & bounce light,
        // PCB pulses, airflow ribbons, spinning blades, volumetric LEDs, plus
        // independently cached zone callout pills/text, AIO OLED/GPU temp/eyebrow
        // displays, and Hover Zone X-Ray tooltip!
        // =========================================================================
        let hovered_pos = cursor.position_in(bounds);
        let hovered_idx = hovered_pos.and_then(|hp| {
            if self.arrange_mode && state.dragging.is_some() {
                None
            } else {
                hit_test_zone_cached(self.frames, &topo.zones, self.arrange_mode, scale, hp)
                    .and_then(|hz| {
                        self.frames
                            .iter()
                            .position(|z| std::ptr::eq(z, hz))
                    })
            }
        });
        let hovered_zone = hovered_idx.map(|i| &self.frames[i]);

        if !self.animate_lighting {
            let hover_swatch = hovered_zone.map(|hz| hover_swatch_color(self.lights_on, hz, p));
            let hovered_aabb = hovered_idx.and_then(|i| topo.zones[i].screen_aabb);
            let overlay_key = static_overlay_hash(
                self,
                bounds,
                show_board_temps,
                aio_c,
                aio_r,
                hovered_zone,
                hovered_pos,
                hovered_aabb,
                hover_swatch,
            );
            if state.board_overlay_key.get() != overlay_key {
                state.board_overlay_cache.clear();
                state.board_overlay_key.set(overlay_key);
            }
            let overlay_geom = state.board_overlay_cache.draw(renderer, bounds.size(), |frame| {
                if show_board_temps {
                    draw_board_temp_displays(
                        frame,
                        p,
                        firefly,
                        accent,
                        aio_c,
                        aio_r,
                        gpu_tl,
                        gpu_w,
                        gpu_h,
                        s_fac,
                        self.temp_unit,
                        self.cpu_temp,
                        self.gpu_temp,
                        self.ambient_bloom,
                    );
                }
                if let (Some(h_idx), Some(hpos)) = (hovered_idx, hovered_pos) {
                    let hz = &self.frames[h_idx];
                    let swatch_col = hover_swatch.unwrap_or_else(|| rgb(p.ink_3));
                    draw_hover_zone_outline_aabb(frame, hovered_aabb, accent);
                    draw_hover_zone_tooltip(
                        frame,
                        bounds,
                        hz,
                        hpos,
                        None,
                        swatch_col,
                        p,
                        firefly,
                        accent,
                    );
                }
            });
            return vec![static_geom, overlay_geom];
        }

        let mut layers: Vec<Geometry> = Vec::with_capacity(6);
        layers.push(static_geom);

        let mut dynamic_frame = Frame::new(renderer, bounds.size());
        let frame = &mut dynamic_frame;
        let architectural = self.rig_style == RigStyle::Architectural;
        let minimal = self.rig_style == RigStyle::Minimal;

        // 1. Volumetric interior ambient wash + colored bounce light on case frame
        let amb = Color::from_rgb8(
            self.ambient_rgb[0],
            self.ambient_rgb[1],
            self.ambient_rgb[2],
        );
        let amb_lum =
            (self.ambient_rgb[0] as f32 + self.ambient_rgb[1] as f32 + self.ambient_rgb[2] as f32)
                / (3.0 * 255.0);
        if !contact && self.lights_on && self.ambient_bloom && amb_lum > 0.03 {

            // Sample actual left-wing & right-wing active zone colors using cached world_center_x
            let mut left_spill = amb;
            let mut right_spill = amb;
            let (mut l_cnt, mut r_cnt) = (0.0_f32, 0.0_f32);
            let (mut lr, mut lg, mut lb) = (0.0_f32, 0.0_f32, 0.0_f32);
            let (mut rr, mut rg, mut rb) = (0.0_f32, 0.0_f32, 0.0_f32);
            for (z, tz) in self.frames.iter().zip(topo.zones.iter()) {
                if !z.enabled || z.colors.is_empty() {
                    continue;
                }
                let zx = tz.world_center_x;
                if zx < CANVAS_W * 0.42 {
                    let zc = zone_average_color(z);
                    lr += zc.r;
                    lg += zc.g;
                    lb += zc.b;
                    l_cnt += 1.0;
                } else if zx > CANVAS_W * 0.62 {
                    let zc = zone_average_color(z);
                    rr += zc.r;
                    rg += zc.g;
                    rb += zc.b;
                    r_cnt += 1.0;
                }
            }
            if l_cnt > 0.0 {
                left_spill = Color::from_rgb(lr / l_cnt, lg / l_cnt, lb / l_cnt);
            }
            if r_cnt > 0.0 {
                right_spill = Color::from_rgb(rr / r_cnt, rg / r_cnt, rb / r_cnt);
            }

            // A single colour wash replaces five stacks of translucent discs.
            // The light fades at the edges even on very wide theater stages.
            let intensity = amb_lum.sqrt();
            let wash = gradient::Linear::new(Point::ORIGIN, Point::new(bounds.width, 0.0))
                .add_stop(
                    0.0,
                    Color {
                        a: 0.0,
                        ..left_spill
                    },
                )
                .add_stop(
                    0.19,
                    Color {
                        a: 0.16 * intensity,
                        ..left_spill
                    },
                )
                .add_stop(
                    0.50,
                    Color {
                        a: 0.06 * intensity,
                        ..amb
                    },
                )
                .add_stop(
                    0.81,
                    Color {
                        a: 0.16 * intensity,
                        ..right_spill
                    },
                )
                .add_stop(
                    1.0,
                    Color {
                        a: 0.0,
                        ..right_spill
                    },
                );
            let screen = Path::rounded_rectangle(
                Point::ORIGIN,
                bounds.size(),
                (if p.square_corners {
                    0.0
                } else if glass {
                    14.0
                } else {
                    11.0
                })
                .into(),
            );
            frame.fill(&screen, Fill::from(Gradient::Linear(wash)));

            // Soft colored bounce light catching the inner metallic rim of the chassis frame
            let bounce_rect = Path::rounded_rectangle(
                Point::new(ch_x + 1.0, ch_y + 1.0),
                Size::new((ch_w - 2.0).max(20.0), (ch_h - 2.0).max(20.0)),
                iced::border::Radius::from(ch_rad),
            );
            frame.stroke(
                &bounce_rect,
                Stroke::default()
                    .with_color(Color {
                        a: (0.28 * amb_lum.sqrt()).clamp(0.06, 0.30),
                        ..amb
                    })
                    .with_width((2.2 * s_fac.sqrt()).clamp(1.6, 3.4)),
            );
        } else if firefly && !minimal && !architectural && self.ambient_bloom {
            fill_radial_bloom(
                frame,
                to_pt(0.50, 0.55),
                stage_w * 0.44,
                Color::from_rgb8(98, 72, 114),
                0.075,
                3,
            );
        }

        // 2. Dynamic Living Internals: PCB trace pulses & AIO coolant glints
        // (AIO LCD pump screen & GPU temp badge are drawn AFTER airflow ribbons & LEDs for clean Z-order!)
        if !contact && self.rig_style == RigStyle::Living && has_case {
            let pulse_a = if firefly {
                Color::from_rgb8(165, 222, 206) // mint
            } else {
                accent_hi
            };
            let pulse_b = accent;

            draw_pcb_trace_pulse(frame, &trace_a, pulse_a, self.anim_t * 0.22 + 0.15, s_fac);
            draw_pcb_trace_pulse(frame, &trace_b, pulse_b, self.anim_t * 0.18 + 0.62, s_fac);

            // Faint coolant flow glint along curved AIO hoses
            for (idx, dx) in [-0.012_f32, 0.014_f32].iter().enumerate().filter(|_| self.pc_layout.is_none()) {
                let h0 = Point::new(
                    aio_c.x + aio_r * 0.55 + dx * stage_w,
                    aio_c.y - aio_r * 0.45,
                );
                let h1 = to_pt(0.58 + dx, 0.22);
                let h2 = to_pt(0.66 + dx, 0.14);
                let h3 = to_pt(0.61 + dx, 0.06);
                let cu = (self.anim_t * 0.26 + idx as f32 * 0.45).fract();
                let glint = cubic_point(h0, h1, h2, h3, cu);
                frame.fill(
                    &Path::circle(glint, (1.5 * s_fac).clamp(1.1, 3.0)),
                    Color {
                        a: 0.38 * (cu * PI).sin(),
                        ..pulse_a
                    },
                );
            }
        }

        // 3. Animated Airflow & Thermal Ribbons (pre-built bezier paths + gradient polyline pulses)
        if self.airflow_lines
            && has_case
            && self.fan_duty > 0
            && !minimal
            && let Some(curves) = &topo.airflow_curves
        {
            let flow_tint = self
                .cpu_temp
                .into_iter()
                .chain(self.gpu_temp)
                .filter(|value| value.is_finite())
                .reduce(f32::max)
                .map_or(accent_hi, |c| thermal_color_for_temp(c, firefly));
            let flow_speed = 0.22 + (self.fan_duty as f32 / 100.0) * 0.78;
            let secondary_ribbon_tint = if firefly && !architectural {
                accent
            } else {
                mix_color(flow_tint, accent_hi, 0.35)
            };
            let specs = [
                (flow_tint, flow_speed, 0.05_f32),
                (secondary_ribbon_tint, flow_speed * 0.94, 0.34),
                (flow_tint, flow_speed * 0.86, 0.67),
                (
                    mix_color(flow_tint, secondary_ribbon_tint, 0.45),
                    flow_speed * 0.78,
                    0.22,
                ),
            ];
            for ((pts, path), (tint, spd, seed)) in curves.iter().zip(specs) {
                if contact {
                    studio::stream(frame, path, pts, tint, self.anim_t*spd + seed);
                    continue;
                }
                draw_airflow_ribbon_cached(
                    frame,
                    pts,
                    path,
                    tint,
                    self.anim_t,
                    spd,
                    seed,
                    architectural,
                    s_fac,
                );
            }
        }

        // 4. Spinning 7-blade fans (1 shared sin_cos + 2 batched paths/fan) + selected/override accents
        let blade_theta = if self.fan_duty == 0 {
            0.0
        } else {
            self.anim_t * (1.2 + (self.fan_duty as f32 / 100.0) * 9.5)
        };
        let (blade_sin, blade_cos) = blade_theta.sin_cos();
        for (z_idx, (zone, tz)) in self.frames.iter().zip(topo.zones.iter()).enumerate() {
            if !zone.enabled && !self.arrange_mode {
                continue;
            }
            let is_selected = self.selected_zone == Some(zone.zone_id.as_str());
            let is_hovered = hovered_idx == Some(z_idx);
            let has_override = self.zone_overrides.contains_key(&zone.zone_id);

            let ring_accent = if is_selected || is_hovered {
                Some(Color {
                    a: if is_selected { 0.92 } else { 0.78 },
                    ..accent_hi
                })
            } else if has_override {
                Some(Color { a: 0.62, ..accent })
            } else {
                None
            };

            for ring in &tz.fan_rings {
                let center = ring.center;
                let r = ring.r.max(5.5);
                let hub_r = r * 0.29;
                if eff_spinning_fans && !minimal {
                    draw_fan_blades_sc(
                        frame,
                        center,
                        r,
                        blade_sin,
                        blade_cos,
                        firefly,
                        architectural,
                        s_fac,
                    );
                    // Re-draw clean motor hub on top of spinning blades
                    frame.fill(
                        &Path::circle(center, hub_r),
                        if firefly {
                            Color::from_rgb8(26, 22, 37)
                        } else {
                            Color::from_rgb8(20, 24, 30)
                        },
                    );
                    frame.stroke(
                        &Path::circle(center, hub_r),
                        Stroke::default()
                            .with_color(
                                ring_accent
                                    .unwrap_or_else(|| Color::from_rgba8(110, 94, 128, 0.45)),
                            )
                            .with_width((0.9 * s_fac.sqrt()).clamp(0.75, 1.6)),
                    );
                }
                if let Some(rc) = ring_accent {
                    frame.stroke(
                        &Path::circle(center, r),
                        Stroke::default()
                            .with_color(rc)
                            .with_width(
                                (if is_selected { 1.8 } else { 1.4 }) * s_fac.sqrt(),
                            ),
                    );
                }
            }

            if let Some(rc) = ring_accent
                && matches!(zone.layout, ZoneLayout::Strip { .. })
                && !tz.strip_chains.is_empty()
            {
                let stroke = Stroke::default()
                    .with_color(Color { a: 0.45, ..rc })
                    .with_width((7.5 * s_fac).clamp(4.6, 13.5))
                    .with_line_cap(LineCap::Round)
                    .with_line_join(LineJoin::Round);
                for chain in &tz.strip_chains {
                    frame.stroke(&chain.line_path, stroke);
                }
            }
        }

        // 5. Volumetric LED Bloom & Crisp Hot Cores using cached screen-space topology
        let mut active_zones = 0usize;
        let mut total_leds = 0usize;

        for (z_idx, (zone, tz)) in self.frames.iter().zip(topo.zones.iter()).enumerate() {
            if !zone.enabled && !self.arrange_mode {
                continue;
            }
            if zone.enabled {
                active_zones += 1;
                total_leds += zone.colors.len();
            }
            let is_selected = self.selected_zone == Some(zone.zone_id.as_str());
            let is_hovered = hovered_idx == Some(z_idx);
            let is_matrix = tz.is_matrix;
            let led_r = tz.led_r;
            let dense = tz.dense;
            let lit = self.lights_on && zone.enabled;

            // Diffused light first (cached tubes along strips, cached arcs around fan rings)
            let point_lights = contact && !is_matrix && tz.screen_pts.len() <= 160;
            if lit && !point_lights {
                match zone.layout {
                    ZoneLayout::Fans { .. } => draw_fan_ring_light_cached(
                        frame,
                        &tz.fan_rings,
                        &zone.colors,
                        led_r,
                        self.ambient_bloom,
                    ),
                    ZoneLayout::Strip { .. } => draw_strip_light_cached(
                        frame,
                        &tz.strip_chains,
                        &zone.colors,
                        led_r,
                        self.ambient_bloom,
                    ),
                    ZoneLayout::Matrix { .. } => {}
                }
            }

            let count = tz.screen_pts.len().min(zone.colors.len());
            if !lit {
                // Dormant unlit LEDs/keys: batch the whole zone into ONE Path fill!
                let off_col = if firefly {
                    Color::from_rgb8(42, 36, 54)
                } else {
                    Color::from_rgb8(27, 30, 35)
                };
                if count > 0 {
                    let s = led_r * 1.9;
                    let half = s * 0.5;
                    let off_path = Path::new(|b| {
                        if is_matrix {
                            if led_r <= 2.5 {
                                for &pt in &tz.screen_pts[..count] {
                                    b.rectangle(Point::new(pt.x - half, pt.y - half), Size::new(s, s));
                                }
                            } else {
                                let rad = iced::border::Radius::from(1.2);
                                for &pt in &tz.screen_pts[..count] {
                                    b.rounded_rectangle(
                                        Point::new(pt.x - half, pt.y - half),
                                        Size::new(s, s),
                                        rad,
                                    );
                                }
                            }
                        } else {
                            for &pt in &tz.screen_pts[..count] {
                                b.circle(pt, led_r);
                            }
                        }
                    });
                    frame.fill(&off_path, off_col);
                }
            } else if point_lights {
                studio::emit(frame,tz,&zone.colors,self.ambient_bloom);
            } else if is_matrix && count > 0 {
                // Uniform-color matrix fast path (e.g. Solid/Breathing/Cycle on 84-key K2 HE):
                // 4 batched Paths total instead of 420+ individual paths!
                let first = zone.colors[0];
                let uniform = zone.colors[..count].iter().all(|&c| c == first);
                let s = led_r * 1.9;
                let half = s * 0.5;
                let spread = if self.ambient_bloom { 2.6 } else { 1.9 };
                let bloom_peak = if self.ambient_bloom { 0.30 } else { 0.22 };

                if uniform {
                    let c = Color::from_rgb8(first[0], first[1], first[2]);
                    let k = led_glow_level(first);
                    let lum = (first[0] as f32 + first[1] as f32 + first[2] as f32) / (3.0 * 255.0);
                    if k > 0.02 {
                        let outer_bloom = Path::new(|b| {
                            let r = led_r * spread * 0.92;
                            for &pt in &tz.screen_pts[..count] {
                                b.circle(pt, r);
                            }
                        });
                        frame.fill(
                            &outer_bloom,
                            Color {
                                a: bloom_peak * 0.38 * k,
                                ..c
                            },
                        );
                        let inner_bloom = Path::new(|b| {
                            let r = led_r * spread * 0.52;
                            for &pt in &tz.screen_pts[..count] {
                                b.circle(pt, r);
                            }
                        });
                        frame.fill(
                            &inner_bloom,
                            Color {
                                a: bloom_peak * 0.55 * k,
                                ..c
                            },
                        );
                    }
                    let caps = Path::new(|b| {
                        if led_r <= 2.5 {
                            for &pt in &tz.screen_pts[..count] {
                                b.rectangle(Point::new(pt.x - half, pt.y - half), Size::new(s, s));
                            }
                        } else {
                            let rad = iced::border::Radius::from(1.2);
                            for &pt in &tz.screen_pts[..count] {
                                b.rounded_rectangle(
                                    Point::new(pt.x - half, pt.y - half),
                                    Size::new(s, s),
                                    rad,
                                );
                            }
                        }
                    });
                    frame.fill(&caps, c);
                    if lum > 0.12 {
                        let hot = mix_color(c, Color::WHITE, 0.36 * lum);
                        let dots = Path::new(|b| {
                            let r = led_r * 0.55;
                            for &pt in &tz.screen_pts[..count] {
                                b.circle(pt, r);
                            }
                        });
                        frame.fill(&dots, hot);
                    }
                } else {
                    // Per-key varying colors: 1 soft glow circle per key instead of 3-ring bloom,
                    // and fast quad fill_rectangle when keycaps are tiny (led_r <= 2.5).
                    let single_bloom_r = led_r * spread * 0.78;
                    let single_bloom_a = if self.ambient_bloom { 0.24 } else { 0.18 };
                    let key_rad = iced::border::Radius::from(1.2);
                    for (&pt, &rgb_arr) in tz.screen_pts[..count].iter().zip(&zone.colors[..count]) {
                        let c = Color::from_rgb8(rgb_arr[0], rgb_arr[1], rgb_arr[2]);
                        let k = led_glow_level(rgb_arr);
                        let lum =
                            (rgb_arr[0] as f32 + rgb_arr[1] as f32 + rgb_arr[2] as f32) / (3.0 * 255.0);
                        if k > 0.02 {
                            frame.fill(
                                &Path::circle(pt, single_bloom_r),
                                Color {
                                    a: single_bloom_a * k,
                                    ..c
                                },
                            );
                        }
                        if led_r <= 2.5 {
                            frame.fill_rectangle(
                                Point::new(pt.x - half, pt.y - half),
                                Size::new(s, s),
                                c,
                            );
                        } else {
                            let key_led = Path::rounded_rectangle(
                                Point::new(pt.x - half, pt.y - half),
                                Size::new(s, s),
                                key_rad,
                            );
                            frame.fill(&key_led, c);
                        }
                        if lum > 0.12 {
                            let hot = mix_color(c, Color::WHITE, 0.36 * lum);
                            frame.fill(&Path::circle(pt, led_r * 0.55), hot);
                        }
                    }
                }
            } else if !(glass
                && self.rig_style == RigStyle::Living
                && !self.arrange_mode
                && tz.all_leds_on_rings)
            {
                // A full diffuser already interpolates every LED. Keep the
                // individual beads for arrangement and incomplete layouts.
                for (&pt, &rgb_arr) in tz.screen_pts[..count].iter().zip(&zone.colors[..count]) {
                    let k = led_glow_level(rgb_arr);
                    if k <= 0.02 {
                        continue;
                    }
                    let c = Color::from_rgb8(rgb_arr[0], rgb_arr[1], rgb_arr[2]);
                    if !dense {
                        let spread = if self.ambient_bloom { 5.0 } else { 3.8 };
                        let peak = if self.ambient_bloom { 0.26 } else { 0.28 };
                        fill_radial_bloom(frame, pt, led_r * spread, c, peak * k, 4);
                    }
                    if k > 0.06 {
                        let hot = mix_color(c, Color::WHITE, 0.50 * k);
                        if dense {
                            frame.fill(
                                &Path::circle(pt, led_r * 0.42),
                                Color { a: 0.55 * k, ..hot },
                            );
                        } else {
                            let bead_a = (k * 2.4).min(1.0);
                            frame.fill(&Path::circle(pt, led_r * 0.82), Color { a: bead_a, ..c });
                            if k > 0.10 {
                                frame.fill(&Path::circle(pt, led_r * 0.48), Color { a: bead_a, ..hot });
                            }
                        }
                    }
                }
            }

            // Selected or Hovered zone outline (uses cached screen AABB!)
            if is_selected
                && let Some((bx0, by0, bx1, by1)) = tz.screen_aabb
            {
                let pad = 8.0;
                let rx = bx0 - pad;
                let ry = by0 - pad;
                let rw = (bx1 - bx0) + pad * 2.0;
                let rh = (by1 - by0) + pad * 2.0;
                let sel_rect = Path::rounded_rectangle(
                    Point::new(rx, ry),
                    Size::new(rw.max(16.0), rh.max(16.0)),
                    iced::border::Radius::from(6.0),
                );
                let pulse = 0.65 + 0.30 * (self.anim_t * 3.2).sin();
                frame.stroke(
                    &sel_rect,
                    Stroke {
                        style: canvas::Style::Solid(Color {
                            a: pulse,
                            ..accent_hi
                        }),
                        width: 1.5,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        line_dash: LineDash {
                            segments: &[5.0, 4.0],
                            offset: 0,
                        },
                    },
                );
            } else if is_hovered {
                draw_hover_zone_outline_aabb(frame, tz.screen_aabb, accent);
            }

            if self.arrange_mode
                && let Some(center) = zone_center(zone)
            {
                let h_pt = Point::new(ox + center[0] * scale, oy + center[1] * scale);
                frame.fill(&Path::circle(h_pt, 5.5), rgba(p.well, 0.92));
                frame.stroke(
                    &Path::circle(h_pt, 5.5),
                    Stroke::default()
                        .with_color(if is_selected { accent_hi } else { rgb(p.ink_3) })
                        .with_width(1.5),
                );
            }
        }

        layers.push(dynamic_frame.into_geometry());

        // 5a. De-duplicated, Zero-Overlap Zone Callout Pills + Crisp 1px Leader Lines
        // Leader lines, pill bodies, glass gradients, and `lbl.tag` text are cached in
        // `state.labels_geom_cache` (ZERO per-frame String clones or cosmic-text shaping!);
        // ONLY the tiny 2.5px live RGB swatch dot per pill refreshes dynamically.
        if self.show_labels || self.arrange_mode || self.selected_zone.is_some() {
            let hovered_id = hovered_zone.map(|hz| hz.zone_id.as_str());
            let labels_key = stage_labels_hash(
                self.frames,
                self.zone_overrides,
                self.selected_zone,
                hovered_id,
                self.show_labels,
                self.arrange_mode,
                ox,
                oy,
                scale,
                bounds,
                self.eyebrow.is_some(),
            );
            let mut cached = state.labels_cache.borrow_mut();
            if cached.key != Some(labels_key) {
                cached.labels = resolve_stage_labels(
                    self.frames,
                    self.zone_overrides,
                    self.selected_zone,
                    hovered_id,
                    self.show_labels,
                    self.arrange_mode,
                    ox,
                    oy,
                    scale,
                    bounds,
                    self.eyebrow.is_some(),
                );
                cached.key = Some(labels_key);
            }
            let resolved_labels = &cached.labels;

            let mut lg_hasher = DefaultHasher::new();
            labels_key.hash(&mut lg_hasher);
            p.ground.hash(&mut lg_hasher);
            p.raised.hash(&mut lg_hasher);
            p.ink_3.hash(&mut lg_hasher);
            p.brass.hash(&mut lg_hasher);
            p.brass_hi.hash(&mut lg_hasher);
            p.square_corners.hash(&mut lg_hasher);
            p.radius_panel.to_bits().hash(&mut lg_hasher);
            self.accent_override.hash(&mut lg_hasher);
            let lg_key = lg_hasher.finish();
            if state.labels_geom_key.get() != lg_key {
                state.labels_geom_cache.clear();
                state.labels_geom_key.set(lg_key);
            }

            let labels_geom = state
                .labels_geom_cache
                .draw(renderer, bounds.size(), |frame| {
                    // Draw all 1px leader lines & anchor pips first so callout pills sit cleanly above them
                    for lbl in resolved_labels {
                        let r = lbl.rect;
                        let attach_x = lbl.anchor.x.clamp(r.x + 5.0, r.x + r.width - 5.0);
                        let attach_y = lbl.anchor.y.clamp(r.y, r.y + r.height);
                        let dx = lbl.anchor.x - attach_x;
                        let dy = lbl.anchor.y - attach_y;
                        let dist = dx.hypot(dy);

                        if dist > 4.5 {
                            let leader_col =
                                if lbl.is_selected || lbl.is_hovered || lbl.has_override {
                                    Color {
                                        a: 0.76,
                                        ..accent_hi
                                    }
                                } else if firefly {
                                    Color::from_rgba8(204, 192, 224, 0.44)
                                } else {
                                    rgba(p.ink_3, 0.46)
                                };

                            let attach_pt = Point::new(attach_x, attach_y);
                            let path = if dx.abs() > 14.0 && dy.abs() > 8.0 {
                                let mid = Point::new(attach_x + dx * 0.45, attach_y);
                                Path::new(|b| {
                                    b.move_to(attach_pt);
                                    b.line_to(mid);
                                    b.line_to(lbl.anchor);
                                })
                            } else {
                                Path::line(attach_pt, lbl.anchor)
                            };
                            frame.stroke(
                                &path,
                                Stroke::default()
                                    .with_color(leader_col)
                                    .with_width(1.0)
                                    .with_line_cap(LineCap::Round)
                                    .with_line_join(LineJoin::Round),
                            );
                            frame.fill(
                                &Path::circle(lbl.anchor, 2.0),
                                Color {
                                    a: (leader_col.a * 1.25).min(0.90),
                                    ..leader_col
                                },
                            );
                        }
                    }

                    // Draw frosted hardware callout pills & static text
                    for lbl in resolved_labels {
                        let r = lbl.rect;
                        let pill_rad =
                            iced::border::Radius::from(if p.square_corners { 1.5 } else { 5.5 });
                        let highlighted = lbl.is_selected || lbl.is_hovered || lbl.has_override;

                        if glass {
                            glass_stage_pill(
                                frame,
                                r.position(),
                                r.size(),
                                r.height * 0.5,
                                if highlighted {
                                    Color { a: 0.78, ..accent }
                                } else {
                                    glass_light(0.16)
                                },
                            );
                            if lbl.is_selected {
                                frame.fill(
                                    &Path::rounded_rectangle(
                                        r.position(),
                                        r.size(),
                                        iced::border::Radius::from(r.height * 0.5),
                                    ),
                                    Color { a: 0.16, ..accent },
                                );
                            }
                        } else {
                            frame.fill(
                                &Path::rounded_rectangle(
                                    Point::new(r.x, r.y + 1.5),
                                    r.size(),
                                    pill_rad,
                                ),
                                Color::from_rgba(0.01, 0.01, 0.03, 0.48),
                            );

                            let pill_path = Path::rounded_rectangle(r.position(), r.size(), pill_rad);
                            let pill_bg = if lbl.is_selected {
                                if firefly {
                                    Color::from_rgba8(54, 42, 74, 0.95)
                                } else {
                                    rgba(p.raised, 0.95)
                                }
                            } else if firefly {
                                Color::from_rgba8(24, 19, 38, 0.88)
                            } else {
                                Color::from_rgba8(14, 17, 23, 0.88)
                            };
                            frame.fill(&pill_path, pill_bg);
                            frame.stroke(
                                &pill_path,
                                Stroke::default()
                                    .with_color(if highlighted {
                                        Color { a: 0.78, ..accent }
                                    } else {
                                        Color::from_rgba(1.0, 1.0, 1.0, 0.14)
                                    })
                                    .with_width(if lbl.is_selected { 1.15 } else { 0.9 }),
                            );
                        }

                        frame.fill_text(canvas::Text {
                            content: lbl.tag.clone(),
                            position: Point::new(r.x + 14.5, r.y + r.height * 0.5),
                            color: if highlighted {
                                accent_hi
                            } else if firefly {
                                Color::from_rgb8(232, 226, 240)
                            } else {
                                Color::from_rgb8(216, 222, 230)
                            },
                            size: iced::Pixels(10.2),
                            align_y: iced::alignment::Vertical::Center,
                            ..canvas::Text::default()
                        });
                    }
                });
            layers.push(labels_geom);

            // Live 2.5px RGB swatch dots drawn cheaply above the cached pill bodies
            if !resolved_labels.is_empty() {
                let mut dots_frame = Frame::new(renderer, bounds.size());
                for lbl in resolved_labels {
                    let r = lbl.rect;
                    let dot_c = if lbl.any_enabled {
                        label_live_swatch_color(lbl, self.frames, self.lights_on)
                    } else {
                        rgb(p.ink_3)
                    };
                    dots_frame.fill(
                        &Path::circle(Point::new(r.x + 8.0, r.y + r.height * 0.5), 2.5),
                        dot_c,
                    );
                }
                layers.push(dots_frame.into_geometry());
            }
        }

        // 5b + 8a (CACHED ~1 Hz): Living Mode AIO LCD Pump Screen, GPU Temp Micro-Badge, and
        // static Overview eyebrow text (`label` + `"{active_zones} zones · {total_leds} LEDs"`).
        if show_board_temps || self.eyebrow.is_some() {
            let mut oh = DefaultHasher::new();
            stage_board_overlay_hash(self, bounds, None, None).hash(&mut oh);
            true.hash(&mut oh);
            show_board_temps.hash(&mut oh);
            self.eyebrow.hash(&mut oh);
            active_zones.hash(&mut oh);
            total_leds.hash(&mut oh);
            ((aio_c.x * 2.0).round() as i32).hash(&mut oh);
            ((aio_c.y * 2.0).round() as i32).hash(&mut oh);
            ((aio_r * 2.0).round() as i32).hash(&mut oh);
            let overlay_key = oh.finish();
            if state.board_overlay_key.get() != overlay_key {
                state.board_overlay_cache.clear();
                state.board_overlay_key.set(overlay_key);
            }
            let overlay_geom = state
                .board_overlay_cache
                .draw(renderer, bounds.size(), |frame| {
                    if show_board_temps {
                        draw_board_temp_displays(
                            frame,
                            p,
                            firefly,
                            accent,
                            aio_c,
                            aio_r,
                            gpu_tl,
                            gpu_w,
                            gpu_h,
                            s_fac,
                            self.temp_unit,
                            self.cpu_temp,
                            self.gpu_temp,
                            self.ambient_bloom,
                        );
                    }
                    if let Some(label) = self.eyebrow {
                        frame.fill_text(canvas::Text {
                            content: label.to_string(),
                            position: Point::new(26.0, 9.0),
                            color: if firefly {
                                Color::from_rgb8(236, 226, 238)
                            } else {
                                Color::from_rgb8(225, 228, 232)
                            },
                            size: iced::Pixels(10.5),
                            ..canvas::Text::default()
                        });

                        let meta = format!(
                            "{} zone{} · {} LEDs",
                            active_zones,
                            if active_zones == 1 { "" } else { "s" },
                            total_leds
                        );
                        let meta_w = meta.len() as f32 * 5.8;
                        frame.fill_text(canvas::Text {
                            content: meta,
                            position: Point::new((bounds.width - meta_w - 14.0).max(120.0), 9.0),
                            color: if firefly {
                                Color::from_rgb8(186, 174, 198)
                            } else {
                                Color::from_rgb8(167, 175, 183)
                            },
                            size: iced::Pixels(10.5),
                            ..canvas::Text::default()
                        });
                    }
                });
            layers.push(overlay_geom);
        }

        // 6 + 8b. Tiny top dynamic HUD: Arrange Mode snap crosshairs & live eyebrow ambient dot
        let has_arrange_drag = self.arrange_mode && state.dragging.is_some();
        if has_arrange_drag || self.eyebrow.is_some() {
            let mut hud_frame = Frame::new(renderer, bounds.size());
            if self.arrange_mode
                && let Some((drag_id, ..)) = &state.dragging
                && let Some(dragged) = self.frames.iter().find(|z| &z.zone_id == drag_id)
                && let Some(dc) = zone_center(dragged)
            {
                let d_pt = Point::new(ox + dc[0] * scale, oy + dc[1] * scale);
                let guide_col = Color { a: 0.62, ..accent_hi };
                for other in self.frames {
                    if &other.zone_id == drag_id {
                        continue;
                    }
                    let Some(oc) = zone_center(other) else {
                        continue;
                    };
                    let o_pt = Point::new(ox + oc[0] * scale, oy + oc[1] * scale);

                    if (dc[0] - oc[0]).abs() <= 0.03 {
                        let gx = o_pt.x;
                        hud_frame.stroke(
                            &Path::line(
                                Point::new(gx, ch_y + 4.0),
                                Point::new(gx, ch_y + ch_h - 4.0),
                            ),
                            Stroke {
                                style: canvas::Style::Solid(guide_col),
                                width: 1.0,
                                line_dash: LineDash {
                                    segments: &[4.0, 4.0],
                                    offset: 0,
                                },
                                ..Stroke::default()
                            },
                        );
                        for pt in [Point::new(gx, d_pt.y), o_pt] {
                            hud_frame.fill(&Path::circle(pt, 3.0), accent_hi);
                        }
                    }

                    if (dc[1] - oc[1]).abs() <= 0.03 {
                        let gy = o_pt.y;
                        hud_frame.stroke(
                            &Path::line(
                                Point::new(ch_x + 4.0, gy),
                                Point::new(ch_x + ch_w - 4.0, gy),
                            ),
                            Stroke {
                                style: canvas::Style::Solid(guide_col),
                                width: 1.0,
                                line_dash: LineDash {
                                    segments: &[4.0, 4.0],
                                    offset: 0,
                                },
                                ..Stroke::default()
                            },
                        );
                        for pt in [Point::new(d_pt.x, gy), o_pt] {
                            hud_frame.fill(&Path::circle(pt, 3.0), accent_hi);
                        }
                    }
                }
            }

            if self.eyebrow.is_some() {
                let dot_pt = Point::new(16.0, 15.0);
                let dot_col = if self.lights_on && amb_lum > 0.14 {
                    mix_color(amb, Color::WHITE, 0.25)
                } else if firefly {
                    Color::from_rgb8(165, 222, 206)
                } else {
                    accent_hi
                };
                if self.lights_on && self.ambient_bloom {
                    fill_radial_bloom(&mut hud_frame, dot_pt, 7.5, dot_col, 0.42, 3);
                }
                hud_frame.fill(&Path::circle(dot_pt, 3.0), dot_col);
            }
            layers.push(hud_frame.into_geometry());
        }

        // The layout editor already shows numbered labels and a full inspector.
        // A floating tooltip there can cover neighbouring zones on small displays.
        if !self.arrange_mode && let (Some(hz), Some(hpos)) = (hovered_zone, hovered_pos) {
            let eff_label = self
                .zone_overrides
                .get(&hz.zone_id)
                .map(|ov| ov.effect.label())
                .unwrap_or_else(|| self.active_effect.label());
            let swatch_col = hover_swatch_color(self.lights_on, hz, p);
            let mut hh = DefaultHasher::new();
            ((bounds.width * 2.0).round() as i32).hash(&mut hh);
            ((bounds.height * 2.0).round() as i32).hash(&mut hh);
            hz.zone_id.hash(&mut hh);
            hz.zone_name.hash(&mut hh);
            hz.colors.len().hash(&mut hh);
            eff_label.hash(&mut hh);
            ((hpos.x / 4.0).round() as i32).hash(&mut hh);
            ((hpos.y / 4.0).round() as i32).hash(&mut hh);
            ((swatch_col.r * 32.0).round() as u8).hash(&mut hh);
            ((swatch_col.g * 32.0).round() as u8).hash(&mut hh);
            ((swatch_col.b * 32.0).round() as u8).hash(&mut hh);
            p.ground.hash(&mut hh);
            p.raised.hash(&mut hh);
            p.ink.hash(&mut hh);
            p.brass.hash(&mut hh);
            self.accent_override.hash(&mut hh);
            let h_key = hh.finish();
            if state.hover_key.get() != h_key {
                state.hover_cache.clear();
                state.hover_key.set(h_key);
            }
            let hover_geom = state.hover_cache.draw(renderer, bounds.size(), |frame| {
                draw_hover_zone_tooltip(
                    frame,
                    bounds,
                    hz,
                    hpos,
                    Some(eff_label),
                    swatch_col,
                    p,
                    firefly,
                    accent,
                );
            });
            layers.push(hover_geom);
        }

        layers
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if self.arrange_mode && state.dragging.is_some() {
            return mouse::Interaction::Grabbing;
        }
        if let Some(pos) = cursor.position_in(bounds) {
            if self.arrange_mode {
                return mouse::Interaction::Grab;
            }
            let (scale, ox, oy, _wb, wb_key) = cached_viewport(
                state,
                bounds,
                self.eyebrow.is_some(),
                self.show_labels,
                self.frames,
                self.arrange_mode,
            );
            let topo = ensure_stage_topo(&state.topo_cache, wb_key, self.frames, ox, oy, scale, self.pc_layout);
            if hit_test_zone_cached(self.frames, &topo.zones, self.arrange_mode, scale, pos)
                .is_some()
            {
                return mouse::Interaction::Pointer;
            }
        }
        mouse::Interaction::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn viewport_fills_mini_and_fullscreen_without_postage_stamp() {
        // Mini-Mode 430x404 (width-constrained)
        let mini = Rectangle::new(Point::ORIGIN, Size::new(430.0, 404.0));
        let (scale_m, _ox_m, _oy_m, wb_m) = viewport(mini, false, false, &[], false);
        let stage_w_m = (wb_m.2 - wb_m.0) * scale_m;
        let stage_h_m = (wb_m.3 - wb_m.1) * scale_m;
        assert!(stage_w_m >= mini.width * 0.88 && stage_w_m <= mini.width * 0.91);
        assert!(stage_h_m <= mini.height * 0.92 + 0.5);

        // Fullscreen hero 1600x520 (height-constrained, fills ~91% height)
        let full = Rectangle::new(Point::ORIGIN, Size::new(1600.0, 520.0));
        let (scale_f, _ox_f, _oy_f, wb_f) = viewport(full, true, false, &[], false);
        let stage_h_f = (wb_f.3 - wb_f.1) * scale_f;
        assert!(stage_h_f >= full.height * 0.88 && stage_h_f <= full.height * 0.92 + 0.5);
        assert!(rig_scale_factor(scale_f) > rig_scale_factor(scale_m));
    }

    #[test]
    fn stage_labels_deduplicate_subzones_and_never_overlap() {
        let mk_strip = |id: &str, name: &str, x: f32, y: f32| ZoneFrame {
            zone_id: id.to_string(),
            zone_name: name.to_string(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 8,
                x,
                y,
                angle: 0.0,
                length: 0.4,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[x - 0.1, y], [x + 0.1, y]]),
            fan_rings: Arc::new(vec![]),
            colors: vec![[255, 160, 90], [165, 222, 206]],
        };

        // Mirrors the user's real 12-zone rig including colliding ARGB headers + 4 RTX 5080 subzones
        let frames = vec![
            mk_strip("argb1", "CPU cooler ring", 0.92, 0.10),
            mk_strip("board", "Motherboard", 0.92, 0.27),
            mk_strip("argb2", "ARGB header 2", 0.98, 0.47),
            mk_strip("argb3", "ARGB header 3", 1.00, 0.54),
            mk_strip("gpu0", "RTX 5080 Gaming OC: Right fan", 0.718, 0.66),
            mk_strip("gpu1", "RTX 5080 Gaming OC: Left fan", 0.872, 0.66),
            mk_strip("gpu2", "RTX 5080 Gaming OC: Center fan", 1.027, 0.66),
            mk_strip("gpu3", "RTX 5080 Gaming OC: Side", 1.182, 0.66),
            mk_strip("bot", "Bottom F420 RGB", 0.80, 0.85),
            mk_strip("front", "Front F420 RGB", 0.18, 0.50),
            mk_strip("rear", "Rear F120 RGB Core (case version)", 1.42, 0.27),
            mk_strip("kbd", "K2 HE", 1.48, 0.84),
        ];
        let overrides = BTreeMap::new();

        for (w, h) in [(1200.0_f32, 300.0_f32), (640.0, 240.0)] {
            let bounds = Rectangle::new(Point::ORIGIN, Size::new(w, h));
            let (scale, ox, oy, _wb) = viewport(bounds, false, true, &frames, false);
            let resolved = resolve_stage_labels(
                &frames,
                &overrides,
                None,
                None,
                true,
                false,
                ox,
                oy,
                scale,
                bounds,
                false,
            );

            // 12 zones with 4 GPU subzones -> exactly 9 unique non-empty labels!
            assert_eq!(resolved.len(), 9);
            assert_eq!(
                resolved
                    .iter()
                    .filter(|l| l.tag == "RTX 5080 Gaming OC")
                    .count(),
                1
            );

            // Verify zero pairwise bounding-box overlaps (and >= 21.5px vertical pitch when horizontally overlapping)
            for i in 0..resolved.len() {
                for j in (i + 1)..resolved.len() {
                    let a = resolved[i].rect;
                    let b = resolved[j].rect;
                    let horiz_overlap = a.x < b.x + b.width && b.x < a.x + a.width;
                    let vert_overlap = a.y < b.y + b.height && b.y < a.y + a.height;
                    assert!(
                        !(horiz_overlap && vert_overlap),
                        "Labels '{}' ({:?}) and '{}' ({:?}) overlapped at {w}x{h}!",
                        resolved[i].tag,
                        a,
                        resolved[j].tag,
                        b
                    );
                    if horiz_overlap {
                        assert!(
                            (a.y - b.y).abs() >= 21.0,
                            "Vertically stacked labels '{}' and '{}' closer than 22px pitch: dy={}",
                            resolved[i].tag,
                            resolved[j].tag,
                            (a.y - b.y).abs()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn stage_labels_hash_tracks_selection_and_live_swatch_updates() {
        let mut frames = vec![ZoneFrame {
            zone_id: "front".to_string(),
            zone_name: "Front F420 RGB".to_string(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 2,
                x: 0.2,
                y: 0.5,
                angle: 0.0,
                length: 0.3,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[0.2, 0.4], [0.2, 0.6]]),
            fan_rings: Arc::new(vec![]),
            colors: vec![[255, 0, 0], [255, 0, 0]],
        }];
        let overrides = BTreeMap::new();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(800.0, 280.0));
        let (scale, ox, oy, _) = viewport(bounds, false, true, &frames, false);
        let k1 = stage_labels_hash(
            &frames, &overrides, None, None, true, false, ox, oy, scale, bounds, false,
        );
        let k2 = stage_labels_hash(
            &frames,
            &overrides,
            Some("front"),
            None,
            true,
            false,
            ox,
            oy,
            scale,
            bounds,
            false,
        );
        assert_ne!(k1, k2);

        let labels = resolve_stage_labels(
            &frames,
            &overrides,
            Some("front"),
            None,
            false,
            false,
            ox,
            oy,
            scale,
            bounds,
            false,
        );
        assert_eq!(labels.len(), 1);
        let c_red = label_live_swatch_color(&labels[0], &frames, true);
        assert!(c_red.r > 0.9 && c_red.b < 0.1);
        // Live LED color change updates swatch without re-running resolve_stage_labels
        frames[0].colors = vec![[0, 0, 255], [0, 0, 255]];
        let c_blue = label_live_swatch_color(&labels[0], &frames, true);
        assert!(c_blue.b > 0.9 && c_blue.r < 0.1);
    }

    #[test]
    fn hover_tooltip_width_never_panics_on_narrow_stage() {
        assert_eq!(hover_tooltip_width(30, 50.0), None);
        assert_eq!(hover_tooltip_width(30, 75.0), None);
        let narrow = hover_tooltip_width(30, 100.0).unwrap();
        assert!((60.0..=84.0).contains(&narrow));
        let wide = hover_tooltip_width(30, 400.0).unwrap();
        assert!((110.0..=384.0).contains(&wide));
    }

    fn make_stage_for_test<'a>(
        frames: &'a [ZoneFrame],
        overrides: &'a BTreeMap<String, ZoneOverride>,
        temp_unit: TempUnit,
        cpu_temp: Option<f32>,
        gpu_temp: Option<f32>,
        lights_on: bool,
    ) -> CaseStageCanvas<'a> {
        CaseStageCanvas {
            pc_layout: None,
            frames,
            zone_overrides: overrides,
            palette: airglow_core::config::DesignId::Aurora.palette(),
            accent_override: None,
            rig_style: RigStyle::Living,
            airflow_lines: false,
            spinning_fans: false,
            ambient_bloom: true,
            lights_on,
            show_labels: false,
            arrange_mode: false,
            selected_zone: None,
            active_effect: EffectId::Solid,
            temp_unit,
            anim_t: 0.0,
            fan_duty: 50,
            cpu_temp,
            gpu_temp,
            ambient_rgb: [0, 0, 0],
            eyebrow: None,
            animate_lighting: false,
        }
    }

    #[test]
    fn sample_callouts_keep_the_mount_names_without_clipping_dimensions() {
        assert_eq!(arrangement_label("Front intake (3×120mm)", 1), "1 · Front intake");
        assert_eq!(arrangement_label("Top radiator (2×140mm)", 2), "2 · Top radiator");
        assert_eq!(arrangement_label("Rear exhaust (1×120mm)", 3), "3 · Rear exhaust");
        assert_eq!(arrangement_label("ARGB 1 (Desk)", 4), "4 · ARGB 1 (Desk)");
    }

    #[test]
    fn case_bounds_and_airflow_follow_the_selected_plan_at_any_preview_size() {
        let overrides = BTreeMap::new();
        let mut stage = make_stage_for_test(&[], &overrides, TempUnit::C, None, None, true);
        let cache = RefCell::default();
        for (w, h) in [(245.0, 180.0), (600.0, 280.0), (1420.0, 600.0)] {
            let bounds = Rectangle::new(Point::ORIGIN, Size::new(w, h));
            let (scale, ox, oy, wb) = viewport(bounds, false, false, &[], false);
            stage.pc_layout = None;
            let legacy_key = stage_static_hash(&stage, bounds);
            for preset in PcPreset::ALL {
                let plan = PcLayout::for_zones(preset, &[]);
                stage.pc_layout = Some(plan);
                assert_ne!(legacy_key, stage_static_hash(&stage, bounds));
                let ch = stage.chassis(bounds, scale, ox, oy, wb);
                let r = plan.case_bounds();
                assert!((ch.w - r.w * scale).abs() < 0.001);
                assert!((ch.h - r.h * scale).abs() < 0.001);
                assert!(ch.x > 0.0 && ch.y > 0.0 && ch.r < w && ch.y + ch.h < h);
                let topo = ensure_stage_topo(&cache, 1, &[], ox, oy, scale, Some(plan));
                let start = topo.airflow_curves.as_ref().unwrap()[0].0[0];
                let (x, y) = plan.project(0.08, 0.31);
                assert!((start.x - (ox + x * scale)).abs() < 0.001);
                assert!((start.y - (oy + y * scale)).abs() < 0.001);
            }
        }
    }

    fn sparse_board() -> ZoneFrame {
        ZoneFrame {
            zone_id: "sparse".into(),
            zone_name: "Keyboard".into(),
            enabled: true,
            layout: ZoneLayout::Matrix {
                leds: 2, rows: 2, cols: 8, x: 0.8, y: 0.5,
                angle: 45.0, length: 0.8, reverse: false, map: vec![0, 1],
            },
            canvas_pos: Arc::new(vec![[0.58, 0.22], [0.65, 0.29]]),
            fan_rings: Arc::new(vec![]),
            colors: vec![[34, 112, 220]; 2],
        }
    }

    #[test]
    fn rotated_sparse_matrix_uses_its_true_pivot_and_rejects_empty_corners() {
        let frames = [sparse_board()];
        assert_eq!(zone_center(&frames[0]), Some([0.8, 0.5]));
        let cache = RefCell::default();
        let topo = ensure_stage_topo(&cache, 1, &frames, 0.0, 0.0, 300.0, None);
        let hit = |x, y| hit_test_zone_cached(
            &frames, &topo.zones, true, 300.0, Point::new(x, y)
        ).is_some();
        assert!(hit(240.0, 150.0));
        assert!(hit(300.0, 210.0));
        assert!(!hit(310.0, 80.0));
    }

    #[test]
    fn dense_layout_keeps_only_the_selected_callout_and_preserves_a_disabled_zone() {
        let frames: Vec<_> = (0..128).map(|i| {
            let mut frame = sparse_board();
            frame.zone_id = format!("zone-{i}");
            frame.zone_name = format!("Very long keyboard product name — Channel {i}");
            frame.enabled = i != 103;
            frame
        }).collect();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(280.0, 176.0));
        let (scale, ox, oy, _) = viewport(bounds, false, true, &frames, true);
        let labels = resolve_stage_labels(
            &frames, &BTreeMap::new(), Some("zone-103"), None,
            true, true, ox, oy, scale, bounds, false,
        );
        assert_eq!(labels.len(), 1);
        assert!(labels[0].is_selected);
        assert!(!labels[0].any_enabled);
        assert!(labels[0].tag.contains("103"));
        let rect = labels[0].rect;
        assert!(rect.x >= 0.0 && rect.x + rect.width <= bounds.width);
        assert!(rect.y >= 0.0 && rect.y + rect.height <= bounds.height);
    }

    #[test]
    fn dragging_keeps_the_stage_stable_until_the_pointer_is_released() {
        let mut state = StageDragState::default();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(520.0, 345.0));
        let mut frames = [sparse_board()];
        let viewport = |state: &StageDragState, frames: &[ZoneFrame]| {
            cached_viewport(state, bounds, false, true, frames, true).3
        };
        let original = viewport(&state, &frames);
        state.dragging = Some(("sparse".into(), [0.0, 0.0], [0.8, 0.5]));
        frames[0].layout.set_center(1.6, 0.0);
        assert_eq!(viewport(&state, &frames), original);
        state.dragging = None;
        assert_ne!(viewport(&state, &frames), original);
    }

    #[test]
    fn only_complete_fan_rings_can_skip_individual_leds() {
        let mut frame = ZoneFrame {
            zone_id: "ring".into(),
            zone_name: "Ring".into(),
            enabled: true,
            layout: ZoneLayout::Fans {
                fans: 1,
                leds_per_fan: 4,
                x: 0.5,
                y: 0.5,
                angle: 0.0,
                size: 0.2,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[0.4, 0.5], [0.5, 0.4], [0.6, 0.5], [0.5, 0.6]]),
            fan_rings: Arc::new(vec![([0.5, 0.5], 0.1)]),
            colors: vec![[20, 180, 90]; 4],
        };
        let cache = RefCell::default();
        let covered = |frame: &ZoneFrame, scale| {
            let zones = std::slice::from_ref(frame);
            let key = world_bounds_hash(zones, false);
            ensure_stage_topo(&cache, key, zones, 0.0, 0.0, scale, None).zones[0].all_leds_on_rings
        };
        assert!(covered(&frame, 500.0));
        assert!(!covered(&frame, 10.0)); // Ring too small to draw.
        Arc::make_mut(&mut frame.canvas_pos)[3] = [0.5, 0.5];
        assert!(!covered(&frame, 500.0));
        // Counting endpoints would mistake duplicate rings for full coverage.
        Arc::make_mut(&mut frame.fan_rings).push(([0.5, 0.5], 0.1));
        assert!(!covered(&frame, 500.0));
    }

    #[test]
    fn stopped_fans_move_into_the_static_layer_until_duty_returns() {
        let overrides = BTreeMap::new();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(600.0, 280.0));
        let mut stage = make_stage_for_test(&[], &overrides, TempUnit::C, None, None, true);
        stage.animate_lighting = true;
        stage.spinning_fans = true;
        let running = stage_static_hash(&stage, bounds);
        stage.fan_duty = 75;
        assert!(stage.blades_in_motion());
        assert_eq!(stage_static_hash(&stage, bounds), running);
        stage.fan_duty = 0;
        assert!(!stage.blades_in_motion());
        assert_ne!(stage_static_hash(&stage, bounds), running);
        stage.fan_duty = 1;
        assert_eq!(stage_static_hash(&stage, bounds), running);
        stage.animate_lighting = false;
        assert!(!stage.blades_in_motion());
    }

    #[test]
    fn board_overlay_hash_tracks_fahrenheit_rounding() {
        let overrides = BTreeMap::new();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(600.0, 280.0));

        // 40.1°C = 104.18°F (104°F), 40.4°C = 104.72°F (105°F), both round to 40°C.
        let c1 = make_stage_for_test(&[], &overrides, TempUnit::C, Some(40.1), Some(40.1), true);
        let c2 = make_stage_for_test(&[], &overrides, TempUnit::C, Some(40.4), Some(40.4), true);
        assert_eq!(
            stage_board_overlay_hash(&c1, bounds, None, None),
            stage_board_overlay_hash(&c2, bounds, None, None)
        );

        let f_cpu1 = make_stage_for_test(&[], &overrides, TempUnit::F, Some(40.1), None, true);
        let f_cpu2 = make_stage_for_test(&[], &overrides, TempUnit::F, Some(40.4), None, true);
        assert_ne!(
            stage_board_overlay_hash(&f_cpu1, bounds, None, None),
            stage_board_overlay_hash(&f_cpu2, bounds, None, None)
        );

        let f_gpu1 = make_stage_for_test(&[], &overrides, TempUnit::F, None, Some(40.1), true);
        let f_gpu2 = make_stage_for_test(&[], &overrides, TempUnit::F, None, Some(40.4), true);
        assert_ne!(
            stage_board_overlay_hash(&f_gpu1, bounds, None, None),
            stage_board_overlay_hash(&f_gpu2, bounds, None, None)
        );
    }

    #[test]
    fn static_overview_overlay_tracks_lights_on_and_swatch() {
        let mut frames = vec![ZoneFrame {
            zone_id: "front".to_string(),
            zone_name: "Front Fan".to_string(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 2,
                x: 0.2,
                y: 0.5,
                angle: 0.0,
                length: 0.3,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[0.2, 0.4], [0.2, 0.6]]),
            fan_rings: Arc::new(vec![]),
            colors: vec![[255, 0, 0], [255, 0, 0]],
        }];
        let overrides = BTreeMap::new();
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(600.0, 280.0));
        let palette = airglow_core::config::DesignId::Aurora.palette();

        let off_swatch = hover_swatch_color(false, &frames[0], palette);
        assert_eq!(off_swatch, rgb(palette.ink_3));
        let on_red = hover_swatch_color(true, &frames[0], palette);
        assert!(on_red.r > 0.9 && on_red.b < 0.1);

        let s_off = make_stage_for_test(&frames, &overrides, TempUnit::C, None, None, false);
        let s_on = make_stage_for_test(&frames, &overrides, TempUnit::C, None, None, true);
        let k_off = static_overlay_hash(
            &s_off,
            bounds,
            false,
            Point::ORIGIN,
            10.0,
            Some(&frames[0]),
            Some(Point::new(100.0, 100.0)),
            None,
            Some(off_swatch),
        );
        let k_red = static_overlay_hash(
            &s_on,
            bounds,
            false,
            Point::ORIGIN,
            10.0,
            Some(&frames[0]),
            Some(Point::new(100.0, 100.0)),
            None,
            Some(on_red),
        );
        assert_ne!(k_off, k_red);

        frames[0].colors = vec![[0, 0, 255], [0, 0, 255]];
        let on_blue = hover_swatch_color(true, &frames[0], palette);
        let s_blue = make_stage_for_test(&frames, &overrides, TempUnit::C, None, None, true);
        let k_blue = static_overlay_hash(
            &s_blue,
            bounds,
            false,
            Point::ORIGIN,
            10.0,
            Some(&frames[0]),
            Some(Point::new(100.0, 100.0)),
            None,
            Some(on_blue),
        );
        assert_ne!(k_red, k_blue);
    }

    #[test]
    fn stage_arrange_supports_touch_drag_escape_revert_and_arrow_nudge() {
        let frames = vec![ZoneFrame {
            zone_id: "front".to_string(),
            zone_name: "Front Fan".to_string(),
            enabled: true,
            layout: ZoneLayout::Strip {
                leds: 2,
                x: 0.40,
                y: 0.50,
                angle: 0.0,
                length: 0.2,
                reverse: false,
            },
            canvas_pos: Arc::new(vec![[0.40, 0.40], [0.40, 0.60]]),
            fan_rings: Arc::new(vec![]),
            colors: vec![[255, 100, 50], [255, 100, 50]],
        }];
        let overrides = BTreeMap::new();
        let bounds = Rectangle::new(Point::new(10.0, 20.0), Size::new(800.0, 320.0));
        let mut stage = make_stage_for_test(&frames, &overrides, TempUnit::C, None, None, true);
        stage.arrange_mode = true;
        stage.selected_zone = Some("front");

        let (scale, ox, oy, _) = viewport(bounds, false, false, &frames, true);
        let zone_win_pt = Point::new(bounds.x + ox + 0.40 * scale, bounds.y + oy + 0.40 * scale);
        let mut state = StageDragState::default();

        let (m_sel, _, cap_sel) = stage.handle_event(
            &mut state,
            &Event::Touch(touch::Event::FingerPressed {
                id: touch::Finger(1),
                position: zone_win_pt,
            }),
            bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(cap_sel);
        assert_eq!(m_sel, Some(StageMessage::SelectZone(Some("front".into()))));
        assert!(state.dragging.is_some());

        let (m_move, _, _) = stage.handle_event(
            &mut state,
            &Event::Touch(touch::Event::FingerMoved {
                id: touch::Finger(1),
                position: Point::new(zone_win_pt.x + 80.0, zone_win_pt.y + 40.0),
            }),
            bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(matches!(m_move, Some(StageMessage::MoveZone { .. })));

        let esc = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Escape),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        let (m_rev, _, cap_rev) =
            stage.handle_event(&mut state, &esc, bounds, mouse::Cursor::Unavailable);
        assert!(cap_rev);
        assert!(state.dragging.is_none());
        let Some(StageMessage::MoveZone { zone_id, x, y }) = m_rev else {
            panic!("expected MoveZone revert on Escape");
        };
        assert_eq!(zone_id, "front");
        assert!((x - 0.40).abs() < 1e-4 && (y - 0.50).abs() < 1e-4);

        // ArrowRight in arrange_mode nudges selected zone by +0.02
        let right = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowRight),
            modified_key: keyboard::Key::Named(keyboard::key::Named::ArrowRight),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowRight),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        let (m_nudge, _, cap_nudge) =
            stage.handle_event(&mut state, &right, bounds, mouse::Cursor::Unavailable);
        assert!(cap_nudge);
        let Some(StageMessage::MoveZone { x: nx, y: ny, .. }) = m_nudge else {
            panic!("expected MoveZone on ArrowRight");
        };
        assert!((nx - 0.42).abs() < 1e-4 && (ny - 0.50).abs() < 1e-4);
    }
}
