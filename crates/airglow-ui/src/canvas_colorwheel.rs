//! Interactive GPU-rendered HSV Color Wheel (`ColorWheelCanvas`) backed by a cached
//! pixel-perfect 256×256 anti-aliased RGBA Hue-Saturation texture, recessed plum-glass bezel,
//! glowing selector puck, and responsive click-and-drag RGB picking.
//!
//! With motion, the puck slides to a colour picked elsewhere (a swatch, the hex field, a
//! profile) instead of jumping: it lifts a little while it travels, blends its fill from the
//! old colour to the new one and lands with a small overshoot. Dragging on the wheel itself
//! always tracks the pointer directly.

use std::cell::Cell;
use std::f32::consts::PI;
use std::sync::OnceLock;
use std::time::Instant;

use airglow_core::config::{DesignId, DesignPalette};
use airglow_core::effects::hsv_to_rgb;
use iced::mouse;
use iced::touch;
use iced::widget::canvas::{
    self, Action, Event, Geometry, LineCap, Path, Stroke, path::Arc,
};
use iced::widget::{container, image, stack};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Theme, keyboard, window};

use crate::motion::{self, MotionLevel};
use crate::theme::{rgb, rgba};

/// Lazily builds a single `256×256` supersampled, anti-aliased RGBA Hue-Saturation disc texture
/// shared across all `ColorWheelCanvas` instances (zero polygonal wedge seams, 1 GPU quad).
fn hsv_wheel_handle() -> &'static image::Handle {
    static HANDLE: OnceLock<image::Handle> = OnceLock::new();
    HANDLE.get_or_init(|| {
        const DIM: u32 = 256;
        let mut pixels = vec![0u8; (DIM * DIM * 4) as usize];
        let center = (DIM as f32 - 1.0) * 0.5;
        let radius = center - 1.5;
        let max_r = radius + 0.75;
        let max_r2 = max_r * max_r;
        let inv_r = 1.0 / radius;
        let inv_2pi = 1.0 / (2.0 * PI);

        for y in 0..DIM {
            let dy = y as f32 - center;
            let dy2 = dy * dy;
            for x in 0..DIM {
                let dx = x as f32 - center;
                let d2 = dx * dx + dy2;
                if d2 >= max_r2 {
                    continue;
                }
                let dist = d2.sqrt();
                let edge_alpha = (max_r - dist).clamp(0.0, 1.0);
                if edge_alpha <= 0.001 {
                    continue;
                }
                let sat = (dist * inv_r).clamp(0.0, 1.0);
                // Smooth gentle saturation curve matching visual perception without hard center spot
                let hue = (dy.atan2(dx) * inv_2pi).rem_euclid(1.0);
                let [r, g, b] = hsv_to_rgb(hue, sat, 1.0);
                let idx = ((y * DIM + x) * 4) as usize;
                pixels[idx] = (r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                pixels[idx + 1] = (g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                pixels[idx + 2] = (b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                pixels[idx + 3] = (edge_alpha * 255.0 + 0.5) as u8;
            }
        }
        image::Handle::from_rgba(DIM, DIM, pixels)
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ColorWheelMessage {
    PickRgb([u8; 3]),
}

pub struct ColorWheelCanvas {
    pub rgb: [u8; 3],
    pub palette: DesignPalette,
    pub accent_override: Option<[u8; 3]>,
    /// How long the puck takes to slide to a new colour (0: it jumps).
    pub knob_secs: f32,
    /// Land with a small overshoot (Full motion).
    pub knob_overshoot: bool,
}

/// Puck travel kept in the canvas state: where it set off from (offset from the centre as a
/// fraction of the usable radius, and its fill), the colour it is headed for and when it left
/// (`None` once it has landed).
#[derive(Debug, Clone, Copy)]
struct Knob {
    from: (f32, f32),
    from_col: Color,
    to: [u8; 3],
    since: Option<Instant>,
}

/// Puck offset from the centre for `c`, as a fraction of the usable radius.
fn knob_offset(c: [u8; 3]) -> (f32, f32) {
    let (h, s, _v) = rgb_to_hsv(c);
    let angle = h * 2.0 * PI;
    (angle.cos() * s, angle.sin() * s)
}

fn rgb_color(c: [u8; 3]) -> Color {
    Color::from_rgb8(c[0], c[1], c[2])
}

impl Knob {
    fn resting(c: [u8; 3]) -> Self {
        Self {
            from: knob_offset(c),
            from_col: rgb_color(c),
            to: c,
            since: None,
        }
    }

    /// Linear travel progress (1 once landed).
    fn progress(&self, now: Instant, secs: f32) -> f32 {
        match self.since {
            Some(t0) if secs > 0.0 => {
                (now.saturating_duration_since(t0).as_secs_f32() / secs).clamp(0.0, 1.0)
            }
            _ => 1.0,
        }
    }

    /// Offset, fill and lift (0..1, highest mid-flight) of the puck at `now`.
    fn at(&self, now: Instant, secs: f32, overshoot: bool) -> ((f32, f32), Color, f32) {
        let p = self.progress(now, secs);
        let to = knob_offset(self.to);
        let to_col = rgb_color(self.to);
        if p >= 1.0 {
            return (to, to_col, 0.0);
        }
        let e = if overshoot {
            motion::ease_out_back(p)
        } else {
            motion::ease_out(p)
        };
        let raw_pos = (
            self.from.0 + (to.0 - self.from.0) * e,
            self.from.1 + (to.1 - self.from.1) * e,
        );
        let mag = raw_pos.0.hypot(raw_pos.1);
        let (pos, sat) = if mag > 1.0 {
            ((raw_pos.0 / mag, raw_pos.1 / mag), 1.0)
        } else {
            (raw_pos, mag)
        };
        // The puck shows the colour it is passing over (brightness blending from the old
        // colour to the new), rather than a muddy mix of the two ends.
        let value = |c: Color| c.r.max(c.g).max(c.b);
        let v = value(self.from_col) + (value(to_col) - value(self.from_col)) * motion::ease_out(p);
        let hue = (pos.1.atan2(pos.0) / (2.0 * PI)).rem_euclid(1.0);
        let [r, g, b] = hsv_to_rgb(hue, sat, v.clamp(0.0, 1.0));
        let col = Color::from_rgb(r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
        (pos, col, (PI * p).sin())
    }
}

struct ColorWheelBezel {
    palette: DesignPalette,
    accent_override: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WheelStaticKey {
    w_half: i32,
    h_half: i32,
    ground: u32,
    well: u32,
    line: u32,
    brass: u32,
    accent_override: Option<[u8; 3]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WheelPuckKey {
    w_half: i32,
    h_half: i32,
    px_q: i32,
    py_q: i32,
    lift_q: i32,
    col_rgb: [u8; 3],
    dragging: bool,
    glass: bool,
    is_light: bool,
    ground: u32,
}

#[derive(Default)]
struct BezelState {
    cache: canvas::Cache,
    key: Cell<Option<WheelStaticKey>>,
}

impl<Message> canvas::Program<Message> for ColorWheelBezel {
    type State = BezelState;

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let (center, radius) = wheel_geometry(bounds);
        let p = self.palette;
        let firefly = is_firefly_palette(p);
        let accent = resolve_accent(p, self.accent_override);

        let key = static_cache_key(bounds, p, self.accent_override);
        if state.key.get() != Some(key) {
            state.cache.clear();
            state.key.set(Some(key));
        }

        let bezel = state.cache.draw(renderer, bounds.size(), |frame| {
            if is_glass_palette(p) {
                // Frosted glass: a soft contact shadow, a smoky translucent recess ring that
                // lets the backdrop glow through, and a hairline of light on its outer edge.
                frame.fill(
                    &Path::circle(Point::new(center.x, center.y + 2.0), radius + 5.5),
                    Color::from_rgba(0.0, 0.0, 0.02, 0.22),
                );
                frame.fill(
                    &Path::circle(center, radius + 4.5),
                    Color::from_rgba(0.0, 0.0, 0.02, 0.26),
                );
                frame.stroke(
                    &Path::circle(center, radius + 4.5),
                    Stroke::default()
                        .with_color(Color::from_rgba(1.0, 1.0, 1.0, 0.22))
                        .with_width(1.0),
                );
                return;
            }
            frame.fill(
                &Path::circle(Point::new(center.x, center.y + 1.5), radius + 5.2),
                Color::from_rgba(0.02, 0.01, 0.05, 0.42),
            );
            let bezel_col = if firefly {
                Color::from_rgb8(24, 19, 36)
            } else {
                rgb(p.well)
            };
            frame.fill(&Path::circle(center, radius + 4.5), bezel_col);
            frame.stroke(
                &Path::circle(center, radius + 4.5),
                Stroke::default()
                    .with_color(Color { a: 0.40, ..accent })
                    .with_width(1.1),
            );
        });
        vec![bezel]
    }
}

/// Complete layered HSV Color Wheel widget:
/// Layer 0: Cached recessed plum/glass bezel
/// Layer 1: Cached pixel-perfect 256×256 smooth anti-aliased RGBA HSV disc
/// Layer 2: Interactive `ColorWheelCanvas` (glass catchlight, outer halo & glowing selector puck ALWAYS on top)
///
/// The puck jumps to new colours; [`color_wheel_view_eased`] slides it.
pub fn color_wheel_view<'a>(
    rgb: [u8; 3],
    palette: DesignPalette,
    accent_override: Option<[u8; 3]>,
    size: f32,
) -> Element<'a, ColorWheelMessage> {
    wheel(rgb, palette, accent_override, size, 0.0, false)
}

/// [`color_wheel_view`] whose puck slides to a colour picked elsewhere, following the Motion
/// setting (a quick glide with a small landing overshoot on Full, a shorter plain ease on
/// Reduced, a jump when off).
pub fn color_wheel_view_eased<'a>(
    rgb: [u8; 3],
    palette: DesignPalette,
    accent_override: Option<[u8; 3]>,
    size: f32,
    level: MotionLevel,
) -> Element<'a, ColorWheelMessage> {
    let (secs, overshoot) = match level {
        MotionLevel::Full => (0.38, true),
        MotionLevel::Reduced => (0.2, false),
        MotionLevel::Off => (0.0, false),
    };
    wheel(rgb, palette, accent_override, size, secs, overshoot)
}

fn wheel<'a>(
    rgb: [u8; 3],
    palette: DesignPalette,
    accent_override: Option<[u8; 3]>,
    size: f32,
    knob_secs: f32,
    knob_overshoot: bool,
) -> Element<'a, ColorWheelMessage> {
    let radius = (size * 0.5 - 11.5).max(16.0);
    let disc_d = radius * 2.0;

    let bezel = iced::widget::canvas(ColorWheelBezel {
        palette,
        accent_override,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size));

    let disc = container(
        image(hsv_wheel_handle())
            .width(Length::Fixed(disc_d))
            .height(Length::Fixed(disc_d)),
    )
    .width(Length::Fixed(size))
    .height(Length::Fixed(size))
    .center_x(Length::Fixed(size))
    .center_y(Length::Fixed(size));

    let overlay = iced::widget::canvas(ColorWheelCanvas {
        rgb,
        palette,
        accent_override,
        knob_secs,
        knob_overshoot,
    })
    .width(Length::Fixed(size))
    .height(Length::Fixed(size));

    stack![bezel, disc, overlay]
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .into()
}

#[derive(Default)]
pub struct ColorWheelState {
    dragging: bool,
    drag_origin_rgb: Option<[u8; 3]>,
    wheel_cache: canvas::Cache,
    wheel_key: Cell<Option<WheelStaticKey>>,
    puck_cache: canvas::Cache,
    puck_key: Cell<Option<WheelPuckKey>>,
    resting_rgb: Cell<Option<[u8; 3]>>,
    resting_offset: Cell<(f32, f32)>,
    knob: Option<Knob>,
}

/// Aurora's frosted glass. The wheel only receives the palette, so match Aurora's fixed
/// surface tones (the live accent only ever changes `brass` / `brass_hi`).
fn is_glass_palette(p: DesignPalette) -> bool {
    let a = DesignId::Aurora.palette();
    p.ground == a.ground && p.panel == a.panel && p.well == a.well
}

fn is_firefly_palette(p: DesignPalette) -> bool {
    !is_glass_palette(p) && (p.ground == 0x221d30 || p.radius_panel >= 15.0)
}

fn resolve_accent(p: DesignPalette, accent_override: Option<[u8; 3]>) -> Color {
    if let Some([r, g, b]) = accent_override {
        Color::from_rgb8(r, g, b)
    } else if is_firefly_palette(p) {
        Color::from_rgb8(242, 169, 196)
    } else {
        rgb(p.brass)
    }
}

fn wheel_geometry(bounds: Rectangle) -> (Point, f32) {
    let center = Point::new(bounds.width * 0.5, bounds.height * 0.5);
    // Reserve 11.5px rim margin for the recessed bezel + 4-ring outer jewel ambient halo
    let radius = (bounds.width.min(bounds.height) * 0.5 - 11.5).max(16.0);
    (center, radius)
}

fn rgb_to_hsv(c: [u8; 3]) -> (f32, f32, f32) {
    let r = c[0] as f32 / 255.0;
    let g = c[1] as f32 / 255.0;
    let b = c[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let h = if delta < 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if (max - g).abs() < 1e-5 {
        (((b - r) / delta) + 2.0) / 6.0
    } else {
        (((r - g) / delta) + 4.0) / 6.0
    };
    let s = if max < 1e-5 { 0.0 } else { delta / max };
    (h.rem_euclid(1.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

fn pick_rgb_at(bounds: Rectangle, pos: Point) -> [u8; 3] {
    let (center, radius) = wheel_geometry(bounds);
    let dx = pos.x - center.x;
    let dy = pos.y - center.y;
    let dist = (dx * dx + dy * dy).sqrt();
    let sat = (dist / radius).clamp(0.0, 1.0);
    let hue = (dy.atan2(dx) / (2.0 * PI)).rem_euclid(1.0);
    let [r, g, b] = hsv_to_rgb(hue, sat, 1.0);
    [
        (r.clamp(0.0, 1.0) * 255.0).round() as u8,
        (g.clamp(0.0, 1.0) * 255.0).round() as u8,
        (b.clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

fn static_cache_key(
    bounds: Rectangle,
    p: DesignPalette,
    accent_override: Option<[u8; 3]>,
) -> WheelStaticKey {
    WheelStaticKey {
        w_half: (bounds.width * 2.0).round() as i32,
        h_half: (bounds.height * 2.0).round() as i32,
        ground: p.ground,
        well: p.well,
        line: p.line,
        brass: p.brass,
        accent_override,
    }
}

impl ColorWheelCanvas {
    fn handle_event(
        &self,
        state: &mut ColorWheelState,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> (Option<ColorWheelMessage>, bool, bool) {
        match event {
            // Every frame starts here: notice a new colour and keep frames coming while the
            // puck travels. Picks from dragging on the wheel follow the pointer at once.
            Event::Window(window::Event::RedrawRequested(_)) => {
                // Fast path when puck is already resting on `self.rgb`: zero syscalls/trig.
                if let Some(k) = state.knob
                    && k.to == self.rgb
                    && k.since.is_none()
                {
                    return (None, false, false);
                }
                let now = Instant::now();
                let knob = match state.knob {
                    Some(k) if k.to == self.rgb => k,
                    Some(k) if !state.dragging && self.knob_secs > 0.0 => {
                        let (from, from_col, _) = k.at(now, self.knob_secs, self.knob_overshoot);
                        Knob {
                            from,
                            from_col,
                            to: self.rgb,
                            since: Some(now),
                        }
                    }
                    _ => Knob::resting(self.rgb),
                };
                let travelling = knob.progress(now, self.knob_secs) < 1.0;
                state.knob = Some(if travelling {
                    knob
                } else {
                    Knob { since: None, ..knob }
                });
                if travelling {
                    return (None, true, false);
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pos) = cursor.position_in(bounds) {
                    let (center, radius) = wheel_geometry(bounds);
                    let dx = pos.x - center.x;
                    let dy = pos.y - center.y;
                    let max_r = radius + 6.0;
                    if dx * dx + dy * dy <= max_r * max_r {
                        state.dragging = true;
                        state.drag_origin_rgb = Some(self.rgb);
                        return (
                            Some(ColorWheelMessage::PickRgb(pick_rgb_at(bounds, pos))),
                            false,
                            true,
                        );
                    }
                }
            }
            Event::Touch(touch::Event::FingerPressed { position, .. }) => {
                if bounds.contains(*position) {
                    let pos = Point::new(position.x - bounds.x, position.y - bounds.y);
                    let (center, radius) = wheel_geometry(bounds);
                    let dx = pos.x - center.x;
                    let dy = pos.y - center.y;
                    let max_r = radius + 6.0;
                    if dx * dx + dy * dy <= max_r * max_r {
                        state.dragging = true;
                        state.drag_origin_rgb = Some(self.rgb);
                        return (
                            Some(ColorWheelMessage::PickRgb(pick_rgb_at(bounds, pos))),
                            false,
                            true,
                        );
                    }
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if state.dragging
                    && let Some(pos) = cursor.position_from(bounds.position())
                {
                    return (
                        Some(ColorWheelMessage::PickRgb(pick_rgb_at(bounds, pos))),
                        false,
                        true,
                    );
                }
            }
            Event::Touch(touch::Event::FingerMoved { position, .. }) if state.dragging => {
                let pos = Point::new(position.x - bounds.x, position.y - bounds.y);
                return (
                    Some(ColorWheelMessage::PickRgb(pick_rgb_at(bounds, pos))),
                    false,
                    true,
                );
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerLifted { .. })
                if state.dragging =>
            {
                state.dragging = false;
                state.drag_origin_rgb = None;
                return (None, false, true);
            }
            Event::Window(window::Event::Unfocused)
            | Event::Touch(touch::Event::FingerLost { .. })
                if state.dragging =>
            {
                state.dragging = false;
                state.drag_origin_rgb = None;
                return (None, true, false);
            }
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) if state.dragging => {
                state.dragging = false;
                if let Some(orig) = state.drag_origin_rgb.take() {
                    return (Some(ColorWheelMessage::PickRgb(orig)), false, true);
                }
                return (None, true, true);
            }
            _ => {}
        }
        (None, false, false)
    }
}

impl canvas::Program<ColorWheelMessage> for ColorWheelCanvas {
    type State = ColorWheelState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<ColorWheelMessage>> {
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
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let (center, radius) = wheel_geometry(bounds);
        let p = self.palette;

        // Layer 1 (CACHED): Crisp optical rim + inner specular bevel + top-left glass catchlight
        // (Rendered ABOVE the smooth 256×256 HSV disc layer in `color_wheel_view`.)
        let key = static_cache_key(bounds, p, self.accent_override);
        if state.wheel_key.get() != Some(key) {
            state.wheel_cache.clear();
            state.wheel_key.set(Some(key));
        }

        let glass = is_glass_palette(p);
        let static_wheel = state.wheel_cache.draw(renderer, bounds.size(), |frame| {
            // Glass: a lighter seam and a brighter bevel so the disc reads as set into frost.
            frame.stroke(
                &Path::circle(center, radius - 0.2),
                Stroke::default()
                    .with_color(Color::from_rgba(
                        0.05,
                        0.03,
                        0.10,
                        if glass { 0.30 } else { 0.44 },
                    ))
                    .with_width(1.2),
            );
            frame.stroke(
                &Path::circle(center, radius - 1.1),
                Stroke::default()
                    .with_color(Color::from_rgba(1.0, 1.0, 1.0, if glass { 0.30 } else { 0.24 }))
                    .with_width(0.9),
            );
            let catchlight = Path::new(|b| {
                b.arc(Arc {
                    center,
                    radius: radius - 1.3,
                    start_angle: iced::Radians(205.0_f32.to_radians()),
                    end_angle: iced::Radians(310.0_f32.to_radians()),
                });
            });
            frame.stroke(
                &catchlight,
                Stroke::default()
                    .with_color(Color::from_rgba(1.0, 1.0, 1.0, if glass { 0.40 } else { 0.46 }))
                    .with_width(1.1)
                    .with_line_cap(LineCap::Round),
            );
        });

        // Layer 2 (CACHED WHEN RESTING): Soft 4-ring luminous jewel halo + selector puck.
        // A travelling puck (or one whose new colour `update` hasn't seen yet) is drawn where
        // it is; a resting one reuses cached unit-disc offset + cached Geometry (0 tessellations).
        let travel = state
            .knob
            .filter(|k| self.knob_secs > 0.0 && (k.since.is_some() || k.to != self.rgb));
        let (current_col, col_rgb, puck, lift) = match travel {
            Some(k) => {
                let ((mut ox, mut oy), col, lift) =
                    k.at(Instant::now(), self.knob_secs, self.knob_overshoot);
                let mag = ox.hypot(oy);
                if mag > 1.0 {
                    ox /= mag;
                    oy /= mag;
                }
                let reach = radius - 2.0;
                let c8 = [
                    (col.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                    (col.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                    (col.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
                ];
                (
                    col,
                    c8,
                    Point::new(center.x + ox * reach, center.y + oy * reach),
                    lift,
                )
            }
            None => {
                let (ox, oy) = if state.resting_rgb.get() == Some(self.rgb) {
                    state.resting_offset.get()
                } else {
                    let off = knob_offset(self.rgb);
                    state.resting_rgb.set(Some(self.rgb));
                    state.resting_offset.set(off);
                    off
                };
                let reach = radius - 2.0;
                (
                    Color::from_rgb8(self.rgb[0], self.rgb[1], self.rgb[2]),
                    self.rgb,
                    Point::new(center.x + ox * reach, center.y + oy * reach),
                    0.0,
                )
            }
        };

        let pkey = WheelPuckKey {
            w_half: key.w_half,
            h_half: key.h_half,
            px_q: (puck.x * 4.0).round() as i32,
            py_q: (puck.y * 4.0).round() as i32,
            lift_q: (lift * 64.0).round() as i32,
            col_rgb,
            dragging: state.dragging,
            glass,
            is_light: p.is_light,
            ground: p.ground,
        };
        if state.puck_key.get() != Some(pkey) {
            state.puck_cache.clear();
            state.puck_key.set(Some(pkey));
        }

        let puck_geom = state.puck_cache.draw(renderer, bounds.size(), |frame| {
            // Soft outer ambient jewel halo fading outward over 4 concentric rings (subtler on light themes)
            // Glass: a gentler, more even glow that starts just outside the light-edged bezel.
            let halo_scale = if p.is_light { 0.56 } else { 1.0 };
            let halo_rings: &[(f32, f32, f32)] = if glass {
                &[
                    (5.6, 1.8, 0.20),
                    (7.1, 1.8, 0.13),
                    (8.6, 1.8, 0.075),
                    (10.1, 1.8, 0.035),
                ]
            } else {
                &[
                    (5.1, 2.3, 0.30),
                    (6.8, 2.1, 0.20),
                    (8.4, 1.9, 0.11),
                    (10.0, 1.6, 0.05),
                ]
            };
            for &(dr, w_ring, base_a) in halo_rings {
                frame.stroke(
                    &Path::circle(center, radius + dr),
                    Stroke::default()
                        .with_color(Color {
                            a: (base_a * halo_scale).clamp(0.0, 0.35),
                            ..current_col
                        })
                        .with_width(w_ring),
                );
            }

            // In flight the puck lifts: a touch larger, its shadow dropping further and softer.
            let puck_r = if state.dragging { 8.2 } else { 6.8 } + 1.4 * lift;
            if state.dragging {
                frame.fill(
                    &Path::circle(puck, puck_r + 5.5),
                    Color {
                        a: 0.26,
                        ..current_col
                    },
                );
            }
            // Soft drop shadow beneath selector puck
            frame.fill(
                &Path::circle(Point::new(puck.x, puck.y + 1.4 + 2.2 * lift), puck_r + 1.8),
                Color::from_rgba(
                    0.0,
                    0.0,
                    0.0,
                    (if glass { 0.38 } else { 0.48 }) * (1.0 - 0.35 * lift),
                ),
            );
            // Selected RGB fill + crisp dark outer hairline + white ring
            frame.fill(&Path::circle(puck, puck_r), current_col);
            frame.stroke(
                &Path::circle(puck, puck_r + 1.0),
                Stroke::default()
                    .with_color(rgba(p.ground, 0.78))
                    .with_width(1.3),
            );
            frame.stroke(
                &Path::circle(puck, puck_r),
                Stroke::default().with_color(Color::WHITE).with_width(2.1),
            );
        });

        vec![static_wheel, puck_geom]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            return mouse::Interaction::Grabbing;
        }
        if let Some(pos) = cursor.position_in(bounds) {
            let (center, radius) = wheel_geometry(bounds);
            let dx = pos.x - center.x;
            let dy = pos.y - center.y;
            let max_r = radius + 5.0;
            if dx * dx + dy * dy <= max_r * max_r {
                return mouse::Interaction::Crosshair;
            }
        }
        mouse::Interaction::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn back_ease_travel_stays_within_unit_disc() {
        let start = Instant::now();
        let secs = 0.38;
        let pairs = [
            ([0, 255, 255], [255, 0, 0]),
            ([255, 0, 0], [0, 255, 255]),
            ([0, 255, 0], [255, 0, 255]),
            ([255, 255, 0], [0, 0, 255]),
        ];
        for (from_rgb, to_rgb) in pairs {
            let knob = Knob {
                from: knob_offset(from_rgb),
                from_col: rgb_color(from_rgb),
                to: to_rgb,
                since: Some(start),
            };
            for step in 0..=200 {
                let t = step as f32 / 200.0;
                let now = start + Duration::from_secs_f32(t * secs);
                let ((ox, oy), _, _) = knob.at(now, secs, true);
                let r = ox.hypot(oy);
                assert!(
                    r <= 1.0 + 1e-5,
                    "puck overshot unit disc at t={t} ({from_rgb:?} -> {to_rgb:?}): r={r}"
                );
            }
        }
    }

    #[test]
    fn unfocus_and_escape_cancel_active_drag() {
        let wheel = ColorWheelCanvas {
            rgb: [255, 128, 64],
            palette: DesignId::Aurora.palette(),
            accent_override: None,
            knob_secs: 0.0,
            knob_overshoot: false,
        };
        let bounds = Rectangle::new(Point::ORIGIN, iced::Size::new(200.0, 200.0));
        let esc = Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Escape),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });

        let mut state = ColorWheelState::default();
        assert!(
            <ColorWheelCanvas as canvas::Program<ColorWheelMessage>>::update(
                &wheel,
                &mut state,
                &esc,
                bounds,
                mouse::Cursor::Unavailable,
            )
            .is_none()
        );

        state.dragging = true;
        let act = <ColorWheelCanvas as canvas::Program<ColorWheelMessage>>::update(
            &wheel,
            &mut state,
            &Event::Window(window::Event::Unfocused),
            bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(!state.dragging);
        assert!(act.is_some());

        state.dragging = true;
        state.drag_origin_rgb = Some([12, 34, 56]);
        let (msg, _, cap) = wheel.handle_event(&mut state, &esc, bounds, mouse::Cursor::Unavailable);
        assert!(!state.dragging);
        assert!(cap);
        assert_eq!(msg, Some(ColorWheelMessage::PickRgb([12, 34, 56])));

        // Touch drag + Escape revert works even when canvas bounds are offset in the window
        let offset_bounds = Rectangle::new(Point::new(50.0, 80.0), iced::Size::new(200.0, 200.0));
        let (pick_msg, _, pick_cap) = wheel.handle_event(
            &mut state,
            &Event::Touch(touch::Event::FingerPressed {
                id: touch::Finger(1),
                position: Point::new(150.0, 180.0),
            }),
            offset_bounds,
            mouse::Cursor::Unavailable,
        );
        assert!(state.dragging);
        assert!(pick_cap);
        assert!(pick_msg.is_some());

        let (rev_msg, _, _) =
            wheel.handle_event(&mut state, &esc, offset_bounds, mouse::Cursor::Unavailable);
        assert!(!state.dragging);
        assert_eq!(rev_msg, Some(ColorWheelMessage::PickRgb([255, 128, 64])));
    }
}
