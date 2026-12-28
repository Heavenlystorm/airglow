//! Interactive GPU-accelerated fan curve editor (drag, double-click to add, right-click to remove)
//! with smart multi-layer `canvas::Cache` separation (static grid/labels/safety hatch cached),
//! Firefly living-light curve bloom, acoustic hysteresis band, pulsing live "Now" ring,
//! accent_override support, hover probe tooltip, and full °C / °F axis formatting.

use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use airglow_core::config::{
    CurvePoint, DesignId, DesignPalette, MIN_FAN_DUTY, SAFETY_TEMP, TempUnit,
};
use iced::{Color, Font, Point, Rectangle, Renderer, Size, Theme, keyboard, mouse, touch};
use iced::widget::canvas::{
    self, Action, Event, Fill, Frame, Geometry, Gradient, LineCap, LineDash, LineJoin, Path,
    Stroke, gradient,
};

use crate::theme::{glass_fill, glass_shade, rgb, rgba};
mod chapter;

/// Geist Medium for glass captions (zone headers, floor note).
fn glass_label_font() -> Font {
    Font {
        weight: iced::font::Weight::Medium,
        ..crate::theme::ui_font(DesignId::Aurora)
    }
}

/// Frosted readout pill used by the glass curve editor: smoky translucent body, hairline
/// light edge, a faint top highlight and a soft contact shadow.
fn glass_pill(frame: &mut Frame, origin: Point, size: Size, radius: f32, edge: Color) {
    let rad = iced::border::Radius::from(radius);
    frame.fill(
        &Path::rounded_rectangle(Point::new(origin.x, origin.y + 2.0), size, rad),
        Color::from_rgba(0.0, 0.0, 0.02, 0.22),
    );
    let body = Path::rounded_rectangle(origin, size, rad);
    frame.fill(&body, Color::from_rgba(0.035, 0.03, 0.06, 0.78));
    let sheen = gradient::Linear::new(origin, Point::new(origin.x, origin.y + size.height))
        .add_stop(0.0, glass_fill(0.10))
        .add_stop(0.5, glass_fill(0.03))
        .add_stop(1.0, glass_fill(0.0));
    frame.fill(&body, Fill::from(Gradient::Linear(sheen)));
    frame.stroke(&body, Stroke::default().with_color(edge).with_width(1.0));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurveMessage {
    PointsChanged(Vec<CurvePoint>),
}

pub struct FanCurveCanvas<'a> {
    pub points: &'a [CurvePoint],
    pub current_temp: Option<f32>,
    pub current_duty: u8,
    pub min_fan_duty: u8,
    pub temp_unit: TempUnit,
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    pub hysteresis_c: f32,
    pub anim_t: f32,
    /// A proposed curve (fan auto-tune) drawn dashed behind the editable one.
    pub ghost_points: Option<&'a [CurvePoint]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CurveStaticKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    well: u32,
    line: u32,
    ink_3: u32,
    hot: u32,
    radius_bits: u32,
    temp_unit_f: bool,
    min_fan_duty: u8,
    accent_override: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LiveProbeKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    ink: u32,
    ok: u32,
    warm: u32,
    hot: u32,
    brass: u32,
    brass_hi: u32,
    radius_bits: u32,
    square_corners: bool,
    temp_unit_f: bool,
    accent_override: Option<[u8; 3]>,
    temp_half_c: Option<i32>,
    duty: u8,
}

#[derive(Default)]
pub struct CurveDragState {
    dragging_idx: Option<usize>,
    drag_origin: Option<Vec<CurvePoint>>,
    selected_idx: Option<usize>,
    last_click: Option<(std::time::Instant, Point)>,
    hover_pos: Option<Point>,
    static_cache: canvas::Cache,
    static_key: Cell<Option<CurveStaticKey>>,
    curve_handles_cache: canvas::Cache,
    curve_handles_key: Cell<u64>,
    live_probe_cache: canvas::Cache,
    live_probe_key: Cell<Option<LiveProbeKey>>,
    hover_probe_cache: canvas::Cache,
    hover_probe_key: Cell<u64>,
}

const TEMP_MIN: f32 = 20.0;
const TEMP_MAX: f32 = 100.0;

/// Aurora (frosted glass) is the only design on this ground.
fn is_aurora_palette(p: DesignPalette) -> bool {
    p.ground == 0x08070e && !p.is_light
}

fn is_firefly_palette(p: DesignPalette) -> bool {
    p.ground == 0x221d30 || (p.radius_panel >= 15.0 && !is_aurora_palette(p))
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
        let hi = mix_color(base, Color::WHITE, 0.26);
        (base, hi)
    } else {
        (rgb(p.brass), rgb(p.brass_hi))
    }
}

fn plot_rect(bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: 48.0,
        y: 26.0,
        width: (bounds.width - 64.0).max(60.0),
        height: (bounds.height - 54.0).max(60.0),
    }
}

fn fill_radial_glow(
    frame: &mut Frame,
    center: Point,
    max_r: f32,
    color: Color,
    peak_alpha: f32,
    steps: usize,
) {
    if max_r <= 0.5 || peak_alpha <= 0.002 {
        return;
    }
    let n = steps.max(3);
    for i in (0..n).rev() {
        let f = (i + 1) as f32 / n as f32;
        let r = max_r * f;
        let layer_a = (peak_alpha / n as f32) * (1.28 - f * 0.88).max(0.14) * 1.45;
        frame.fill(
            &Path::circle(center, r),
            Color {
                a: layer_a.clamp(0.0, 0.72),
                ..color
            },
        );
    }
}

fn to_screen(plot: Rectangle, temp: f32, duty: f32) -> Point {
    let x = plot.x + ((temp - TEMP_MIN) / (TEMP_MAX - TEMP_MIN)).clamp(0.0, 1.0) * plot.width;
    let y = plot.y + (1.0 - (duty / 100.0).clamp(0.0, 1.0)) * plot.height;
    Point::new(x, y)
}

fn from_screen(plot: Rectangle, pt: Point, min_fan_duty: u8) -> (u8, u8) {
    let floor = min_fan_duty.min(MIN_FAN_DUTY);
    let tx = ((pt.x - plot.x) / plot.width).clamp(0.0, 1.0);
    let ty = (1.0 - (pt.y - plot.y) / plot.height).clamp(0.0, 1.0);
    let temp = (TEMP_MIN + tx * (TEMP_MAX - TEMP_MIN)).round() as u8;
    let duty = (ty * 100.0).round().clamp(floor as f32, 100.0) as u8;
    (temp.clamp(20, 100), duty)
}

fn eval_curve(points: &[CurvePoint], temp: f32, min_fan_duty: u8) -> f32 {
    let floor = min_fan_duty.min(MIN_FAN_DUTY) as f32;
    if points.is_empty() {
        return 40.0_f32.max(floor);
    }
    if temp >= SAFETY_TEMP {
        return 100.0;
    }
    if temp <= points[0].temp as f32 {
        return (points[0].duty as f32).clamp(floor, 100.0);
    }
    for w in points.windows(2) {
        let t0 = w[0].temp as f32;
        let t1 = w[1].temp as f32;
        if temp <= t1 {
            let f = if t1 > t0 { (temp - t0) / (t1 - t0) } else { 0.0 };
            let raw = w[0].duty as f32 + (w[1].duty as f32 - w[0].duty as f32) * f;
            return raw.clamp(floor, 100.0);
        }
    }
    (points[points.len() - 1].duty as f32).clamp(floor, 100.0)
}

fn static_cache_key(
    bounds: Rectangle,
    p: DesignPalette,
    temp_unit: TempUnit,
    accent_override: Option<[u8; 3]>,
    min_fan_duty: u8,
) -> CurveStaticKey {
    CurveStaticKey {
        w_half: (bounds.width * 2.0).round() as i32,
        h_half: (bounds.height * 2.0).round() as i32,
        ground: p.ground,
        well: p.well,
        line: p.line,
        ink_3: p.ink_3,
        hot: p.hot,
        radius_bits: p.radius_panel.to_bits(),
        temp_unit_f: matches!(temp_unit, TempUnit::F),
        min_fan_duty: min_fan_duty.min(MIN_FAN_DUTY),
        accent_override,
    }
}

#[inline]
fn in_plot(plot: Rectangle, pt: Point) -> bool {
    pt.x >= plot.x
        && pt.x <= plot.x + plot.width
        && pt.y >= plot.y
        && pt.y <= plot.y + plot.height
}

#[inline]
fn dist_sq(a: Point, b: Point) -> f32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx * dx + dy * dy
}

fn push_clipped_curve_xy(
    points: &[CurvePoint],
    min_fan_duty: u8,
    mut push: impl FnMut(f32, f32),
) {
    if points.is_empty() {
        return;
    }
    let floor = min_fan_duty.min(MIN_FAN_DUTY);
    let first = points[0];
    let first_d = first.duty.max(floor) as f32;
    if (first.temp as f32) > TEMP_MIN {
        push(TEMP_MIN, first_d);
    }
    let mut prev: Option<(f32, f32)> = None;
    let mut last_clipped_duty = first_d;
    let mut hit_safety = false;
    for pt in points {
        let t = pt.temp as f32;
        let d = pt.duty.max(floor) as f32;
        if t < SAFETY_TEMP {
            push(t, d);
            prev = Some((t, d));
            last_clipped_duty = d;
        } else if (t - SAFETY_TEMP).abs() < f32::EPSILON {
            push(SAFETY_TEMP, d);
            last_clipped_duty = d;
            hit_safety = true;
            break;
        } else {
            let safety_d = match prev {
                Some((t0, d0)) if t > t0 => {
                    let f = ((SAFETY_TEMP - t0) / (t - t0)).clamp(0.0, 1.0);
                    d0 + (d - d0) * f
                }
                _ => d,
            };
            push(SAFETY_TEMP, safety_d);
            last_clipped_duty = safety_d;
            hit_safety = true;
            break;
        }
    }
    if !hit_safety {
        push(SAFETY_TEMP, last_clipped_duty);
    }
    if last_clipped_duty < 100.0 {
        push(SAFETY_TEMP, 100.0);
    }
    if SAFETY_TEMP < TEMP_MAX {
        push(TEMP_MAX, 100.0);
    }
}

fn fill_curve_pts(
    points: &[CurvePoint],
    plot: Rectangle,
    min_fan_duty: u8,
    out: &mut Vec<Point>,
) {
    out.clear();
    push_clipped_curve_xy(points, min_fan_duty, |t, d| {
        out.push(to_screen(plot, t, d));
    });
}

fn fill_hyst_pts(
    points: &[CurvePoint],
    plot: Rectangle,
    hyst: f32,
    min_fan_duty: u8,
    out: &mut Vec<Point>,
) {
    out.clear();
    push_clipped_curve_xy(points, min_fan_duty, |t, d| {
        let ht = if t >= TEMP_MAX {
            TEMP_MAX
        } else {
            (t - hyst).clamp(TEMP_MIN, TEMP_MAX)
        };
        out.push(to_screen(plot, ht, d));
    });
}

fn clamp_dragged_temp(points: &[CurvePoint], idx: usize, new_temp: u8) -> u8 {
    let min_t = if idx > 0 {
        points[idx - 1].temp.saturating_add(2).min(100)
    } else {
        20
    };
    let max_t = if idx + 1 < points.len() {
        points[idx + 1].temp.saturating_sub(2).max(20)
    } else {
        100
    };
    if min_t <= max_t {
        new_temp.clamp(min_t, max_t)
    } else {
        let prev = if idx > 0 {
            points[idx - 1].temp.clamp(20, 100)
        } else {
            20
        };
        let next = if idx + 1 < points.len() {
            points[idx + 1].temp.clamp(prev, 100)
        } else {
            100
        };
        new_temp.clamp(prev, next)
    }
}

fn safety_short_label(temp_unit: TempUnit) -> String {
    format!("{}+", temp_unit.format_temp(SAFETY_TEMP))
}

impl<'a> FanCurveCanvas<'a> {
    fn handle_pointer_press(
        &self,
        state: &mut CurveDragState,
        plot: Rectangle,
        pos: Point,
        hit_r2: f32,
    ) -> (Option<CurveMessage>, bool, bool) {
        let eff_floor = self.min_fan_duty.min(MIN_FAN_DUTY);
        let mut best: Option<(usize, f32)> = None;
        for (i, pt) in self.points.iter().enumerate() {
            let sp = to_screen(plot, pt.temp as f32, pt.duty.max(eff_floor) as f32);
            let d2 = dist_sq(sp, pos);
            if d2 <= hit_r2 && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((i, d2));
            }
        }
        if let Some((idx, _)) = best {
            state.dragging_idx = Some(idx);
            state.selected_idx = Some(idx);
            state.drag_origin = Some(self.points.to_vec());
            state.last_click = None;
            return (None, true, true);
        }

        // Double-click / double-tap empty plot area to add a control point (up to 8)
        let now = std::time::Instant::now();
        let is_double = state.last_click.is_some_and(|(t, prev)| {
            now.duration_since(t).as_millis() < 400 && dist_sq(prev, pos) < 16.0 * 16.0
        });
        state.last_click = Some((now, pos));
        if is_double && in_plot(plot, pos) && self.points.len() < 8 {
            let (new_t, new_d) = from_screen(plot, pos, eff_floor);
            if !self.points.iter().any(|p| p.temp.abs_diff(new_t) < 2) {
                let mut updated = self.points.to_vec();
                updated.push(CurvePoint {
                    temp: new_t,
                    duty: new_d,
                });
                updated.sort_by_key(|p| p.temp);
                state.selected_idx = updated.iter().position(|p| p.temp == new_t && p.duty == new_d);
                state.last_click = None;
                return (Some(CurveMessage::PointsChanged(updated)), true, true);
            }
        }

        if state.selected_idx.take().is_some() {
            return (None, true, false);
        }
        (None, false, false)
    }

    fn handle_event(
        &self,
        state: &mut CurveDragState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (Option<CurveMessage>, bool, bool) {
        let plot = plot_rect(bounds);
        let pos_in_bounds = cursor.position_in(bounds);

        match event {
            Event::Window(iced::window::Event::Unfocused) => {
                let had_drag = state.dragging_idx.take().is_some();
                state.drag_origin = None;
                let had_hover = state.hover_pos.take().is_some();
                let had_sel = state.selected_idx.take().is_some();
                if had_drag || had_hover || had_sel {
                    return (None, true, false);
                }
                return (None, false, false);
            }
            Event::Touch(touch::Event::FingerLost { .. }) => {
                state.drag_origin = None;
                if state.dragging_idx.take().is_some() {
                    return (None, true, false);
                }
                return (None, false, false);
            }
            Event::Mouse(mouse::Event::CursorLeft) => {
                if state.hover_pos.take().is_some() {
                    return (None, true, false);
                }
                return (None, false, false);
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let Some(idx) = state.dragging_idx
                    && idx < self.points.len()
                    && let Some(pos) = cursor.position_from(bounds.position())
                {
                    state.hover_pos = Some(Point::new(
                        pos.x.clamp(plot.x, plot.x + plot.width),
                        pos.y.clamp(plot.y, plot.y + plot.height),
                    ));
                    let (mut new_temp, new_duty) = from_screen(plot, pos, self.min_fan_duty);
                    new_temp = clamp_dragged_temp(self.points, idx, new_temp);
                    let mut updated = self.points.to_vec();
                    updated[idx] = CurvePoint {
                        temp: new_temp,
                        duty: new_duty,
                    };
                    return (Some(CurveMessage::PointsChanged(updated)), false, true);
                }
                // Only request redraw when cursor moves inside the plot area (or leaves it).
                let pos_in_plot = pos_in_bounds.filter(|&pt| in_plot(plot, pt));
                if pos_in_plot != state.hover_pos {
                    state.hover_pos = pos_in_plot;
                    return (None, true, false);
                }
                return (None, false, false);
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) => {
                if let Some(idx) = state.dragging_idx
                    && idx < self.points.len()
                {
                    let pos = Point::new(position.x - bounds.x, position.y - bounds.y);
                    state.hover_pos = Some(Point::new(
                        pos.x.clamp(plot.x, plot.x + plot.width),
                        pos.y.clamp(plot.y, plot.y + plot.height),
                    ));
                    let (mut new_temp, new_duty) = from_screen(plot, pos, self.min_fan_duty);
                    new_temp = clamp_dragged_temp(self.points, idx, new_temp);
                    let mut updated = self.points.to_vec();
                    updated[idx] = CurvePoint {
                        temp: new_temp,
                        duty: new_duty,
                    };
                    return (Some(CurveMessage::PointsChanged(updated)), false, true);
                }
                return (None, false, false);
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. }) => {
                state.drag_origin = None;
                if state.dragging_idx.take().is_some() {
                    return (None, true, true);
                }
                return (None, false, false);
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    let pos = Point::new(position.x - bounds.x, position.y - bounds.y);
                    return self.handle_pointer_press(state, plot, pos, 20.0 * 20.0);
                }
                if state.selected_idx.take().is_some() {
                    return (None, true, false);
                }
                return (None, false, false);
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape)) {
                    if state.dragging_idx.take().is_some() {
                        if let Some(orig) = state.drag_origin.take() {
                            return (Some(CurveMessage::PointsChanged(orig)), true, true);
                        }
                        return (None, true, true);
                    }
                    if state.selected_idx.take().is_some() {
                        return (None, true, false);
                    }
                    return (None, false, false);
                }

                let active_for_keys = !self.points.is_empty()
                    && !modifiers.command()
                    && !modifiers.alt()
                    && (pos_in_bounds.is_some() || state.selected_idx.is_some());
                if active_for_keys {
                    let len = self.points.len();
                    if let keyboard::Key::Character(ch) = key.as_ref() {
                        if ch == "]" {
                            let next = match state.selected_idx.filter(|&i| i < len) {
                                Some(i) => (i + 1) % len,
                                None => 0,
                            };
                            state.selected_idx = Some(next);
                            return (None, true, true);
                        } else if ch == "[" {
                            let prev = match state.selected_idx.filter(|&i| i < len) {
                                Some(0) | None => len - 1,
                                Some(i) => i - 1,
                            };
                            state.selected_idx = Some(prev);
                            return (None, true, true);
                        }
                    }

                    let step: i16 = if modifiers.shift() { 5 } else { 1 };
                    let delta = match key {
                        keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => Some((-step, 0i16)),
                        keyboard::Key::Named(keyboard::key::Named::ArrowRight) => Some((step, 0i16)),
                        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => Some((0i16, step)),
                        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => Some((0i16, -step)),
                        _ => None,
                    };
                    if let Some((dt, dd)) = delta {
                        let eff_floor = self.min_fan_duty.min(MIN_FAN_DUTY);
                        let hovered_idx = pos_in_bounds.and_then(|hp| {
                            const HIT_R2: f32 = 14.0 * 14.0;
                            self.points
                                .iter()
                                .enumerate()
                                .find(|(_, pt)| {
                                    dist_sq(
                                        to_screen(
                                            plot,
                                            pt.temp as f32,
                                            pt.duty.max(eff_floor) as f32,
                                        ),
                                        hp,
                                    ) <= HIT_R2
                                })
                                .map(|(i, _)| i)
                        });
                        if let Some(idx) = state
                            .selected_idx
                            .filter(|&i| i < len)
                            .or(hovered_idx)
                        {
                            state.selected_idx = Some(idx);
                            let cur = self.points[idx];
                            let raw_t = (cur.temp as i16 + dt).clamp(20, 100) as u8;
                            let new_temp = clamp_dragged_temp(self.points, idx, raw_t);
                            let new_duty = (cur.duty.max(eff_floor) as i16 + dd)
                                .clamp(eff_floor as i16, 100)
                                as u8;
                            let mut updated = self.points.to_vec();
                            updated[idx] = CurvePoint {
                                temp: new_temp,
                                duty: new_duty,
                            };
                            return (Some(CurveMessage::PointsChanged(updated)), true, true);
                        }
                    }
                }
                return (None, false, false);
            }
            _ => {}
        }

        let Some(pos) = pos_in_bounds else {
            if matches!(
                event,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            ) && state.selected_idx.take().is_some()
            {
                return (None, true, false);
            }
            return (None, false, false);
        };

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                return self.handle_pointer_press(state, plot, pos, 14.0 * 14.0);
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                // Right-click a control point to remove it (min 2 points)
                if self.points.len() > 2 {
                    const HIT_R2: f32 = 14.0 * 14.0;
                    let eff_floor = self.min_fan_duty.min(MIN_FAN_DUTY);
                    for (i, pt) in self.points.iter().enumerate() {
                        let sp = to_screen(plot, pt.temp as f32, pt.duty.max(eff_floor) as f32);
                        if dist_sq(sp, pos) <= HIT_R2 {
                            let mut updated = self.points.to_vec();
                            updated.remove(i);
                            if let Some(sel) = state.selected_idx {
                                state.selected_idx = if sel == i {
                                    None
                                } else if sel > i {
                                    Some(sel - 1)
                                } else {
                                    Some(sel)
                                };
                            }
                            return (Some(CurveMessage::PointsChanged(updated)), true, true);
                        }
                    }
                }
            }
            _ => {}
        }
        (None, false, false)
    }
}

impl<'a> canvas::Program<CurveMessage> for FanCurveCanvas<'a> {
    type State = CurveDragState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<CurveMessage>> {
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
        let wind = crate::chapters::is_wind(p);
        let (accent, accent_hi) = resolve_accent(p, self.accent_override);
        let plot = plot_rect(bounds);
        // Captions: Geist on glass, the design's data face elsewhere.
        let caption_font = if glass {
            glass_label_font()
        } else {
            crate::theme::mono_font()
        };
        // Grid & frame hairlines: white light on glass, the palette line elsewhere.
        let grid_line = |alpha: f32| -> Color {
            if glass {
                glass_fill(alpha * 0.30)
            } else {
                rgba(p.line, alpha)
            }
        };

        let eff_floor = self.min_fan_duty.min(MIN_FAN_DUTY);
        // Layer 1 (CACHED): Scope backdrop, red hatched safety band, configurable stall floor, grid & labels
        let skey = static_cache_key(bounds, p, self.temp_unit, self.accent_override, eff_floor);
        if state.static_key.get() != Some(skey) {
            state.static_cache.clear();
            state.static_key.set(Some(skey));
        }

        let static_geom = state.static_cache.draw(renderer, bounds.size(), |frame| {
            if wind {
                return chapter::grid(frame, plot, p, self.temp_unit, eff_floor);
            }
            // 1. Recessed instrument scope backdrop + Firefly top-right warm dusk wash
            if glass {
                // Smoky translucent recess: the aurora behind the card still glows through.
                let scope_rad = iced::border::Radius::from(14.0);
                let scope = Path::rounded_rectangle(Point::ORIGIN, bounds.size(), scope_rad);
                let recess = gradient::Linear::new(Point::ORIGIN, Point::new(0.0, bounds.height))
                    .add_stop(0.0, glass_shade(0.30))
                    .add_stop(1.0, glass_shade(0.42));
                frame.fill(&scope, Fill::from(Gradient::Linear(recess)));
                let tint = gradient::Linear::new(
                    Point::new(bounds.width, 0.0),
                    Point::new(bounds.width * 0.35, bounds.height),
                )
                .add_stop(0.0, Color { a: 0.07, ..accent })
                .add_stop(1.0, Color { a: 0.0, ..accent });
                frame.fill(&scope, Fill::from(Gradient::Linear(tint)));
                frame.stroke(
                    &scope,
                    Stroke::default().with_color(glass_fill(0.07)).with_width(1.0),
                );
            }
            let scope_bg = if glass {
                None
            } else if firefly {
                let top_tint = if let Some([r, g, b]) = self.accent_override {
                    mix_color(
                        Color::from_rgb8(38, 30, 50),
                        Color::from_rgb8(r, g, b),
                        0.12,
                    )
                } else {
                    Color::from_rgb8(48, 37, 58)
                };
                Some(
                    gradient::Linear::new(
                        Point::new(bounds.width * 0.75, 0.0),
                        Point::new(bounds.width * 0.22, bounds.height),
                    )
                    .add_stop(0.0, top_tint)
                    .add_stop(0.48, Color::from_rgb8(29, 24, 41))
                    .add_stop(1.0, Color::from_rgb8(22, 19, 33)),
                )
            } else {
                Some(
                    gradient::Linear::new(Point::ORIGIN, Point::new(0.0, bounds.height))
                        .add_stop(0.0, rgb(p.well))
                        .add_stop(1.0, mix_color(rgb(p.well), rgb(p.ground), 0.25)),
                )
            };
            if let Some(scope_bg) = scope_bg {
                let scope_rad =
                    iced::border::Radius::from(if p.square_corners { 0.0 } else { 11.0 });
                frame.fill(
                    &Path::rounded_rectangle(Point::ORIGIN, bounds.size(), scope_rad),
                    Fill::from(Gradient::Linear(scope_bg)),
                );
            }

            // 2. Subtle thermal regime bands (Cool <45°, Nominal 45–70°, Warm 70–85°, Hot 85–SAFETY_TEMP, Critical SAFETY_TEMP+)
            let x_20 = plot.x;
            let x_45 = to_screen(plot, 45.0, 0.0).x;
            let x_70 = to_screen(plot, 70.0, 0.0).x;
            let x_85 = to_screen(plot, 85.0, 0.0).x;
            let safety_x = to_screen(plot, SAFETY_TEMP, 100.0).x;
            let plot_r = plot.x + plot.width;
            let plot_b = plot.y + plot.height;

            let fmt_deg = |c: f32| -> String {
                format!("{:.0}°", self.temp_unit.convert(c).round())
            };
            let cool_hdr = format!("Cool <{}", fmt_deg(45.0));
            let nom_hdr = format!(
                "Nominal {}–{}",
                self.temp_unit.convert(45.0).round() as i32,
                fmt_deg(70.0)
            );
            let warm_hdr = format!(
                "Warm {}–{}",
                self.temp_unit.convert(70.0).round() as i32,
                fmt_deg(85.0)
            );
            let crit_hdr = format!("Critical {}+", fmt_deg(SAFETY_TEMP));
            let caption_size = if glass { 10.5 } else { 9.5 };
            // Glass keeps the regime washes a whisper so the curve carries the colour.
            let band_k = if glass { 0.70 } else { 1.0 };

            let regimes = [
                (
                    x_20,
                    x_45,
                    rgb(p.ok),
                    0.065_f32,
                    0.015_f32,
                    ((x_45 - x_20) >= 58.0).then(|| (cool_hdr, rgba(p.ok, 0.86))),
                ),
                (
                    x_45,
                    x_70,
                    accent,
                    0.042,
                    0.010,
                    ((x_70 - x_45) >= 58.0).then(|| (nom_hdr, rgba(p.ink_2, 0.80))),
                ),
                (
                    x_70,
                    x_85,
                    rgb(p.warm),
                    0.072,
                    0.018,
                    ((x_85 - x_70) >= 58.0).then(|| (warm_hdr, rgba(p.warm, 0.90))),
                ),
                (
                    x_85,
                    safety_x,
                    rgb(p.hot),
                    0.078,
                    0.024,
                    hot_regime_header((safety_x - x_85).max(0.0), self.temp_unit)
                        .map(|s| (s, rgba(p.hot, 0.90))),
                ),
            ];
            for (rx0, rx1, rcol, a_top, a_bot, hdr_opt) in regimes {
                let rw = (rx1 - rx0).max(0.0);
                if rw <= 1.0 {
                    continue;
                }
                let band_g = gradient::Linear::new(
                    Point::new(rx0, plot.y),
                    Point::new(rx0, plot_b),
                )
                .add_stop(0.0, Color { a: a_top * band_k, ..rcol })
                .add_stop(1.0, Color { a: a_bot * band_k, ..rcol });
                frame.fill(
                    &Path::rectangle(Point::new(rx0, plot.y), Size::new(rw, plot.height)),
                    Fill::from(Gradient::Linear(band_g)),
                );

                if rx0 > x_20 + 1.0 {
                    frame.stroke(
                        &Path::line(Point::new(rx0, plot.y), Point::new(rx0, plot_b)),
                        Stroke {
                            style: canvas::Style::Solid(Color {
                                a: if glass { 0.20 } else { 0.24 },
                                ..rcol
                            }),
                            width: 1.0,
                            line_dash: LineDash {
                                segments: if glass { &[2.0, 4.0] } else { &[3.0, 4.0] },
                                offset: 0,
                            },
                            ..Stroke::default()
                        },
                    );
                }

                if let Some((hdr_txt, hdr_col)) = hdr_opt {
                    frame.fill_text(canvas::Text {
                        content: hdr_txt,
                        position: Point::new(rx0 + rw * 0.5, (plot.y - 11.0).max(6.0)),
                        color: hdr_col,
                        size: iced::Pixels(caption_size),
                        font: caption_font,
                        align_x: iced::alignment::Horizontal::Center.into(),
                        align_y: iced::alignment::Vertical::Center,
                        ..canvas::Text::default()
                    });
                }
            }

            // 2b. SAFETY_TEMP–100° Critical thermal safety band + glowing hairline + 45° hazard hatch
            let safety_w = (plot_r - safety_x).max(0.0);
            frame.fill_rectangle(
                Point::new(safety_x, plot.y),
                Size::new(safety_w, plot.height),
                rgba(p.hot, if glass { 0.10 } else { 0.14 }),
            );
            let hatch_a = if glass { 0.15 } else { 0.22 };
            if safety_w > 2.0 {
                let hatch = Path::new(|b| {
                    let step = 9.0;
                    let mut offset = -plot.height;
                    while offset < safety_w + plot.height {
                        let mut x0 = safety_x + offset;
                        let mut y0 = plot.y;
                        let mut x1 = safety_x + offset + plot.height;
                        let mut y1 = plot_b;
                        if x0 < safety_x {
                            y0 += safety_x - x0;
                            x0 = safety_x;
                        }
                        if x1 > plot_r {
                            y1 -= x1 - plot_r;
                            x1 = plot_r;
                        }
                        if y0 < plot_b && y1 > plot.y && x1 > x0 {
                            b.move_to(Point::new(x0, y0));
                            b.line_to(Point::new(x1, y1));
                        }
                        offset += step;
                    }
                });
                frame.stroke(
                    &hatch,
                    Stroke::default()
                        .with_color(rgba(p.hot, hatch_a))
                        .with_width(1.0),
                );
                // Crisp Critical SAFETY_TEMP+ vertical hairline + soft red glow
                let safety_line = Path::line(Point::new(safety_x, plot.y), Point::new(safety_x, plot_b));
                frame.stroke(
                    &safety_line,
                    Stroke::default()
                        .with_color(rgba(p.hot, 0.22))
                        .with_width(4.0),
                );
                frame.stroke(
                    &safety_line,
                    Stroke::default()
                        .with_color(rgba(p.hot, 0.78))
                        .with_width(1.3),
                );
            }
            if safety_w >= 44.0 {
                frame.fill_text(canvas::Text {
                    content: if safety_w >= 84.0 {
                        crit_hdr
                    } else {
                        safety_short_label(self.temp_unit)
                    },
                    position: Point::new(safety_x + safety_w * 0.5, (plot.y - 11.0).max(6.0)),
                    color: rgba(p.hot, 0.96),
                    size: iced::Pixels(caption_size),
                    font: caption_font,
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });

                let safety_lbl = if safety_w >= 96.0 {
                    "100% ceiling"
                } else {
                    "100%"
                };
                let sw = (safety_lbl.len() as f32 * 5.8 + 10.0).min(safety_w - 6.0);
                let sx = safety_x + ((safety_w - sw) * 0.5).max(3.0);
                let sy = plot.y + 8.0;
                if glass {
                    glass_pill(
                        frame,
                        Point::new(sx, sy),
                        Size::new(sw, 18.0),
                        9.0,
                        rgba(p.hot, 0.34),
                    );
                } else {
                    let badge = Path::rounded_rectangle(
                        Point::new(sx, sy),
                        Size::new(sw, 17.0),
                        iced::border::Radius::from(4.0),
                    );
                    frame.fill(&badge, rgba(p.ground, 0.80));
                    frame.stroke(
                        &badge,
                        Stroke::default()
                            .with_color(rgba(p.hot, 0.52))
                            .with_width(0.85),
                    );
                }
                frame.fill_text(canvas::Text {
                    content: safety_lbl.to_string(),
                    position: Point::new(sx + sw * 0.5, sy + if glass { 9.0 } else { 8.5 }),
                    color: rgba(p.hot, 0.95),
                    size: iced::Pixels(9.2),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }

            // 3. Configurable minimum fan stall band (hidden at 0% so Zero-RPM spans full 0%–100%)
            if eff_floor > 0 {
                let floor_y = to_screen(plot, TEMP_MIN, eff_floor as f32).y;
                let band_h = (plot_b - floor_y).max(0.0);
                frame.fill_rectangle(
                    Point::new(plot.x, floor_y),
                    Size::new(plot.width, band_h),
                    if glass {
                        glass_shade(0.16)
                    } else {
                        rgba(p.line, 0.16)
                    },
                );
                frame.stroke(
                    &Path::line(Point::new(plot.x, floor_y), Point::new(plot_r, floor_y)),
                    Stroke {
                        style: canvas::Style::Solid(grid_line(0.48)),
                        width: 1.0,
                        line_dash: LineDash {
                            segments: &[3.0, 4.0],
                            offset: 0,
                        },
                        ..Stroke::default()
                    },
                );
                if band_h >= 15.0 {
                    frame.fill_text(canvas::Text {
                        content: format!("{eff_floor}% stall protection floor"),
                        position: Point::new(plot.x + 8.0, (plot_b - 15.0).max(floor_y + 1.0)),
                        color: rgba(p.ink_3, 0.78),
                        size: iced::Pixels(if glass { 10.5 } else { 9.8 }),
                        font: if glass {
                            crate::theme::ui_font(DesignId::Aurora)
                        } else {
                            Font::default()
                        },
                        ..canvas::Text::default()
                    });
                }
            }

            // 4. Gridlines, minor 10% subdivisions & axis labels (°C / °F aware)
            for t in [20, 30, 40, 50, 60, 70, 80, 90, 100] {
                let x = to_screen(plot, t as f32, 0.0).x;
                frame.stroke(
                    &Path::line(Point::new(x, plot.y), Point::new(x, plot_b)),
                    Stroke::default()
                        .with_color(grid_line(if t % 20 == 0 { 0.34 } else { 0.18 }))
                        .with_width(1.0),
                );
                let disp = self.temp_unit.convert(t as f32).round() as i32;
                frame.fill_text(canvas::Text {
                    content: format!("{disp}°"),
                    position: Point::new(x, plot_b + 12.0),
                    color: rgb(p.ink_3),
                    size: iced::Pixels(10.5),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }
            if plot.height >= 190.0 {
                for d_minor in [30, 50, 70, 90] {
                    let ym = to_screen(plot, TEMP_MIN, d_minor as f32).y;
                    frame.stroke(
                        &Path::line(Point::new(plot.x, ym), Point::new(plot_r, ym)),
                        Stroke {
                            style: canvas::Style::Solid(grid_line(0.12)),
                            width: 0.85,
                            line_dash: LineDash {
                                segments: &[2.0, 5.0],
                                offset: 0,
                            },
                            ..Stroke::default()
                        },
                    );
                }
            }
            for d in [0, 20, 40, 60, 80, 100] {
                let y = to_screen(plot, TEMP_MIN, d as f32).y;
                frame.stroke(
                    &Path::line(Point::new(plot.x, y), Point::new(plot_r, y)),
                    Stroke::default()
                        .with_color(grid_line(if d % 40 == 0 { 0.34 } else { 0.20 }))
                        .with_width(1.0),
                );
                frame.fill_text(canvas::Text {
                    content: format!("{d}%"),
                    position: Point::new(plot.x - 7.0, y),
                    color: rgb(p.ink_3),
                    size: iced::Pixels(10.5),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Right.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            }

            // Crisp outer scope plot frame
            frame.stroke(
                &Path::rectangle(Point::new(plot.x, plot.y), plot.size()),
                Stroke::default()
                    .with_color(grid_line(0.48))
                    .with_width(1.0),
            );
        });

        let plot_b = plot.y + plot.height;
        let plot_r = plot.x + plot.width;
        let hovered_pos = cursor.position_in(bounds).filter(|&pt| in_plot(plot, pt));
        let hovered_handle_idx = hovered_pos.and_then(|hp| {
            const HIT_R2: f32 = 14.0 * 14.0;
            self.points
                .iter()
                .enumerate()
                .find(|(_, pt)| {
                    dist_sq(
                        to_screen(plot, pt.temp as f32, pt.duty.max(eff_floor) as f32),
                        hp,
                    ) <= HIT_R2
                })
                .map(|(i, _)| i)
        });

        let selected_idx = state.selected_idx.filter(|&i| i < self.points.len());

        // Layer 2 (CACHED): Proposed ghost curve, hysteresis band, curve area gradients,
        // 4-pass curve strokes, and all control handles (only redrawn on edit/hover/resize).
        let curve_key = {
            let mut h = DefaultHasher::new();
            skey.w_half.hash(&mut h);
            skey.h_half.hash(&mut h);
            eff_floor.hash(&mut h);
            p.ground.hash(&mut h);
            p.raised.hash(&mut h);
            p.ok.hash(&mut h);
            p.warm.hash(&mut h);
            p.hot.hash(&mut h);
            p.brass.hash(&mut h);
            p.brass_hi.hash(&mut h);
            p.ink.hash(&mut h);
            p.square_corners.hash(&mut h);
            p.radius_panel.to_bits().hash(&mut h);
            self.temp_unit.hash(&mut h);
            self.accent_override.hash(&mut h);
            ((self.hysteresis_c * 10.0).round() as i32).hash(&mut h);
            state.dragging_idx.hash(&mut h);
            selected_idx.hash(&mut h);
            hovered_handle_idx.hash(&mut h);
            self.points.len().hash(&mut h);
            for pt in self.points {
                pt.temp.hash(&mut h);
                pt.duty.hash(&mut h);
            }
            if let Some(ghost) = self.ghost_points {
                ghost.len().hash(&mut h);
                for pt in ghost {
                    pt.temp.hash(&mut h);
                    pt.duty.hash(&mut h);
                }
            } else {
                0usize.hash(&mut h);
            }
            h.finish()
        };
        if state.curve_handles_key.get() != curve_key {
            state.curve_handles_cache.clear();
            state.curve_handles_key.set(curve_key);
        }

        let curve_handles_geom = state
            .curve_handles_cache
            .draw(renderer, bounds.size(), |frame| {
                // 4b. Proposed curve from the fan auto-tune: dashed, with a small caption at its knee.
                if let Some(ghost) = self.ghost_points.filter(|g| !g.is_empty()) {
                    let ghost_col = if glass {
                        Color::from_rgba(1.0, 1.0, 1.0, 0.62)
                    } else {
                        rgba(p.ok, 0.85)
                    };
                    let mut pts = Vec::with_capacity(ghost.len() + 3);
                    fill_curve_pts(ghost, plot, eff_floor, &mut pts);
                    let path = Path::new(|b| {
                        b.move_to(pts[0]);
                        for &pt in &pts[1..] {
                            b.line_to(pt);
                        }
                    });
                    frame.stroke(
                        &path,
                        Stroke {
                            style: canvas::Style::Solid(ghost_col),
                            width: 1.6,
                            line_dash: LineDash {
                                segments: &[6.0, 5.0],
                                offset: 0,
                            },
                            ..Stroke::default()
                        },
                    );
                    let label_at = ghost
                        .get(ghost.len().saturating_sub(2))
                        .map(|g| to_screen(plot, g.temp as f32, g.duty as f32))
                        .unwrap_or(pts[0]);
                    frame.fill_text(canvas::Text {
                        content: "Tuned (proposed)".to_string(),
                        position: Point::new(label_at.x + 6.0, label_at.y + 6.0),
                        color: ghost_col,
                        size: iced::Pixels(10.5),
                        font: caption_font,
                        ..canvas::Text::default()
                    });
                }

                // 5. Richer glowing fan curve area wash + acoustic hysteresis band + multi-pass neon stroke
                if !self.points.is_empty() {
                    let mut curve_pts = Vec::with_capacity(self.points.len() + 4);
                    fill_curve_pts(self.points, plot, eff_floor, &mut curve_pts);

                    // Acoustic cooling hysteresis deadband ribbon (shifted left by hysteresis_c)
                    let hyst = self.hysteresis_c.clamp(0.0, 10.0);
                    if hyst >= 0.4 {
                        let mut hyst_pts: Vec<Point> = Vec::with_capacity(self.points.len() + 4);
                        fill_hyst_pts(self.points, plot, hyst, eff_floor, &mut hyst_pts);

                        let ribbon = Path::new(|b| {
                            b.move_to(curve_pts[0]);
                            for &pt in &curve_pts[1..] {
                                b.line_to(pt);
                            }
                            for &pt in hyst_pts.iter().rev() {
                                b.line_to(pt);
                            }
                            b.close();
                        });
                        let hyst_col = if firefly { rgb(p.ok) } else { accent };
                        frame.fill(&ribbon, Color { a: 0.13, ..hyst_col });

                        let hyst_edge = Path::new(|b| {
                            b.move_to(hyst_pts[0]);
                            for &pt in &hyst_pts[1..] {
                                b.line_to(pt);
                            }
                        });
                        frame.stroke(
                            &hyst_edge,
                            Stroke {
                                style: canvas::Style::Solid(Color { a: 0.38, ..hyst_col }),
                                width: 1.05,
                                line_dash: LineDash {
                                    segments: &[3.0, 4.0],
                                    offset: 0,
                                },
                                ..Stroke::default()
                            },
                        );
                    }

                    if wind {
                        chapter::trace(frame, plot, &curve_pts, p);
                    } else {
                        let mut curve_min_y = plot_b;
                        for pt in &curve_pts {
                            curve_min_y = curve_min_y.min(pt.y);
                        }

                        let area = Path::new(|b| {
                            b.move_to(Point::new(curve_pts[0].x, plot_b));
                            for &pt in &curve_pts {
                                b.line_to(pt);
                            }
                            b.line_to(Point::new(curve_pts[curve_pts.len() - 1].x, plot_b));
                            b.close();
                        });
                        let cool_tint = if firefly && self.accent_override.is_none() {
                            rgb(p.ok)
                        } else {
                            accent
                        };
                        let area_grad = gradient::Linear::new(
                            Point::new(plot.x, curve_min_y.min(plot_b - 6.0)),
                            Point::new(plot.x, plot_b),
                        )
                        .add_stop(0.0, Color { a: if glass { 0.30 } else { 0.34 }, ..accent })
                        .add_stop(0.42, Color { a: if glass { 0.13 } else { 0.18 }, ..cool_tint })
                        .add_stop(0.80, Color { a: if glass { 0.03 } else { 0.06 }, ..cool_tint })
                        .add_stop(1.0, Color { a: 0.0, ..cool_tint });
                        frame.fill(&area, Fill::from(Gradient::Linear(area_grad)));

                        // Subtle horizontal regime warmth kiss over the curve area
                        let kiss = if glass { 0.6 } else { 1.0 };
                        let area_horiz = gradient::Linear::new(
                            Point::new(plot.x, plot.y),
                            Point::new(plot_r, plot.y),
                        )
                        .add_stop(0.0, Color { a: 0.05 * kiss, ..rgb(p.ok) })
                        .add_stop(0.55, Color { a: 0.04 * kiss, ..accent })
                        .add_stop(0.82, Color { a: 0.08 * kiss, ..rgb(p.warm) })
                        .add_stop(1.0, Color { a: 0.12 * kiss, ..rgb(p.hot) });
                        frame.fill(&area, Fill::from(Gradient::Linear(area_horiz)));

                        let curve_path = Path::new(|b| {
                            b.move_to(curve_pts[0]);
                            for &pt in &curve_pts[1..] {
                                b.line_to(pt);
                            }
                        });
                        let stroke_grad = gradient::Linear::new(
                            Point::new(plot.x, plot.y),
                            Point::new(plot_r, plot.y),
                        )
                        .add_stop(0.0, cool_tint)
                        .add_stop(0.42, accent)
                        .add_stop(0.72, accent_hi)
                        .add_stop(0.88, rgb(p.warm))
                        .add_stop(1.0, rgb(p.hot));

                        if !glass {
                            frame.stroke(
                                &curve_path,
                                Stroke {
                                    style: canvas::Style::Solid(Color { a: 0.11, ..accent }),
                                    width: 11.5,
                                    line_cap: LineCap::Round,
                                    line_join: LineJoin::Round,
                                    ..Stroke::default()
                                },
                            );
                        }
                        frame.stroke(
                            &curve_path,
                            Stroke {
                                style: canvas::Style::Solid(Color {
                                    a: if glass { 0.16 } else { 0.24 },
                                    ..accent
                                }),
                                width: if glass { 6.5 } else { 5.5 },
                                line_cap: LineCap::Round,
                                line_join: LineJoin::Round,
                                ..Stroke::default()
                            },
                        );
                        frame.stroke(
                            &curve_path,
                            Stroke {
                                style: canvas::Style::Gradient(Gradient::Linear(stroke_grad)),
                                width: if glass { 2.2 } else { 2.8 },
                                line_cap: LineCap::Round,
                                line_join: LineJoin::Round,
                                ..Stroke::default()
                            },
                        );
                        frame.stroke(
                            &curve_path,
                            Stroke {
                                style: canvas::Style::Solid(Color::from_rgba(
                                    1.0,
                                    1.0,
                                    1.0,
                                    if glass { 0.42 } else { 0.34 },
                                )),
                                width: if glass { 0.8 } else { 0.95 },
                                line_cap: LineCap::Round,
                                line_join: LineJoin::Round,
                                ..Stroke::default()
                            },
                        );
                    }
                }
                // 8. Luminous tactile milled-hardware control handles + live drag readout pill
                for (i, pt) in self.points.iter().enumerate() {
                    let eff_pt_duty = pt.duty.max(eff_floor);
                    let sp = to_screen(plot, pt.temp as f32, eff_pt_duty as f32);
                    let selected = selected_idx == Some(i);
                    let active = state.dragging_idx == Some(i) || selected;
                    let hovered = hovered_handle_idx == Some(i);
                    if wind {
                        chapter::handle(frame, sp, active, hovered, p);
                    } else {
                        if selected {
                            frame.stroke(
                                &Path::circle(sp, 12.2),
                                Stroke::default()
                                    .with_color(Color { a: 0.85, ..accent_hi })
                                    .with_width(1.6),
                            );
                        }
                        let r = if active {
                            9.2
                        } else if hovered {
                            8.0
                        } else {
                            6.8
                        };

                        fill_radial_glow(
                            frame,
                            sp,
                            if active || hovered { r + 9.0 } else { r + 4.5 },
                            if active { accent_hi } else { accent },
                            if active {
                                0.48
                            } else if hovered {
                                0.34
                            } else {
                                0.18
                            },
                            4,
                        );

                        if glass {
                            let r = r - 0.6;
                            frame.fill(
                                &Path::circle(Point::new(sp.x, sp.y + 1.4), r + 0.4),
                                Color::from_rgba(0.0, 0.0, 0.02, 0.30),
                            );
                            let disc_g = gradient::Linear::new(
                                Point::new(sp.x, sp.y - r),
                                Point::new(sp.x, sp.y + r),
                            )
                            .add_stop(
                                0.0,
                                mix_color(accent_hi, Color::WHITE, if active { 0.30 } else { 0.14 }),
                            )
                            .add_stop(1.0, accent);
                            frame.fill(&Path::circle(sp, r), Fill::from(Gradient::Linear(disc_g)));
                            frame.stroke(
                                &Path::circle(sp, r),
                                Stroke::default()
                                    .with_color(glass_fill(if active || hovered { 0.95 } else { 0.78 }))
                                    .with_width(1.5),
                            );
                            frame.fill(
                                &Path::circle(sp, r * 0.30),
                                glass_fill(if active || hovered { 1.0 } else { 0.88 }),
                            );
                        } else {
                            frame.fill(
                                &Path::circle(Point::new(sp.x, sp.y + 1.8), r + 0.6),
                                Color::from_rgba(0.0, 0.0, 0.0, 0.42),
                            );
                            let knob_g = gradient::Linear::new(
                                Point::new(sp.x, sp.y - r),
                                Point::new(sp.x, sp.y + r),
                            )
                            .add_stop(
                                0.0,
                                mix_color(accent_hi, Color::WHITE, if active { 0.42 } else { 0.22 }),
                            )
                            .add_stop(1.0, accent);
                            frame.fill(&Path::circle(sp, r), Fill::from(Gradient::Linear(knob_g)));
                            frame.stroke(
                                &Path::circle(sp, r),
                                Stroke::default()
                                    .with_color(mix_color(accent_hi, Color::WHITE, 0.35))
                                    .with_width(0.95),
                            );
                            frame.fill(&Path::circle(sp, r * 0.56), rgb(p.ground));
                            frame.fill(
                                &Path::circle(sp, r * 0.28),
                                if active || hovered {
                                    Color::WHITE
                                } else {
                                    accent_hi
                                },
                            );
                        }
                    }
                    if active {
                        let drag_lbl = format!(
                            "{} → {}%",
                            self.temp_unit.format_temp(pt.temp as f32),
                            eff_pt_duty
                        );
                        let dw = (drag_lbl.chars().count() as f32 * 6.5 + 16.0).max(80.0);
                        let dx = (sp.x - dw * 0.5)
                            .clamp(plot.x + 4.0, (plot_r - dw - 4.0).max(plot.x + 4.0));
                        let dy = if sp.y - 34.0 >= plot.y + 4.0 {
                            sp.y - 34.0
                        } else {
                            (sp.y + 14.0).min(plot_b - 24.0)
                        };
                        if glass {
                            glass_pill(
                                frame,
                                Point::new(dx, dy),
                                Size::new(dw, 21.0),
                                10.5,
                                Color { a: 0.55, ..accent_hi },
                            );
                        } else {
                            let d_pill = Path::rounded_rectangle(
                                Point::new(dx, dy),
                                Size::new(dw, 21.0),
                                iced::border::Radius::from(if p.square_corners { 0.0 } else { 6.0 }),
                            );
                            frame.fill(&d_pill, rgba(p.raised, 0.96));
                            frame.stroke(
                                &d_pill,
                                Stroke::default().with_color(accent_hi).with_width(1.2),
                            );
                        }
                        frame.fill_text(canvas::Text {
                            content: drag_lbl,
                            position: Point::new(dx + dw * 0.5, dy + 10.5),
                            color: rgb(p.ink),
                            size: iced::Pixels(10.5),
                            font: crate::theme::mono_font(),
                            align_x: iced::alignment::Horizontal::Center.into(),
                            align_y: iced::alignment::Vertical::Center,
                            ..canvas::Text::default()
                        });
                    }
                }
            });

        // Layer 3 (CACHED AT ~1 Hz): Live operating crosshair + core dot + floating "XX°C → YY%" pill
        let live_key = LiveProbeKey {
            w_half: skey.w_half,
            h_half: skey.h_half,
            ground: p.ground,
            ink: p.ink,
            ok: p.ok,
            warm: p.warm,
            hot: p.hot,
            brass: p.brass,
            brass_hi: p.brass_hi,
            radius_bits: p.radius_panel.to_bits(),
            square_corners: p.square_corners,
            temp_unit_f: matches!(self.temp_unit, TempUnit::F),
            accent_override: self.accent_override,
            temp_half_c: self.current_temp.map(|t| (t * 2.0).round() as i32),
            duty: self.current_duty,
        };
        if state.live_probe_key.get() != Some(live_key) {
            state.live_probe_cache.clear();
            state.live_probe_key.set(Some(live_key));
        }
        let live_geom = state.live_probe_cache.draw(renderer, bounds.size(), |frame| {
            let Some(temp) = self.current_temp else {
                return;
            };
            let now_pt = to_screen(plot, temp, self.current_duty as f32);
            if wind {
                return chapter::target(frame, now_pt, plot, p);
            }
            let now_col = if temp >= 85.0 {
                rgb(p.hot)
            } else if temp >= 70.0 {
                rgb(p.warm)
            } else if firefly {
                rgb(p.ok)
            } else {
                accent_hi
            };
            let cross_dash = LineDash {
                segments: &[3.5, 4.0],
                offset: 0,
            };
            frame.stroke(
                &Path::line(Point::new(now_pt.x, plot.y), Point::new(now_pt.x, plot_b)),
                Stroke {
                    style: canvas::Style::Solid(Color { a: 0.58, ..now_col }),
                    width: 1.15,
                    line_dash: cross_dash,
                    ..Stroke::default()
                },
            );
            frame.stroke(
                &Path::line(Point::new(plot.x, now_pt.y), Point::new(plot_r, now_pt.y)),
                Stroke {
                    style: canvas::Style::Solid(Color { a: 0.42, ..now_col }),
                    width: 1.05,
                    line_dash: cross_dash,
                    ..Stroke::default()
                },
            );
            let ticks = Path::new(|b| {
                b.move_to(Point::new(now_pt.x, plot_b - 3.0));
                b.line_to(Point::new(now_pt.x, plot_b + 3.0));
                b.move_to(Point::new(plot.x - 3.0, now_pt.y));
                b.line_to(Point::new(plot.x + 3.0, now_pt.y));
            });
            frame.stroke(&ticks, Stroke::default().with_color(now_col).with_width(2.0));
            fill_radial_glow(frame, now_pt, 17.0, now_col, 0.45, 5);
            frame.fill(&Path::circle(now_pt, 4.8), now_col);
            frame.fill(&Path::circle(now_pt, 2.2), Color::WHITE);

            let label = format!(
                "{} → {}%",
                self.temp_unit.format_temp(temp),
                self.current_duty
            );
            let ph = 22.0_f32;
            let pw = (label.chars().count() as f32 * 6.5 + 26.0).max(96.0);
            let lx = (now_pt.x - pw * 0.5).clamp(
                plot.x + 6.0,
                (plot_r - pw - 6.0).max(plot.x + 6.0),
            );
            let ly = if self.current_duty > 80 {
                (now_pt.y + 16.0).min(plot_b - ph - 6.0)
            } else {
                (now_pt.y - ph - 14.0).max(plot.y + 6.0)
            };
            if glass {
                glass_pill(
                    frame,
                    Point::new(lx, ly),
                    Size::new(pw, ph),
                    ph * 0.5,
                    glass_fill(0.16),
                );
            } else {
                let pill_rad =
                    iced::border::Radius::from(if p.square_corners { 0.0 } else { 6.5 });
                frame.fill(
                    &Path::rounded_rectangle(
                        Point::new(lx, ly + 2.0),
                        Size::new(pw, ph),
                        pill_rad,
                    ),
                    Color::from_rgba(0.0, 0.0, 0.0, 0.36),
                );
                let pill =
                    Path::rounded_rectangle(Point::new(lx, ly), Size::new(pw, ph), pill_rad);
                frame.fill(&pill, rgba(p.ground, 0.94));
                frame.stroke(
                    &pill,
                    Stroke::default()
                        .with_color(Color { a: 0.72, ..now_col })
                        .with_width(1.1),
                );
            }
            frame.fill(&Path::circle(Point::new(lx + 10.0, ly + ph * 0.5), 3.1), now_col);
            frame.fill_text(canvas::Text {
                content: label,
                position: Point::new(lx + 18.0, ly + ph * 0.5),
                color: rgb(p.ink),
                size: iced::Pixels(10.8),
                font: crate::theme::mono_font(),
                align_y: iced::alignment::Vertical::Center,
                ..canvas::Text::default()
            });
        });

        let mut layers = Vec::with_capacity(5);
        layers.push(static_geom);
        layers.push(curve_handles_geom);
        layers.push(live_geom);

        // Layer 4 (CACHED ON HOVER): Interactive hover vertical probe + dot + tooltip
        if let Some(hpos) = hovered_pos
            && state.dragging_idx.is_none()
        {
            let hkey = {
                let mut h = DefaultHasher::new();
                curve_key.hash(&mut h);
                ((hpos.x * 2.0).round() as i32).hash(&mut h);
                ((hpos.y * 2.0).round() as i32).hash(&mut h);
                h.finish()
            };
            if state.hover_probe_key.get() != hkey {
                state.hover_probe_cache.clear();
                state.hover_probe_key.set(hkey);
            }
            let hover_geom = state.hover_probe_cache.draw(renderer, bounds.size(), |frame| {
                let h_temp = TEMP_MIN + ((hpos.x - plot.x) / plot.width) * (TEMP_MAX - TEMP_MIN);
                let h_duty = eval_curve(self.points, h_temp, eff_floor);
                let on_curve = to_screen(plot, h_temp, h_duty);

                let probe_grad = gradient::Linear::new(
                    Point::new(on_curve.x, plot.y),
                    Point::new(on_curve.x, plot_b),
                )
                .add_stop(0.0, rgba(p.ink, 0.06))
                .add_stop(0.3, rgba(p.ink, 0.44))
                .add_stop(1.0, rgba(p.ink, 0.14));
                frame.stroke(
                    &Path::line(Point::new(on_curve.x, plot.y), Point::new(on_curve.x, plot_b)),
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(probe_grad)),
                        width: 1.0,
                        ..Stroke::default()
                    },
                );
                fill_radial_glow(frame, on_curve, 9.5, accent_hi, 0.35, 3);
                if glass {
                    frame.fill(&Path::circle(on_curve, 4.6), accent_hi);
                    frame.stroke(
                        &Path::circle(on_curve, 4.6),
                        Stroke::default().with_color(glass_fill(0.92)).with_width(1.5),
                    );
                } else {
                    frame.fill(&Path::circle(on_curve, 5.0), rgb(p.well));
                    frame.stroke(
                        &Path::circle(on_curve, 4.3),
                        Stroke::default().with_color(accent_hi).with_width(1.8),
                    );
                }

                let tip = format!("{} → {:.0}%", self.temp_unit.format_temp(h_temp), h_duty);
                let tw = (tip.chars().count() as f32 * 6.5 + 16.0).max(78.0);
                let tx = if on_curve.x + 12.0 + tw > plot_r {
                    (on_curve.x - tw - 10.0).max(plot.x + 4.0)
                } else {
                    on_curve.x + 10.0
                };
                let ty = (on_curve.y + 10.0).min(plot_b - 24.0);
                if glass {
                    glass_pill(
                        frame,
                        Point::new(tx, ty),
                        Size::new(tw, 21.0),
                        10.5,
                        glass_fill(0.16),
                    );
                } else {
                    let tip_rect = Path::rounded_rectangle(
                        Point::new(tx, ty),
                        Size::new(tw, 21.0),
                        iced::border::Radius::from(if p.square_corners { 0.0 } else { 6.0 }),
                    );
                    frame.fill(&tip_rect, rgba(p.raised, 0.95));
                    frame.stroke(
                        &tip_rect,
                        Stroke::default()
                            .with_color(Color { a: 0.72, ..accent })
                            .with_width(1.05),
                    );
                }
                frame.fill_text(canvas::Text {
                    content: tip,
                    position: Point::new(tx + tw * 0.5, ty + 10.5),
                    color: if glass { rgb(p.ink) } else { accent_hi },
                    size: iced::Pixels(10.5),
                    font: crate::theme::mono_font(),
                    align_x: iced::alignment::Horizontal::Center.into(),
                    align_y: iced::alignment::Vertical::Center,
                    ..canvas::Text::default()
                });
            });
            layers.push(hover_geom);
        }

        if wind {
            return layers;
        }
        // Layer 5 (TINY DYNAMIC FRAME): ONLY the 1 pulsing live ring (+ 30%-duty curve shimmer).
        let cycle = (self.anim_t * 0.15).fract();
        let draw_shimmer = !self.points.is_empty() && cycle < 0.30 && plot.width > 80.0;
        if self.current_temp.is_some() || draw_shimmer {
            let mut dyn_frame = Frame::new(renderer, bounds.size());
            if draw_shimmer {
                let mut curve_pts = Vec::with_capacity(self.points.len() + 3);
                fill_curve_pts(self.points, plot, eff_floor, &mut curve_pts);
                let curve_path = Path::new(|b| {
                    b.move_to(curve_pts[0]);
                    for &pt in &curve_pts[1..] {
                        b.line_to(pt);
                    }
                });
                let sh = cycle / 0.30;
                let cx = plot.x + plot.width * (-0.08 + 1.16 * sh);
                let bw = (plot.width * 0.16).max(42.0);
                let shimmer = gradient::Linear::new(
                    Point::new(cx - bw, 0.0),
                    Point::new(cx + bw, 0.0),
                )
                .add_stop(0.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0))
                .add_stop(0.5, Color::from_rgba(1.0, 1.0, 1.0, 0.45))
                .add_stop(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.0));
                dyn_frame.stroke(
                    &curve_path,
                    Stroke {
                        style: canvas::Style::Gradient(Gradient::Linear(shimmer)),
                        width: 3.2,
                        line_cap: LineCap::Round,
                        line_join: LineJoin::Round,
                        ..Stroke::default()
                    },
                );
            }
            if let Some(temp) = self.current_temp {
                let now_pt = to_screen(plot, temp, self.current_duty as f32);
                let now_col = if temp >= 85.0 {
                    rgb(p.hot)
                } else if temp >= 70.0 {
                    rgb(p.warm)
                } else if firefly {
                    rgb(p.ok)
                } else {
                    accent_hi
                };
                let pulse = 0.5 + 0.5 * (self.anim_t * 2.8).sin();
                let ring_r = 7.8 + pulse * 4.8;
                dyn_frame.stroke(
                    &Path::circle(now_pt, ring_r),
                    Stroke::default()
                        .with_color(Color {
                            a: 0.56 * (1.0 - pulse * 0.45),
                            ..now_col
                        })
                        .with_width(1.25),
                );
            }
            layers.push(dyn_frame.into_geometry());
        }

        layers
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging_idx.is_some() {
            return mouse::Interaction::Grabbing;
        }
        if let Some(pos) = cursor.position_in(bounds) {
            let plot = plot_rect(bounds);
            let eff_floor = self.min_fan_duty.min(MIN_FAN_DUTY);
            const HIT_R2: f32 = 14.0 * 14.0;
            for pt in self.points {
                let sp = to_screen(plot, pt.temp as f32, pt.duty.max(eff_floor) as f32);
                if dist_sq(sp, pos) <= HIT_R2 {
                    return mouse::Interaction::Grab;
                }
            }
            if in_plot(plot, pos) {
                return mouse::Interaction::Crosshair;
            }
        }
        mouse::Interaction::default()
    }
}

fn hot_regime_header(rw: f32, temp_unit: TempUnit) -> Option<String> {
    if rw >= 88.0 {
        Some(format!(
            "Hot {}–{}°",
            temp_unit.convert(85.0).round() as i32,
            temp_unit.convert(SAFETY_TEMP).round() as i32
        ))
    } else if rw >= 32.0 {
        Some("Hot".to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_curve_pts_holds_flat_until_safety_temp_then_steps() {
        let plot = Rectangle::new(Point::ORIGIN, Size::new(800.0, 100.0));
        let pts = vec![
            CurvePoint { temp: 35, duty: 25 },
            CurvePoint { temp: 75, duty: 70 },
        ];
        let mut out = Vec::new();
        fill_curve_pts(&pts, plot, MIN_FAN_DUTY, &mut out);

        // Expect: (20,25), (35,25), (75,70), (SAFETY_TEMP,70), (SAFETY_TEMP,100), (100,100)
        assert_eq!(out.len(), 6);
        assert_eq!(out[3], to_screen(plot, SAFETY_TEMP, 70.0));
        assert_eq!(out[4], to_screen(plot, SAFETY_TEMP, 100.0));
        assert_eq!(out[5], to_screen(plot, TEMP_MAX, 100.0));
    }

    #[test]
    fn fill_curve_and_hyst_clip_points_above_safety_temp() {
        let plot = Rectangle::new(Point::ORIGIN, Size::new(800.0, 100.0));
        let pts = vec![
            CurvePoint { temp: 35, duty: 25 },
            CurvePoint { temp: 75, duty: 70 },
            CurvePoint { temp: 99, duty: 40 },
        ];
        let expected_d = 70.0 + (40.0 - 70.0) * ((SAFETY_TEMP - 75.0) / (99.0 - 75.0));

        let mut curve = Vec::new();
        fill_curve_pts(&pts, plot, MIN_FAN_DUTY, &mut curve);
        assert_eq!(curve.len(), 6);
        assert!((curve[3].x - to_screen(plot, SAFETY_TEMP, expected_d).x).abs() < 1e-3);
        assert!((curve[3].y - to_screen(plot, SAFETY_TEMP, expected_d).y).abs() < 1e-3);
        assert_eq!(curve[4], to_screen(plot, SAFETY_TEMP, 100.0));
        assert_eq!(curve[5], to_screen(plot, TEMP_MAX, 100.0));

        let hyst = 3.0;
        let mut hpts = Vec::new();
        fill_hyst_pts(&pts, plot, hyst, MIN_FAN_DUTY, &mut hpts);
        assert_eq!(hpts.len(), 6);
        assert!((hpts[3].x - to_screen(plot, SAFETY_TEMP - hyst, expected_d).x).abs() < 1e-3);
        assert!((hpts[3].y - to_screen(plot, SAFETY_TEMP - hyst, expected_d).y).abs() < 1e-3);
        assert_eq!(hpts[4], to_screen(plot, SAFETY_TEMP - hyst, 100.0));
        assert_eq!(hpts[5], to_screen(plot, TEMP_MAX, 100.0));

        // First point already above SAFETY_TEMP still steps vertically at SAFETY_TEMP.
        let mut high = Vec::new();
        fill_curve_pts(
            &[CurvePoint { temp: 99, duty: 40 }],
            plot,
            MIN_FAN_DUTY,
            &mut high,
        );
        assert_eq!(high.len(), 4);
        assert_eq!(high[0], to_screen(plot, TEMP_MIN, 40.0));
        assert_eq!(high[1], to_screen(plot, SAFETY_TEMP, 40.0));
        assert_eq!(high[2], to_screen(plot, SAFETY_TEMP, 100.0));
        assert_eq!(high[3], to_screen(plot, TEMP_MAX, 100.0));
    }

    #[test]
    fn clamp_dragged_temp_never_exceeds_100_or_overlaps() {
        let high = vec![
            CurvePoint { temp: 99, duty: 90 },
            CurvePoint { temp: 99, duty: 95 },
        ];
        assert_eq!(clamp_dragged_temp(&high, 1, 100), 100);
        assert!(clamp_dragged_temp(&high, 1, 100) <= 100);

        let tight = vec![
            CurvePoint { temp: 40, duty: 30 },
            CurvePoint { temp: 41, duty: 40 },
            CurvePoint { temp: 42, duty: 50 },
        ];
        let clamped = clamp_dragged_temp(&tight, 1, 80);
        assert!((40..=42).contains(&clamped));
    }

    #[test]
    fn safety_short_label_respects_temp_unit() {
        assert_eq!(
            safety_short_label(TempUnit::C),
            format!("{:.0}°C+", SAFETY_TEMP)
        );
        assert_eq!(
            safety_short_label(TempUnit::F),
            format!("{:.0}°F+", TempUnit::F.convert(SAFETY_TEMP).round())
        );
    }

    #[test]
    fn hot_regime_header_gates_full_and_short_labels_by_width() {
        assert_eq!(hot_regime_header(31.9, TempUnit::C), None);
        assert_eq!(hot_regime_header(31.9, TempUnit::F), None);
        assert_eq!(hot_regime_header(32.0, TempUnit::C).as_deref(), Some("Hot"));
        assert_eq!(hot_regime_header(69.5, TempUnit::F).as_deref(), Some("Hot"));
        assert_eq!(hot_regime_header(87.9, TempUnit::C).as_deref(), Some("Hot"));
        assert_eq!(
            hot_regime_header(88.0, TempUnit::C).as_deref(),
            Some("Hot 85–95°")
        );
        assert_eq!(
            hot_regime_header(88.0, TempUnit::F).as_deref(),
            Some("Hot 185–203°")
        );
    }

    #[test]
    fn curve_canvas_supports_escape_revert_touch_drag_and_keyboard_nudging() {
        let initial = vec![
            CurvePoint { temp: 35, duty: 25 },
            CurvePoint { temp: 60, duty: 55 },
            CurvePoint { temp: 85, duty: 90 },
        ];
        let bounds = Rectangle::new(Point::new(20.0, 30.0), Size::new(600.0, 260.0));
        let plot = plot_rect(bounds);
        let p1_local = to_screen(plot, 60.0, 55.0);
        let p1_win = Point::new(bounds.x + p1_local.x, bounds.y + p1_local.y);

        let canvas = FanCurveCanvas {
            points: &initial,
            current_temp: Some(50.0),
            current_duty: 45,
            min_fan_duty: MIN_FAN_DUTY,
            temp_unit: TempUnit::C,
            palette: DesignId::Aurora.palette(),
            accent_override: None,
            hysteresis_c: 3.0,
            anim_t: 0.0,
            ghost_points: None,
        };
        let mut state = CurveDragState::default();

        // Touch-press middle node, drag it to a new position, then press Escape -> reverts to initial!
        let (m0, _, cap0) = canvas.handle_event(
            &mut state,
            &Event::Touch(touch::Event::FingerPressed {
                id: touch::Finger(1),
                position: p1_win,
            }),
            bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(m0.is_none() && cap0);
        assert_eq!(state.dragging_idx, Some(1));
        assert_eq!(state.selected_idx, Some(1));

        let moved_local = to_screen(plot, 70.0, 80.0);
        let (m1, _, _) = canvas.handle_event(
            &mut state,
            &Event::Touch(touch::Event::FingerMoved {
                id: touch::Finger(1),
                position: Point::new(bounds.x + moved_local.x, bounds.y + moved_local.y),
            }),
            bounds,
            mouse::Cursor::Unavailable,
        );
        let Some(CurveMessage::PointsChanged(dragged_pts)) = m1 else {
            panic!("expected PointsChanged on touch drag");
        };
        assert_eq!(dragged_pts[1].temp, 70);
        assert_eq!(dragged_pts[1].duty, 80);

        let dragged_canvas = FanCurveCanvas {
            points: &dragged_pts,
            ..canvas
        };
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
            dragged_canvas.handle_event(&mut state, &esc, bounds, mouse::Cursor::Unavailable);
        assert!(cap_rev);
        assert_eq!(state.dragging_idx, None);
        assert_eq!(m_rev, Some(CurveMessage::PointsChanged(initial.clone())));

        // Keyboard ']' cycles selection 1 -> 2, and Shift+ArrowUp nudges duty by +5%
        let cycle_next = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character("]".into()),
            modified_key: keyboard::Key::Character("]".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::BracketRight),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        let (_, redraw, cap_cyc) =
            canvas.handle_event(&mut state, &cycle_next, bounds, mouse::Cursor::Unavailable);
        assert!(redraw && cap_cyc);
        assert_eq!(state.selected_idx, Some(2));

        let shift_up = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            modified_key: keyboard::Key::Named(keyboard::key::Named::ArrowUp),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowUp),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::SHIFT,
            text: None,
            repeat: false,
        });
        let (m_nudge, _, cap_nudge) =
            canvas.handle_event(&mut state, &shift_up, bounds, mouse::Cursor::Unavailable);
        assert!(cap_nudge);
        let Some(CurveMessage::PointsChanged(nudged)) = m_nudge else {
            panic!("expected PointsChanged on Shift+ArrowUp");
        };
        assert_eq!(nudged[2].duty, 95);
    }

    #[test]
    fn curve_canvas_respects_configurable_zero_rpm_min_fan_duty() {
        let bounds = Rectangle::new(Point::ORIGIN, Size::new(600.0, 260.0));
        let plot = plot_rect(bounds);
        let bottom_pt = Point::new(plot.x + 40.0, plot.y + plot.height + 20.0);

        // Default 20% floor clamps screen y below plot bottom to 20%.
        assert_eq!(from_screen(plot, bottom_pt, MIN_FAN_DUTY).1, MIN_FAN_DUTY);
        // Zero-RPM 0% floor lets points drag all the way down to 0%.
        assert_eq!(from_screen(plot, bottom_pt, 0).1, 0);
        // Custom 10% floor clamps at 10%.
        assert_eq!(from_screen(plot, bottom_pt, 10).1, 10);

        let pts = vec![
            CurvePoint { temp: 35, duty: 2 },
            CurvePoint { temp: 65, duty: 50 },
        ];
        let zero_canvas = FanCurveCanvas {
            points: &pts,
            current_temp: Some(30.0),
            current_duty: 0,
            min_fan_duty: 0,
            temp_unit: TempUnit::C,
            palette: DesignId::Aurora.palette(),
            accent_override: None,
            hysteresis_c: 2.0,
            anim_t: 0.0,
            ghost_points: None,
        };
        let mut state = CurveDragState {
            selected_idx: Some(0),
            ..CurveDragState::default()
        };
        let shift_down = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::ArrowDown),
            modified_key: keyboard::Key::Named(keyboard::key::Named::ArrowDown),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::ArrowDown),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::SHIFT,
            text: None,
            repeat: false,
        });
        let (msg, _, _) =
            zero_canvas.handle_event(&mut state, &shift_down, bounds, mouse::Cursor::Unavailable);
        let Some(CurveMessage::PointsChanged(updated)) = msg else {
            panic!("expected PointsChanged on Shift+ArrowDown to 0%");
        };
        assert_eq!(updated[0].duty, 0);
    }
}
