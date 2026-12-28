//! Full-viewport Widescreen Lighting Atelier (Uncluttered Interactive Rig Hero Stage with
//! clickable Zone Filter Pill Strip, calm 3-tab Browse Gallery for Effects / Harmonies / Studio
//! Looks, understated 2-column Quick Profiles pill grid, and airy Effect Inspector with 156px
//! ColorWheel + hairline-separated Colour Studio and Controls).
//!
//! Motion: gallery tiles rise into place in a diagonal wave on page entry; when the lighting
//! changes (profile, effect, colour, lights on) the selected tiles pop and glow, a soft band of
//! light sweeps across the rig, and the colour wheel's knob slides to the new colour.

use std::borrow::Cow;
use std::f32::consts::FRAC_PI_2;

use airglow_core::config::{
    DesignId, SceneConfig, TempSource, ZoneOverride, is_builtin_preset, preset_save_target,
};
use airglow_core::effects::{ColorHarmony, EffectId, HARMONIES, SceneParams};
use airglow_core::engine::EngineCommand;
use airglow_core::geometry::{
    CANVAS_H, CANVAS_W, LayoutEdit, PcLayout, PcPreset, PlacementEdit, ZoneLayout, ZoneMount,
};
use airglow_core::journeys;
use iced::border::Radius;
use iced::gradient::Linear;
use iced::widget::{
    Column, Row, Space, button, checkbox, column, container, row, slider, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Gradient, Length, Padding, Radians, Shadow,
    Vector,
};

use crate::canvas_ambient::{AudioVisualizerCanvas, UiIcon, icon_canvas};
use crate::canvas_colorwheel::{ColorWheelMessage, color_wheel_view_eased};
use crate::canvas_stage::{CaseStageCanvas, StageFlare, StageMessage};
use crate::canvas_widgets::EffectThumbCanvas;
use crate::motion::MotionLevel;
use crate::theme::{self, DesignTokens};
use crate::views::{CURATED_SWATCHES, color_dot, pill_toggle, status_dot, truncate_str};
use crate::views_palette::{
    FlarePulse, ascii_contains_ignore_case, flare_pulse, mix, shift, watch_text_input,
};
use crate::{AirglowApp, Message, SceneParamPatch};

/// A selected zone must get a copy, including its own Studio layers. Sending
/// ApplyHarmony here would silently recolour every unpinned light on the rig.
pub(super) fn harmony_command(
    scene: &SceneConfig,
    zone: Option<&str>,
    idx: usize,
    harmony: &ColorHarmony,
) -> EngineCommand {
    let Some(id) = zone else {
        return EngineCommand::ApplyHarmony(idx);
    };
    let mut target = scene
        .zone_overrides
        .get(id)
        .cloned()
        .unwrap_or_else(|| ZoneOverride {
            effect: scene.effect,
            params: scene.params.clone(),
            studio_stack: None,
        });
    let colours = harmony.colors;
    target.params.colors = colours.to_vec();
    target.params.color = colours[0];
    target.params.secondary = colours[1];
    target.params.hot_color = colours[2];
    if target.effect == EffectId::Studio {
        let stack = target
            .studio_stack
            .get_or_insert_with(|| scene.studio_stack.clone());
        for (i, layer) in stack.layers.iter_mut().enumerate() {
            layer.color = colours[i % colours.len()];
            layer.secondary = colours[(i + 1) % colours.len()];
        }
    }
    EngineCommand::SetZoneOverride {
        zone_id: id.to_string(),
        override_cfg: target,
    }
}

// Keep the inspector in step with render_effect_into. A gradient's first two
// stops can differ from the single-colour defaults, especially on old profiles.
// The Aurora and Firefly fallback palettes are the renderer's RGB floats rounded
// to bytes. Materialise them only on the first direct edit of a fallback colour.
const AURORA_DEFAULT: [[u8; 3]; 3] = [[66, 245, 184], [245, 143, 179], [143, 92, 255]];
const FIREFLY_DEFAULT: [[u8; 3]; 3] = [[255, 196, 122], [245, 143, 176], [166, 235, 204]];

fn fallback_palette(effect: EffectId, p: &SceneParams) -> Option<[[u8; 3]; 3]> {
    match effect {
        EffectId::Aurora if p.colors.len() < 2 => Some(AURORA_DEFAULT),
        EffectId::FireflySwarm if p.colors.len() < 3 => Some(FIREFLY_DEFAULT),
        _ => None,
    }
}

pub(super) fn primary_colour(effect: EffectId, p: &SceneParams) -> [u8; 3] {
    if let Some(colours) = fallback_palette(effect, p) {
        return colours[0];
    }
    match effect {
        EffectId::Aurora | EffectId::FireflySwarm | EffectId::Gradient | EffectId::MeteorShower
            if p.colors.len() >= 2 =>
        {
            p.colors[0]
        }
        _ => p.color,
    }
}

fn secondary_colour(effect: EffectId, p: &SceneParams) -> [u8; 3] {
    if let Some(colours) = fallback_palette(effect, p) {
        return colours[1];
    }
    match effect {
        EffectId::Aurora | EffectId::FireflySwarm | EffectId::Gradient | EffectId::MeteorShower
            if p.colors.len() >= 2 =>
        {
            p.colors[1]
        }
        EffectId::Temperature | EffectId::MeteorShower => p.hot_color,
        _ => p.secondary,
    }
}

pub(super) fn set_primary_colour(effect: EffectId, p: &mut SceneParams, colour: [u8; 3]) {
    if let Some(colours) = fallback_palette(effect, p) {
        p.colors = colours.to_vec();
    }
    p.color = colour;
    if let Some(first) = p.colors.first_mut() {
        *first = colour;
    }
}

pub(super) fn set_secondary_colour(effect: EffectId, p: &mut SceneParams, colour: [u8; 3]) {
    if effect == EffectId::Temperature || (effect == EffectId::MeteorShower && p.colors.len() < 2) {
        p.hot_color = colour;
        return;
    }
    if let Some(colours) = fallback_palette(effect, p) {
        p.colors = colours.to_vec();
    }
    p.secondary = colour;
    if let Some(second) = p.colors.get_mut(1) {
        *second = colour;
    }
}

pub(super) fn swap_colours(effect: EffectId, p: &mut SceneParams) {
    let primary = primary_colour(effect, p);
    let secondary = secondary_colour(effect, p);
    set_primary_colour(effect, p, secondary);
    set_secondary_colour(effect, p, primary);
}

/// The lighting flare as felt on this page: only while the lights are on, so switching them
/// off doesn't pop anything.
fn lighting_pulse(app: &AirglowApp) -> FlarePulse {
    if app.snapshot.effective_scene.on {
        flare_pulse(app)
    } else {
        FlarePulse::default()
    }
}

/// Gallery tile motion: on page entry tiles rise and grow into place in a diagonal wave
/// (`wave` = row + column); the selected tile pops (`pop`) when the lighting changes.
/// Full motion only for the movement; settled tiles draw untouched.
fn tile_motion<'a>(
    app: &AirglowApp,
    tile: impl Into<Element<'a, Message>>,
    wave: usize,
    pop: f32,
) -> Element<'a, Message> {
    if app.motion.level != MotionLevel::Full {
        return tile.into();
    }
    let s = app.motion.stagger(wave);
    if s >= 0.999 && pop <= 0.0 {
        return tile.into();
    }
    shift(
        tile,
        Vector::new(0.0, (1.0 - s) * 12.0),
        (0.96 + 0.04 * s) * (1.0 + 0.035 * pop),
    )
}

/// A selected tile's frame catching the flare: its ring brighter and a touch thicker at the
/// pop, with a glow in the accent. No pulse leaves the frame untouched.
fn flare_frame(border: &mut Border, shadow: &mut Shadow, accent: Color, pulse: FlarePulse) {
    if pulse.glow <= 0.0 && pulse.pop <= 0.0 {
        return;
    }
    border.color = mix(border.color, Color::WHITE, 0.45 * pulse.glow);
    border.width += pulse.pop;
    let glow_a = 0.55 * pulse.glow;
    if glow_a > shadow.color.a {
        *shadow = Shadow {
            color: Color {
                a: glow_a,
                ..accent
            },
            offset: Vector::ZERO,
            blur_radius: 6.0 + 18.0 * pulse.glow,
        };
    }
}

/// Evaluates frosted media tile styling using the frame's active `DesignTokens`.
fn eval_glass_tile_btn(
    active: bool,
    radius: f32,
    ring: f32,
    status: button::Status,
) -> button::Style {
    let t = theme::active_tokens();
    let p = t.p;
    let hovered = matches!(status, button::Status::Hovered);
    let pressed = matches!(status, button::Status::Pressed);
    let background = if pressed {
        Background::Color(theme::glass_shade(0.18))
    } else if active {
        Background::Gradient(Gradient::Linear(
            Linear::new(Radians(std::f32::consts::PI))
                .add_stop(0.0, theme::rgba(p.brass, if hovered { 0.22 } else { 0.17 }))
                .add_stop(1.0, theme::rgba(p.brass, if hovered { 0.12 } else { 0.08 })),
        ))
    } else if hovered {
        Background::Gradient(Gradient::Linear(
            Linear::new(Radians(std::f32::consts::PI))
                .add_stop(0.0, theme::glass_fill(0.15))
                .add_stop(1.0, theme::glass_fill(0.07)),
        ))
    } else {
        Background::Color(theme::glass_fill(0.04))
    };
    let border = if active {
        Border {
            color: theme::rgb(p.brass_hi),
            width: ring,
            radius: Radius::from(radius),
        }
    } else {
        theme::glass_edge(if hovered { 0.26 } else { 0.075 }, radius)
    };
    button::Style {
        background: Some(background),
        text_color: theme::rgb(p.ink),
        border,
        shadow: iced::Shadow::default(),
        snap: true,
    }
}

/// Zero-alloc button class for glass gallery tiles (`GLASS_TILE_R`, `GLASS_TILE_RING`),
/// falling back to a small flare closure only during the brief lighting-change pulse.
fn glass_gallery_tile_cls(
    active: bool,
    accent: Color,
    pulse: FlarePulse,
) -> button::StyleFn<'static, iced::Theme> {
    if !active {
        return Box::new(|_, status| {
            eval_glass_tile_btn(false, GLASS_TILE_R, GLASS_TILE_RING, status)
        });
    }
    if pulse.glow <= 0.0 && pulse.pop <= 0.0 {
        return Box::new(|_, status| {
            eval_glass_tile_btn(true, GLASS_TILE_R, GLASS_TILE_RING, status)
        });
    }
    Box::new(move |_, status| {
        let mut style = eval_glass_tile_btn(true, GLASS_TILE_R, GLASS_TILE_RING, status);
        flare_frame(&mut style.border, &mut style.shadow, accent, pulse);
        style
    })
}

/// Zero-alloc button class for glass quick-profile tiles (`radius = 12.0`, `ring = 1.5`).
fn glass_profile_tile_cls(
    active: bool,
    accent: Color,
    pulse: FlarePulse,
) -> button::StyleFn<'static, iced::Theme> {
    if !active {
        return Box::new(|_, status| eval_glass_tile_btn(false, 12.0, 1.5, status));
    }
    if pulse.glow <= 0.0 && pulse.pop <= 0.0 {
        return Box::new(|_, status| eval_glass_tile_btn(true, 12.0, 1.5, status));
    }
    Box::new(move |_, status| {
        let mut style = eval_glass_tile_btn(true, 12.0, 1.5, status);
        flare_frame(&mut style.border, &mut style.shadow, accent, pulse);
        style
    })
}

/// Zero-alloc button class for standard (non-glass) gallery tiles.
fn card_tile_cls(
    active: bool,
    accent: Color,
    pulse: FlarePulse,
) -> button::StyleFn<'static, iced::Theme> {
    if !active || (pulse.glow <= 0.0 && pulse.pop <= 0.0) {
        return theme::card_button_cls(active);
    }
    Box::new(move |th, status| {
        let mut style = theme::card_button(theme::active_tokens(), true)(th, status);
        flare_frame(&mut style.border, &mut style.shadow, accent, pulse);
        style
    })
}

/// A profile card frame (outside glass) with the flare applied when it is the active one.
/// Zero-alloc on settled frames.
fn profile_frame_cls(
    active: bool,
    accent: Color,
    pulse: FlarePulse,
) -> iced::widget::container::StyleFn<'static, iced::Theme> {
    if !active || (pulse.glow <= 0.0 && pulse.pop <= 0.0) {
        return theme::profile_card_frame_cls(active);
    }
    Box::new(move |th| {
        let mut style = theme::profile_card_frame(theme::active_tokens(), true)(th);
        flare_frame(&mut style.border, &mut style.shadow, accent, pulse);
        style
    })
}

/// Geist Medium: quiet labels and captions that still need a little presence.
fn ui_medium(design: DesignId) -> iced::Font {
    iced::Font {
        weight: iced::font::Weight::Medium,
        ..theme::ui_font(design)
    }
}

/// Radius and selection-ring width of the frosted gallery tiles.
const GLASS_TILE_R: f32 = 14.0;
const GLASS_TILE_RING: f32 = 2.0;

/// Soft smoky recess on glass (secondary colour tray, status strip): darker than the card,
/// no hard rim, so it sinks into the frost instead of sitting on it as a patch.
fn glass_recess(alpha: f32) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |_| iced::widget::container::Style {
        background: Some(Background::Color(theme::glass_shade(alpha))),
        border: theme::glass_edge(0.04, 12.0),
        ..Default::default()
    }
}

/// Swatch grid in fixed rows of `per_row` to avoid a ragged wrap.
fn swatch_grid<'a>(
    t: DesignTokens,
    colors: &[[u8; 3]],
    current: [u8; 3],
    size: f32,
    gap: f32,
    per_row: usize,
    on_pick: impl Fn([u8; 3]) -> Message,
) -> Element<'a, Message> {
    let mut grid = column![].spacing(gap);
    for chunk in colors.chunks(per_row.max(1)) {
        let mut r = row![].spacing(gap);
        for &col in chunk {
            r = r.push(
                button(Space::new().width(size).height(size))
                    .padding(0)
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size))
                    .style(theme::swatch_btn(col, current == col, t))
                    .on_press(on_pick(col)),
            );
        }
        grid = grid.push(r);
    }
    grid.into()
}

fn primary_label(effect: EffectId, draft: &str) -> &'static str {
    let digits = draft.trim().trim_start_matches('#');
    match airglow_core::config::parse_hex_rgb(draft) {
        None => "Use #RRGGBB",
        Some(_) if digits.len() == 3 => "Enter to apply",
        Some(_) if effect == EffectId::Temperature => "Cool colour",
        Some(_) if effect == EffectId::MeteorShower => "Head colour",
        Some(_) => "Primary colour",
    }
}

fn uses_picker(effect: EffectId) -> bool {
    matches!(
        effect,
        EffectId::Solid
            | EffectId::Breathing
            | EffectId::Gradient
            | EffectId::Comet
            | EffectId::Aurora
            | EffectId::FireflySwarm
            | EffectId::MeteorShower
            | EffectId::Temperature
            | EffectId::Pulse
    )
}

fn secondary_label(effect: EffectId) -> Option<&'static str> {
    match effect {
        EffectId::Temperature => Some("Hot colour"),
        EffectId::MeteorShower => Some("Tail colour"),
        EffectId::Comet => Some("Background"),
        EffectId::Gradient | EffectId::Aurora | EffectId::FireflySwarm => Some("Secondary colour"),
        _ => None,
    }
}

/// Construct colour controls only for effects whose renderer uses those colours.
fn colour_studio<'a>(app: &'a AirglowApp, t: DesignTokens, inner_w: f32) -> Element<'a, Message> {
    let (effect, params) = app.active_lighting_target();
    let primary = primary_colour(effect, params);
    let picker = colour_picker(
        app,
        t,
        primary,
        primary_label(effect, &app.lighting_hex_draft),
        inner_w,
    );
    if let Some(label) = secondary_label(effect) {
        let tray = secondary_tray(t, secondary_colour(effect, params), label, inner_w);
        column![picker, tray]
            .spacing(if t.glass { 12 } else { 10 })
            .into()
    } else {
        picker
    }
}

/// Colour studio: the wheel beside its hex field and an even swatch grid (two rows of
/// six). Narrow inspectors shrink the wheel and fold the swatches into three rows of four,
/// so the block keeps the wheel's height instead of growing the panel.
fn colour_picker<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    primary: [u8; 3],
    label: &'static str,
    inner_w: f32,
) -> Element<'a, Message> {
    let pick = |col: [u8; 3]| Message::PatchSceneParams(SceneParamPatch::Primary(col));
    let wide = inner_w >= 156.0 + 20.0 + (6.0 * 24.0 + 5.0 * 8.0);
    let grid_w = 4.0 * 22.0 + 3.0 * 6.0;
    let stack_picker = inner_w < 112.0 + 14.0 + grid_w;
    let (wheel_d, sw, gap, per_row, col_gap) = if wide {
        (156.0, 24.0, 8.0, 6, 20.0)
    } else if stack_picker {
        (128.0, 22.0, 6.0, 4, 14.0)
    } else {
        let wheel = (inner_w - 14.0 - grid_w).clamp(112.0, 140.0);
        (wheel, 22.0, 6.0, 4, 14.0)
    };

    let wheel = color_wheel_view_eased(primary, t.p, t.accent_override, wheel_d, app.motion.level)
        .map(|msg| match msg {
            ColorWheelMessage::PickRgb(rgb) => Message::LightingColorPicked(rgb),
        });
    let hex_input = watch_text_input(
        text_input("#F48FB1", &app.lighting_hex_draft)
            .size(13)
            .padding(8)
            .font(theme::mono_font())
            .style(theme::text_input_style(t))
            .on_input(Message::LightingHexDraftChanged)
            .on_submit(Message::SubmitLightingHex)
            .width(Length::Fill),
    );
    // The wheel's puck already shows the colour; the dot only earns its room when wide.
    let hex_field: Element<'a, Message> = if wide {
        row![color_dot(primary, 12.0), hex_input]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
    } else {
        hex_input
    };
    let swatches = swatch_grid(t, &CURATED_SWATCHES, primary, sw, gap, per_row, pick);

    let mut side = column![section_label(t, label), hex_field]
        .spacing(8)
        .width(Length::Fill);
    if wide {
        side = side
            .push(Space::new().height(4))
            .push(section_label(t, "Swatches"));
    } else {
        side = side.push(Space::new().height(2));
    }
    if stack_picker {
        column![container(wheel).center_x(Length::Fill), side.push(swatches),]
            .spacing(12)
            .width(Length::Fill)
            .into()
    } else {
        row![wheel, side.push(swatches)]
            .spacing(col_gap)
            .align_y(Alignment::Center)
            .into()
    }
}

/// Secondary colour tray: label, swap and nine swatches on one line in a soft recess
/// (wrapping neatly into two rows when narrow).
fn secondary_tray<'a>(
    t: DesignTokens,
    secondary: [u8; 3],
    label: &'static str,
    inner_w: f32,
) -> Element<'a, Message> {
    let p = t.p;
    let pick = |col: [u8; 3]| Message::PatchSceneParams(SceneParamPatch::Secondary(col));
    let avail = inner_w - 24.0;
    let (sw, gap, per_row) = if avail >= 9.0 * 22.0 + 8.0 * 7.0 {
        (22.0, 7.0, 9)
    } else if avail >= 9.0 * 20.0 + 8.0 * 5.0 {
        (20.0, 5.0, 9)
    } else {
        (20.0, 6.0, 5)
    };
    let colors = &CURATED_SWATCHES[..9.min(CURATED_SWATCHES.len())];
    let tray = container(
        column![
            row![
                color_dot(secondary, 10.0),
                text(label)
                    .size(12.5)
                    .font(ui_medium(t.design))
                    .color(theme::rgb(p.ink_2)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        icon_canvas(UiIcon::Swap, theme::rgb(p.ink_2), 13.0),
                        text("Swap").size(12).font(ui_medium(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 11])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::SwapLightingColors),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            swatch_grid(t, colors, secondary, sw, gap, per_row, pick),
        ]
        .spacing(8),
    )
    .padding([9, 12])
    .width(Length::Fill);
    if t.glass {
        tray.style(glass_recess(0.16)).into()
    } else {
        tray.style(theme::well_style(t)).into()
    }
}

/// Small section label ("Primary colour", "Swatches") in the inspector.
fn section_label<'a>(t: DesignTokens, label: &'a str) -> Element<'a, Message> {
    text(label)
        .size(11.5)
        .font(ui_medium(t.design))
        .color(theme::rgb(t.p.ink_3))
        .into()
}

/// Subtle 1px horizontal divider using an opaque pre-composited hairline color.
fn hairline_divider<'a>(t: DesignTokens) -> Element<'a, Message> {
    if t.glass {
        return container(Space::new().width(Length::Fill).height(1))
            .width(Length::Fill)
            .style(|_| iced::widget::container::Style {
                background: Some(Background::Color(theme::glass_fill(0.07))),
                ..Default::default()
            })
            .into();
    }
    let col = if t.design == DesignId::Contrast {
        theme::rgb(t.p.line)
    } else {
        theme::surface_hairline(
            theme::card_surface_mid(t),
            t.p.is_light,
            if t.p.is_light { 0.14 } else { 0.11 },
        )
    };
    container(Space::new().width(Length::Fill).height(1))
        .width(Length::Fill)
        .style(move |_| iced::widget::container::Style {
            background: Some(Background::Color(col)),
            ..Default::default()
        })
        .into()
}

/// Illuminated hardware slider with a crisp tactile pill value badge on the right.
#[allow(clippy::too_many_arguments)]
fn inspector_pill_slider<'a>(
    t: DesignTokens,
    _font: iced::Font,
    label: &'a str,
    value_label: String,
    min: u16,
    max: u16,
    value: u16,
    accent: Option<u32>,
    on_change: impl Fn(u16) -> Message + 'a,
) -> Element<'a, Message> {
    let p = t.p;
    if t.glass {
        // Calm control row: plain label, aligned mono figure, one accent (the rail itself).
        return column![
            row![
                text(label)
                    .size(12.5)
                    .font(theme::ui_font(t.design))
                    .color(theme::rgb(p.ink_2)),
                Space::new().width(Length::Fill),
                text(value_label)
                    .size(12)
                    .font(theme::mono_font())
                    .color(theme::rgb(p.ink)),
            ]
            .align_y(Alignment::Center),
            slider(min as f32..=max as f32, value as f32, move |v| {
                on_change(v.round() as u16)
            })
            .style(theme::slider_style(t)),
        ]
        .spacing(8)
        .width(Length::Fill)
        .into();
    }
    let badge_col = accent.unwrap_or(p.brass_hi);
    column![
        row![
            text(label)
                .size(12.5)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(p.ink_2)),
            Space::new().width(Length::Fill),
            container(
                text(value_label)
                    .size(11)
                    .font(theme::mono_font())
                    .color(theme::rgb(badge_col)),
            )
            .padding([2, 9])
            .class(theme::chip_cls(Some(accent.unwrap_or(p.brass)))),
        ]
        .align_y(Alignment::Center),
        slider(min as f32..=max as f32, value as f32, move |v| {
            on_change(v.round() as u16)
        })
        .style(theme::slider_style(t)),
    ]
    .spacing(5)
    .width(Length::Fill)
    .into()
}

/// Samples a vivid representative live RGB dot color for a zone from the engine's current frame.
fn live_zone_dot_rgb(app: &AirglowApp, zone_id: &str, fallback: [u8; 3]) -> [u8; 3] {
    if let Some(frame) = app.snapshot.frames.iter().find(|f| f.zone_id == zone_id)
        && !frame.colors.is_empty()
    {
        let step = (frame.colors.len() / 8).max(1);
        let mut best = frame.colors[0];
        let mut best_sum = 0u32;
        let mut r_acc = 0u32;
        let mut g_acc = 0u32;
        let mut b_acc = 0u32;
        let mut count = 0u32;
        for &c in frame.colors.iter().step_by(step) {
            let s = c[0] as u32 + c[1] as u32 + c[2] as u32;
            if s > best_sum {
                best_sum = s;
                best = c;
            }
            r_acc += c[0] as u32;
            g_acc += c[1] as u32;
            b_acc += c[2] as u32;
            count += 1;
        }
        let n = count.max(1);
        let avg = [(r_acc / n) as u8, (g_acc / n) as u8, (b_acc / n) as u8];
        if best_sum > 48 {
            return [
                ((avg[0] as u16 + best[0] as u16) / 2) as u8,
                ((avg[1] as u16 + best[1] as u16) / 2) as u8,
                ((avg[2] as u16 + best[2] as u16) / 2) as u8,
            ];
        }
    }
    fallback
}

/// Produces a clean, human-friendly zone pill label without awkward mid-word truncation.
fn compact_zone_pill_name(raw: &str) -> Cow<'_, str> {
    let base = raw.split([':', '(']).next().unwrap_or(raw).trim();
    let starts_ic = |s: &str, pfx: &str| {
        s.as_bytes()
            .get(..pfx.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(pfx.as_bytes()))
    };
    if ascii_contains_ignore_case(base, "cpu") {
        return Cow::Borrowed("CPU");
    }
    if ascii_contains_ignore_case(base, "motherboard") || base.eq_ignore_ascii_case("mobo") {
        return Cow::Borrowed("Mobo");
    }
    if starts_ic(base, "bottom") {
        return Cow::Borrowed("Bottom");
    }
    if starts_ic(base, "front") {
        return Cow::Borrowed("Front");
    }
    if starts_ic(base, "rear") {
        return Cow::Borrowed("Rear");
    }
    if starts_ic(base, "psu shroud") {
        return Cow::Borrowed("PSU shroud");
    }
    if ascii_contains_ignore_case(base, "rtx")
        || ascii_contains_ignore_case(base, "radeon")
        || ascii_contains_ignore_case(base, "geforce")
        || ascii_contains_ignore_case(base, "gpu")
    {
        return Cow::Borrowed("GPU");
    }
    if starts_ic(base, "argb header ") {
        let suffix = base["argb header ".len()..].trim();
        if !suffix.is_empty() {
            return Cow::Owned(format!("ARGB {}", suffix.to_ascii_uppercase()));
        }
        return Cow::Borrowed("ARGB");
    }
    if ascii_contains_ignore_case(base, "ram")
        || ascii_contains_ignore_case(base, "dimm")
        || ascii_contains_ignore_case(base, "memory")
    {
        return Cow::Borrowed("RAM");
    }
    if !base.contains(" Gaming OC")
        && !base.contains(" RGB Core")
        && !base.contains(" RGB")
        && !base.contains("header ")
    {
        return truncate_str(base, 14);
    }
    let cleaned = base
        .replace(" Gaming OC", "")
        .replace(" RGB Core", "")
        .replace(" RGB", "")
        .replace("header ", "");
    Cow::Owned(truncate_str(cleaned.trim(), 14).into_owned())
}

/// Spacious 2×5 editorial palette cards (`height: 56px`) with lush 3-stop gradient bar and 3 jewel dots.
fn lighting_harmony_grid<'a>(
    app: &AirglowApp,
    active_params: &airglow_core::effects::SceneParams,
    t: DesignTokens,
) -> Element<'a, Message> {
    let p = t.p;
    let pulse = lighting_pulse(app);
    let accent = theme::rgb(p.brass_hi);
    let gap = if t.glass { 12 } else { 10 };
    let mut grid = column![].spacing(gap);
    let effect = app.active_lighting_target().0;
    let can_apply = uses_picker(effect) || effect == EffectId::Studio;
    if !can_apply {
        grid = grid.push(
            row![
                text("Choose a colour effect to use a palette.")
                    .size(12)
                    .font(theme::ui_font(t.design))
                    .color(theme::rgb(p.ink_2))
                    .width(Length::Fill),
                button(text("Use Gradient").size(12).font(ui_medium(t.design)))
                    .padding([6, 12])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::SelectEffect(EffectId::Gradient)),
            ]
            .align_y(Alignment::Center)
            .spacing(8),
        );
    }
    for (row_idx, chunk) in HARMONIES.chunks(2).enumerate() {
        let mut r = row![].spacing(gap);
        for (col_idx, h) in chunk.iter().enumerate() {
            let idx = row_idx * 2 + col_idx;
            let active = can_apply
                && active_params.colors.as_slice() == h.colors
                && active_params.color == h.colors[0]
                && active_params.secondary == h.colors[1]
                && active_params.hot_color == h.colors[2];
            let c0 = Color::from_rgb8(h.colors[0][0], h.colors[0][1], h.colors[0][2]);
            let c1 = Color::from_rgb8(h.colors[1][0], h.colors[1][1], h.colors[1][2]);
            let c2 = Color::from_rgb8(h.colors[2][0], h.colors[2][1], h.colors[2][2]);
            let bar_radius = if p.square_corners {
                0.0
            } else if t.glass {
                8.0
            } else {
                6.0
            };
            let bar_h = if t.glass { 26.0 } else { 16.0 };

            let grad_bar = container(
                Space::new()
                    .width(Length::Fill)
                    .height(Length::Fixed(bar_h)),
            )
            .width(Length::Fill)
            .style(move |_| iced::widget::container::Style {
                background: Some(Background::Gradient(Gradient::Linear(
                    Linear::new(Radians(FRAC_PI_2))
                        .add_stop(0.0, c0)
                        .add_stop(0.5, c1)
                        .add_stop(1.0, c2),
                ))),
                border: Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: Radius::from(bar_radius),
                },
                ..Default::default()
            });

            if t.glass {
                // The bar already shows all three colours: no dots, just the name.
                let mut name_row = row![
                    text(h.name)
                        .size(12.5)
                        .font(if active {
                            theme::ui_semibold(t.design)
                        } else {
                            ui_medium(t.design)
                        })
                        .color(theme::rgb(if active { p.ink } else { p.ink_2 })),
                    Space::new().width(Length::Fill),
                ]
                .padding([0, 2])
                .align_y(Alignment::Center);
                if active {
                    name_row =
                        name_row.push(icon_canvas(UiIcon::Check, theme::rgb(p.brass_hi), 12.0));
                }
                r = r.push(tile_motion(
                    app,
                    button(column![grad_bar, name_row].spacing(10))
                        .padding([8, 8])
                        .width(Length::Fill)
                        .class(glass_gallery_tile_cls(active, accent, pulse))
                        .on_press_maybe(can_apply.then_some(Message::ApplyHarmony(idx))),
                    row_idx + col_idx,
                    if active { pulse.pop } else { 0.0 },
                ));
                continue;
            }

            let mut info_row = row![
                color_dot(h.colors[0], 7.0),
                color_dot(h.colors[1], 7.0),
                color_dot(h.colors[2], 7.0),
                text(h.name)
                    .size(12.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(if active { p.brass_hi } else { p.ink })),
                Space::new().width(Length::Fill),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            if active {
                info_row = info_row.push(icon_canvas(UiIcon::Check, theme::rgb(p.brass_hi), 12.0));
            }

            r = r.push(tile_motion(
                app,
                button(column![grad_bar, info_row].spacing(6))
                    .padding([8, 12])
                    .height(Length::Fixed(56.0))
                    .width(Length::Fill)
                    .class(card_tile_cls(active, accent, pulse))
                    .on_press_maybe(can_apply.then_some(Message::ApplyHarmony(idx))),
                row_idx + col_idx,
                if active { pulse.pop } else { 0.0 },
            ));
        }
        for _ in chunk.len()..2 {
            r = r.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(r);
    }
    grid.into()
}

/// Generous 3-column Saved Studio Looks gallery + calm "Open Studio Workbench →" card/empty state.
fn lighting_studio_looks_grid<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
    gallery_inner_w: f32,
) -> Element<'a, Message> {
    let p = t.p;
    let gap = if t.glass { 12 } else { 10 };
    let look_cols: usize = if gallery_inner_w < 220.0 {
        1
    } else if gallery_inner_w < 420.0 {
        2
    } else {
        3
    };
    let looks_tile_w =
        (gallery_inner_w - (look_cols.saturating_sub(1) as f32) * gap as f32) / look_cols as f32;
    let mono = theme::mono_font();
    let scene = &app.snapshot.config.scene;
    let (active_effect, _) = app.active_lighting_target();
    let looks = &app.snapshot.config.studio_effects;

    if looks.is_empty() {
        let empty = container(
            column![
                icon_canvas(
                    UiIcon::Studio,
                    theme::rgb(if t.glass { p.ink_2 } else { t.data_secondary }),
                    26.0
                ),
                text("No saved Studio looks yet")
                    .size(15)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                text("Compose layered gradients, audio visualizers, and particle effects in Studio to save looks here.")
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
                Space::new().height(4),
                button(
                    row![
                        icon_canvas(UiIcon::Studio, theme::rgb(t.primary_ink), 14.0),
                        text("Open the Studio workbench")
                            .size(12.5)
                            .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding([9, 18])
                .style(theme::btn_primary(t))
                .on_press(Message::SelectTab(crate::Tab::Studio)),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .padding([36, 24])
        .width(Length::Fill)
        .center_x(Length::Fill);
        return if t.glass {
            empty.style(glass_recess(0.16)).into()
        } else {
            empty.style(theme::well_style(t)).into()
        };
    }

    let pulse = lighting_pulse(app);
    let accent = theme::rgb(p.brass_hi);
    let mut grid = column![].spacing(gap);
    for (row_idx, chunk) in looks.chunks(look_cols).enumerate() {
        let mut r = row![].spacing(gap);
        for (col_idx, saved) in chunk.iter().enumerate() {
            let active = active_effect == EffectId::Studio
                && match app
                    .selected_zone
                    .as_deref()
                    .and_then(|id| scene.zone_overrides.get(id))
                {
                    Some(zone) => zone.studio_stack.as_ref() == Some(&saved.stack),
                    None => scene.active_studio_effect.as_deref() == Some(saved.id.as_str()),
                };
            let c1 = saved
                .stack
                .layers
                .first()
                .map(|l| l.color)
                .unwrap_or([165, 222, 206]);
            let c2 = saved
                .stack
                .layers
                .get(1)
                .map(|l| l.color)
                .or_else(|| saved.stack.layers.first().map(|l| l.secondary))
                .unwrap_or([242, 169, 196]);
            let thumb = iced::widget::canvas(
                EffectThumbCanvas {
                    effect: EffectId::Studio,
                    color: c1,
                    secondary: c2,
                    palette: p,
                    accent_override: t.accent_override,
                    anim_t: app.anim_t,
                    // Glass: the tile alone carries the selection ring.
                    selected: active,
                    animated: active,
                }
                .with_custom_colors(c1, c2),
            )
            .width(Length::Fill)
            .height(Length::Fixed(if t.glass { 64.0 } else { 58.0 }));

            if t.glass {
                let layers = saved.stack.layers.len();
                let mut caption = row![
                    text(truncate_str(&saved.name, 18))
                        .size(12.5)
                        .font(if active {
                            theme::ui_semibold(t.design)
                        } else {
                            ui_medium(t.design)
                        })
                        .color(theme::rgb(if active { p.ink } else { p.ink_2 })),
                    Space::new().width(Length::Fill),
                ]
                .spacing(6)
                .padding([0, 2])
                .align_y(Alignment::Center);
                // The layer count is a nice-to-have: narrow tiles give its room to the name.
                if looks_tile_w >= 170.0 {
                    caption = caption.push(
                        text(if layers == 1 {
                            "1 layer".to_string()
                        } else {
                            format!("{layers} layers")
                        })
                        .size(11)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                    );
                }
                r = r.push(tile_motion(
                    app,
                    button(column![thumb, caption].spacing(8))
                        .padding([6, 6])
                        .width(Length::Fill)
                        .class(glass_gallery_tile_cls(active, accent, pulse))
                        .on_press(Message::ApplyStudioEffect(saved.id.clone())),
                    row_idx + col_idx,
                    if active { pulse.pop } else { 0.0 },
                ));
                continue;
            }

            r = r.push(tile_motion(
                app,
                button(
                    column![
                        container(thumb)
                            .width(Length::Fill)
                            .clip(true)
                            .style(move |_| {
                                iced::widget::container::Style {
                                    border: Border {
                                        radius: Radius::from(if p.square_corners {
                                            0.0
                                        } else {
                                            8.0
                                        }),
                                        ..Default::default()
                                    },
                                    ..Default::default()
                                }
                            }),
                        row![
                            color_dot(c1, 8.0),
                            text(truncate_str(&saved.name, 16))
                                .size(12.5)
                                .font(theme::ui_semibold(t.design))
                                .color(theme::rgb(if active { p.brass_hi } else { p.ink })),
                            Space::new().width(Length::Fill),
                            container(
                                text(format!("{}L", saved.stack.layers.len()))
                                    .size(10.5)
                                    .font(mono)
                                    .color(theme::rgb(p.ink_3)),
                            )
                            .padding([2, 7])
                            .class(theme::chip_cls(None)),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(6),
                )
                .padding([8, 9])
                .width(Length::Fill)
                .class(card_tile_cls(active, accent, pulse))
                .on_press(Message::ApplyStudioEffect(saved.id.clone())),
                row_idx + col_idx,
                if active { pulse.pop } else { 0.0 },
            ));
        }
        for _ in chunk.len()..look_cols {
            r = r.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(r);
    }

    if t.glass {
        // One quiet row: neutral icon, title and hint, a small arrow instead of a badge.
        let workbench_card = button(
            row![
                icon_canvas(UiIcon::Studio, theme::rgb(p.ink_2), 16.0),
                column![
                    text("Open the Studio workbench")
                        .size(13)
                        .font(ui_medium(t.design))
                        .color(theme::rgb(p.ink)),
                    text("Layer gradients, audio visualizers, and particle scenes")
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(3),
                Space::new().width(Length::Fill),
                icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_3), 13.0),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([12, 16])
        .width(Length::Fill)
        .class(glass_gallery_tile_cls(
            false,
            Color::TRANSPARENT,
            FlarePulse::default(),
        ))
        .on_press(Message::SelectTab(crate::Tab::Studio));
        return grid.push(workbench_card).into();
    }

    let workbench_card = button(
        row![
            icon_canvas(UiIcon::Studio, theme::rgb(t.data_secondary), 16.0),
            column![
                text("Open the Studio workbench →")
                    .size(13)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                text("Layer gradients, audio visualizers, and particle scenes")
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(2),
            Space::new().width(Length::Fill),
            container(
                text("Workbench")
                    .size(10.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(t.data_secondary)),
            )
            .padding([3, 10])
            .class(theme::chip_cls(Some(t.data_secondary))),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([11, 14])
    .width(Length::Fill)
    .class(theme::card_button_cls(false))
    .on_press(Message::SelectTab(crate::Tab::Studio));

    grid.push(workbench_card).into()
}

#[derive(Clone, PartialEq)]
struct ZoneChoice<'a> {
    index: usize,
    id: &'a str,
    name: &'a str,
}

impl std::fmt::Display for ZoneChoice<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Keep the trailing strip or channel identifier on long device names.
        let name = self.name.trim();
        let name = if name.is_empty() { self.id } else { name };
        write!(f, "{} · ", self.index + 1)?;
        if name.chars().count() > 22 {
            let suffix = name.char_indices().rev().nth(7).map_or(0, |(idx, _)| idx);
            write!(f, "{}{}", truncate_str(name, 14), &name[suffix..])
        } else {
            f.write_str(name)
        }
    }
}

/// Short pills intentionally group a multi-strip device. Keep every enabled
/// channel selectable, even when it overlaps another zone on the preview.
fn all_zones_menu<'a>(zones: &[(&'a str, &'a str)], t: DesignTokens) -> Element<'a, Message> {
    let entries: Vec<_> = zones
        .iter()
        .enumerate()
        .map(|(index, &(id, name))| ZoneChoice { index, id, name })
        .collect();
    lighting_menu(t, entries, None, format!("All {} zones", zones.len()), Length::Fixed(200.0),
        |choice| Message::Stage(StageMessage::SelectZone(Some(choice.id.to_owned()))))
}

fn lighting_menu<'a, T: ToString + Clone + PartialEq + 'a>(
    t: DesignTokens,
    entries: Vec<T>,
    selected: Option<T>,
    placeholder: String,
    width: Length,
    on_select: impl Fn(T) -> Message + 'a,
) -> Element<'a, Message> {
    use iced::widget::{overlay::menu, pick_list};
    let p = t.p;
    let edge = Border {
        width: 1.0,
        color: theme::rgb(p.line),
        radius: Radius::from(if p.square_corners { 0.0 } else { 7.0 }),
    };
    pick_list(entries, selected, on_select)
    .placeholder(placeholder)
    .width(width)
    .menu_height(245)
    .font(ui_medium(t.design))
    .text_size(12)
    .padding([6, 10])
    .style(move |_, status| pick_list::Style {
        text_color: theme::rgb(p.ink),
        placeholder_color: theme::rgb(p.ink_2),
        handle_color: theme::rgb(p.ink_2),
        background: Background::Color(theme::rgb(if matches!(status, pick_list::Status::Active) {
            p.panel
        } else {
            p.raised
        })),
        border: edge,
    })
    .menu_style(move |_| menu::Style {
        background: Background::Color(theme::rgb(p.panel)),
        border: edge,
        text_color: theme::rgb(p.ink_2),
        selected_text_color: theme::rgb(p.ink),
        selected_background: Background::Color(theme::rgb(p.raised)),
        shadow: Shadow::default(),
    })
    .into()
}

fn pick_zone_pill_indices<'a>(
    enabled_zones: &[(&'a str, &'a str)],
    selected_zone: Option<&str>,
    max_pills: usize,
) -> Vec<usize> {
    if max_pills == 0 || enabled_zones.is_empty() {
        return Vec::new();
    }
    let mut picked = Vec::with_capacity(max_pills);
    let mut shown_labels: Vec<Cow<'a, str>> = Vec::with_capacity(max_pills);
    let mut selected_pos = None;

    for (idx, &(id, name)) in enabled_zones.iter().enumerate() {
        let is_selected = selected_zone == Some(id);
        if is_selected {
            selected_pos = Some(idx);
        }
        let short_lbl = compact_zone_pill_name(name);
        if let Some(slot) = shown_labels.iter().position(|prev| *prev == short_lbl) {
            if is_selected {
                picked[slot] = idx;
            }
            continue;
        }
        if picked.len() >= max_pills {
            continue;
        }
        shown_labels.push(short_lbl);
        picked.push(idx);
    }

    if let Some(sel_idx) = selected_pos
        && !picked.contains(&sel_idx)
        && let Some(last) = picked.last_mut()
    {
        *last = sel_idx;
    }
    picked
}

/// Keep both the save field and the inspector reachable with long profile lists.
fn profile_grid_height(window_height: f32, stacked: bool, glass: bool) -> f32 {
    let rows = if stacked || window_height >= 760.0 {
        3.0
    } else {
        2.0
    };
    rows * if glass { 52.0 } else { 46.0 } + (rows - 1.0) * 8.0
}

fn tip<'a>(
    widget: impl Into<Element<'a, Message>>,
    label: impl Into<Cow<'a, str>>,
    t: DesignTokens,
) -> Element<'a, Message> {
    iced::widget::tooltip(
        widget,
        container(
            text(label.into())
                .size(12)
                .font(theme::ui_font(t.design))
                .color(theme::rgb(t.p.ink)),
        )
        .padding([6, 9])
        .max_width(330)
        .style(theme::tooltip_style(t)),
        iced::widget::tooltip::Position::Bottom,
    )
    .delay(std::time::Duration::from_millis(450))
    .gap(4)
    .into()
}

fn profile_actions<'a>(app: &'a AirglowApp, t: DesignTokens) -> Element<'a, Message> {
    let cfg = &app.snapshot.config;
    let font = theme::ui_font(t.design);
    if let Some(id) = &app.pending_profile_delete
        && let Some(profile) = cfg.presets.iter().find(|p| p.id == *id)
    {
        let used = cfg.preset_in_use(id);
        let cancel = button(text("Cancel").font(font).size(12))
            .padding([7, 10])
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::ConfirmDeletePreset(None));
        let action = if used {
            button(text("Automations").font(font).size(12))
                .padding([7, 10])
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::SelectTab(crate::Tab::Automations))
        } else {
            button(text("Delete").font(theme::ui_semibold(t.design)).size(12))
                .padding([7, 12])
                .style(theme::btn_danger(t))
                .on_press(Message::DeletePreset(id.clone()))
        };
        let name = truncate_str(&profile.name, 32);
        return column![
            text(if used {
                format!("An automation uses “{name}”. Change its profile before deleting.")
            } else {
                format!("Delete “{name}”?")
            })
            .size(12)
            .font(ui_medium(t.design))
            .color(theme::rgb(t.p.ink)),
            row![Space::new().width(Length::Fill), cancel, action]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(6)
        .into();
    }

    let name = &app.preset_name_draft;
    let target = preset_save_target(&cfg.presets, name);
    let valid = target.is_ok();
    let replacing = matches!(target, Ok(Some(_)));
    let input = watch_text_input(
        text_input("Profile name", name)
            .size(12.5)
            .padding(if t.glass { 8 } else { 6 })
            .style(theme::text_input_style(t))
            .on_input(Message::PresetNameDraftChanged)
            // Enter only creates a new profile. Replacing requires a deliberate click.
            .on_submit_maybe(matches!(target, Ok(None)).then_some(Message::SaveCurrentPreset))
            .width(Length::Fill),
    );
    let save = button(
        text(if replacing { "Replace" } else { "Save" })
            .size(12.5)
            .font(theme::ui_semibold(t.design)),
    )
    .padding(if t.glass { [8, 14] } else { [7, 14] })
    .style(move |th, st| {
        if valid {
            theme::btn_primary(t)(th, st)
        } else {
            theme::btn_secondary(t, false)(th, st)
        }
    })
    .on_press_maybe(match target {
        Ok(Some(id)) => Some(Message::ReplaceCurrentPreset(id.to_string())),
        Ok(None) => Some(Message::SaveCurrentPreset),
        Err(_) => None,
    });

    let mut actions = column![row![input, save].spacing(8).align_y(Alignment::Center)].spacing(6);
    let hint = match target {
        Err(reason) if !name.trim().is_empty() => Some((reason, t.p.warm)),
        Ok(Some(_)) => Some(("Replace this profile’s lighting and fan curve.", t.p.ink_2)),
        _ => None,
    };
    if let Some((label, colour)) = hint {
        actions = actions.push(text(label).font(font).size(12).color(theme::rgb(colour)));
    }
    actions.into()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EffectControl {
    Speed,
    Direction,
    Saturation,
    Size,
    Tail,
    Reverse,
}

/// Keep controls aligned with the parameters actually read by render_effect_into.
fn effect_controls(effect: EffectId) -> &'static [EffectControl] {
    use EffectControl::*;
    match effect {
        EffectId::Breathing | EffectId::Heatmap => &[Speed],
        EffectId::Cycle => &[Speed, Saturation],
        EffectId::Rainbow => &[Speed, Direction, Size, Saturation],
        EffectId::Gradient | EffectId::Aurora => &[Speed, Direction],
        EffectId::Comet => &[Speed, Tail, Reverse],
        EffectId::FireflySwarm => &[Speed, Size],
        EffectId::MeteorShower => &[Speed, Direction, Size, Tail, Reverse],
        _ => &[],
    }
}

fn effect_control<'a>(
    t: DesignTokens,
    effect: EffectId,
    params: &SceneParams,
    control: EffectControl,
) -> Element<'a, Message> {
    let font = theme::ui_font(t.design);
    let percent = |label, value: u8, patch: fn(u8) -> SceneParamPatch| {
        inspector_pill_slider(
            t,
            font,
            label,
            format!("{value}%"),
            0,
            100,
            u16::from(value),
            Some(t.data_primary),
            move |v| Message::PatchSceneParams(patch(v as u8)),
        )
    };
    match control {
        EffectControl::Speed => percent("Speed", params.speed, SceneParamPatch::Speed),
        EffectControl::Tail => percent("Tail length", params.tail, SceneParamPatch::Tail),
        EffectControl::Saturation => {
            percent("Saturation", params.saturation, SceneParamPatch::Saturation)
        }
        EffectControl::Size => {
            let label = match effect {
                EffectId::Rainbow => "Band width",
                EffectId::FireflySwarm => "Glow radius",
                _ => "Streak width",
            };
            percent(label, params.size, SceneParamPatch::Size)
        }
        EffectControl::Reverse => checkbox(params.reverse)
            .label("Reverse direction")
            .style(theme::checkbox_style(t))
            .on_toggle(|v| Message::PatchSceneParams(SceneParamPatch::Reverse(v)))
            .into(),
        EffectControl::Direction => {
            let label = if params.angle == 0 && effect == EffectId::MeteorShower {
                "Auto · 35°".to_string()
            } else {
                format!("{}°", params.angle)
            };
            inspector_pill_slider(
                t,
                font,
                "Direction",
                label,
                0,
                359,
                params.angle,
                Some(t.data_secondary),
                |v| Message::PatchSceneParams(SceneParamPatch::Angle(v)),
            )
        }
    }
}

fn temperature_status(
    effect: EffectId,
    source: TempSource,
    sensors: &airglow_core::sensors::SensorSnapshot,
    unit: airglow_core::config::TempUnit,
) -> (String, bool) {
    let available = sensors.online || sensors.lhm_connected || sensors.is_cached_fallback;
    let missing = sensors.thermal_status();
    let partial = sensors.has_live_sensors()
        && match (effect, source) {
            (EffectId::Heatmap, _) | (_, TempSource::Max) => missing.cpu_missing || missing.gpu_missing,
            (_, TempSource::Cpu) => missing.cpu_missing,
            (_, TempSource::Gpu) => missing.gpu_missing,
            (_, TempSource::Liquid) => missing.liquid_missing,
        };
    let qualifier = if sensors.is_cached_fallback {
        "Last reading · "
    } else if sensors.is_simulated() {
        "Simulated · "
    } else if partial {
        "Partial · "
    } else {
        ""
    };
    if effect == EffectId::Heatmap {
        if !available || (sensors.cpu_temp.is_none() && sensors.gpu_temp.is_none()) {
            return ("No readings. Using sample temperatures.".into(), true);
        }
        let reading = |v: Option<f32>| {
            v.map(|c| unit.format_temp(c))
                .unwrap_or_else(|| "sample".into())
        };
        return (
            format!(
                "{qualifier}CPU {} · GPU {}",
                reading(sensors.cpu_temp),
                reading(sensors.gpu_temp)
            ),
            sensors.cpu_temp.is_none() || sensors.gpu_temp.is_none() || partial,
        );
    }
    let label = source.label();
    match airglow_core::fans::source_temp(sensors, source) {
        Some(temp) if available => (
            format!("{qualifier}{label} · {}", unit.format_temp(temp)),
            false,
        ),
        _ => (format!("{qualifier}{label} unavailable. Using the cool colour."), true),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputState {
    Preview,
    Disconnected,
    NoZones,
    Connected,
}

impl OutputState {
    fn new(sample: bool, connected: bool, enabled: usize) -> Self {
        match (sample, connected, enabled) {
            (true, _, _) => Self::Preview,
            (false, false, _) => Self::Disconnected,
            (false, true, 0) => Self::NoZones,
            _ => Self::Connected,
        }
    }

    fn status(self, on: bool, brightness: u8, automation: bool) -> &'static str {
        match self {
            Self::Preview => "Sample preview",
            Self::Disconnected => "Controller offline",
            Self::NoZones => "No active zones",
            Self::Connected if !on => "Lights off",
            Self::Connected if brightness == 0 => "Brightness at 0%",
            Self::Connected if automation => "Automation active",
            Self::Connected => "Controller online",
        }
    }
}

fn inspector_footer<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    output: OutputState,
) -> Element<'a, Message> {
    let p = t.p;
    let font = theme::ui_font(t.design);
    let eff = &app.snapshot.effective_scene;
    let base = &app.snapshot.config.scene;
    let automation = app.snapshot.automation_status.light_winner.is_some();
    let status = output.status(eff.on, eff.brightness, automation);
    let status_line = row![
        color_dot(app.snapshot.average_rgb, 8.0),
        text(status)
            .size(12)
            .font(font)
            .color(theme::rgb(p.ink_3))
            .width(Length::Fill),
        button(
            row![
                icon_canvas(UiIcon::Expand, theme::rgb(p.ink_2), 12.0),
                text("Theater").size(12).font(ui_medium(t.design)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 6])
        .class(theme::btn_ghost_cls(app.theater_rig))
        .on_press(Message::ToggleTheaterRig),
    ]
    .spacing(7)
    .align_y(Alignment::Center);

    // Keep global power and brightness together and reachable even when the
    // effect inspector scrolls. Neither control targets the selected zone.
    let brightness = row![
        text("All lights")
            .size(12)
            .font(ui_medium(t.design))
            .color(theme::rgb(p.ink_2)),
        slider(0..=100u8, base.brightness, Message::SetBrightness)
            .width(Length::Fill)
            .style(theme::slider_style(t)),
        text(crate::views::pct_cow(base.brightness))
            .size(12)
            .font(theme::mono_font())
            .width(36)
            .align_x(iced::alignment::Horizontal::Right)
            .color(theme::rgb(p.ink)),
        tip(
            pill_toggle(t, eff.on, Message::TogglePower),
            "Power for all lights",
            t
        ),
    ]
    .spacing(9)
    .align_y(Alignment::Center);
    let footer = container(column![brightness, status_line].spacing(6))
        .padding([9, 12])
        .width(Length::Fill);
    if t.glass {
        footer.style(glass_recess(0.14)).into()
    } else {
        footer.style(theme::well_style(t)).into()
    }
}

#[derive(Clone, Copy, PartialEq)]
enum MountChoice {
    Auto(ZoneMount),
    Fixed(ZoneMount),
    Saved(ZoneMount),
}

impl std::fmt::Display for MountChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Auto(detected) => write!(f, "Auto · {detected}"),
            Self::Fixed(selected) => write!(f, "{selected}"),
            Self::Saved(selected) => write!(f, "Saved · {selected}"),
        }
    }
}

/// Arrangement is deliberately a full page. All devices stay reachable from
/// the menu even when the preview is packed or a disabled zone is underneath one.
fn layout_editor<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
    stage: Element<'a, Message>,
    wide: bool,
) -> Element<'a, Message> {
    let p = t.p;
    let cfg = &app.snapshot.config;
    let current = cfg.pc_layout.map(|l| l.preset);
    let apply = |preset| Message::Stage(StageMessage::EditLayout(LayoutEdit::Apply(preset)));
    let title = row![
        icon_canvas(UiIcon::Customize, theme::rgb(p.brass_hi), 17.0),
        text("PC layout").size(18).font(theme::display_semibold(t.design)).color(theme::rgb(p.ink)),
    ].spacing(8).align_y(Alignment::Center);
    let cancel = button(text("Cancel").size(12.5).font(font))
        .padding([7, 14])
        .class(theme::btn_secondary_cls(false))
        .on_press(Message::Stage(StageMessage::CancelLayout));
    let done = button(text("Done").size(12.5).font(ui_medium(t.design)))
        .padding([7, 18])
        .style(theme::btn_primary(t))
        .on_press(Message::ToggleArrange);
    let actions = row![tip(cancel, "Restore positions from before this session", t), done].spacing(8);
    let presets = lighting_menu(
        t, PcPreset::ALL.to_vec(), current, "Choose a layout".to_owned(), Length::Fixed(205.0), apply,
    );
    let fit = button(text("Auto-place").size(12.5).font(ui_medium(t.design)))
        .padding([7, 12])
        .class(theme::btn_secondary_cls(false))
        .on_press(apply(current.unwrap_or_else(|| cfg.suggested_layout())));
    let layout_controls = row![presets, tip(fit, "Fit all zones to this layout", t)]
        .spacing(8).align_y(Alignment::Center).wrap().vertical_spacing(6);
    let header: Element<'a, Message> = if wide {
        row![title, layout_controls, Space::new().width(Length::Fill), actions]
            .align_y(Alignment::Center).spacing(18).into()
    } else {
        column![
            row![title, Space::new().width(Length::Fill), actions]
                .align_y(Alignment::Center).spacing(8).wrap().vertical_spacing(6),
            layout_controls,
        ].spacing(12).into()
    };

    let choices: Vec<_> = cfg.zones.iter().enumerate()
        .map(|(index, z)| ZoneChoice { index, id: &z.id, name: &z.name }).collect();
    let selected = choices.iter().find(|z| Some(z.id) == app.selected_zone.as_deref()).cloned();
    let picker = lighting_menu(
        t, choices, selected, "Select a zone".to_owned(), Length::Fill,
        |choice| Message::Stage(StageMessage::SelectZone(Some(choice.id.to_owned()))),
    );
    let info = |s: &'static str| text(s).size(12.5).font(font).color(theme::rgb(p.ink_2));
    let mut controls = column![
        section_label(t, "Zone"),
        picker,
    ].spacing(12).width(Length::Fill);
    if let Some(zone) = app.selected_zone_cfg() {
        let adjust = move |edit| Message::Stage(StageMessage::EditLayout(LayoutEdit::Adjust {
            zone_id: zone.id.clone(),
            edit,
        }));
        let summary = format!("{} · {} LEDs{}", zone.layout.shape_label(), zone.layout.total_leds(),
            if zone.enabled { "" } else { " · Off" });
        let mut detail = row![
            text(summary).size(12).font(ui_medium(t.design)).color(theme::rgb(p.ink_2)),
            Space::new().width(Length::Fill),
        ].align_y(Alignment::Center).spacing(6);
        if zone.enabled && !app.snapshot.using_sample_zones && crate::views::has_rgb_controller(app) {
            let flashing = app.snapshot.identify_zone.as_deref() == Some(zone.id.as_str());
            detail = detail.push(
                button(text(if flashing { "Blinking…" } else { "Identify" }).size(12).font(font))
                    .padding([5, 10]).class(theme::btn_secondary_cls(flashing))
                    .on_press(Message::IdentifyZone(zone.id.clone()))
            );
        }
        let (x, y) = zone.layout.center();
        let (angle, size) = zone.layout.angle_and_size();
        let case = cfg.pc_layout.is_none_or(PcLayout::has_case);
        let detected = cfg.detected_mount(zone);
        let auto = MountChoice::Auto(match current {
            _ if case || detected.external() => detected,
            Some(PcPreset::Handheld) => ZoneMount::Gamepad,
            Some(PcPreset::Keyboard) => ZoneMount::Keyboard,
            _ => ZoneMount::Desk,
        });
        let available = |m: &ZoneMount| match m {
            ZoneMount::LeftGrip | ZoneMount::RightGrip => current == Some(PcPreset::Handheld),
            ZoneMount::Laptop => current == Some(PcPreset::Laptop),
            _ => case || m.external(),
        };
        let mut mounts = vec![auto];
        mounts.extend(ZoneMount::ALL.into_iter()
            .filter(available).map(MountChoice::Fixed));
        // A mount kept from a different case still needs to be visible so the
        // user can clear it with Auto without switching back to that layout.
        let choice = match cfg.zone_mounts.get(&zone.id).copied() {
            Some(m) if available(&m) => MountChoice::Fixed(m),
            Some(m) => MountChoice::Saved(m),
            None => auto,
        };
        let mount = lighting_menu(t, mounts, Some(choice), String::new(), Length::Fill, move |m| {
            Message::Stage(StageMessage::EditLayout(LayoutEdit::Mount {
                zone_id: zone.id.clone(),
                location: match m {
                    MountChoice::Auto(_) => None,
                    MountChoice::Fixed(location) | MountChoice::Saved(location) => Some(location),
                },
            }))
        });
        let percent = |v: f32| (v * 100.0).round() as u16;
        let x_control = inspector_pill_slider(
            t, font, "Horizontal", format!("{}%", percent(x / CANVAS_W)),
            0, 100, percent(x / CANVAS_W), None,
            move |v| adjust(PlacementEdit::X(v as f32 * CANVAS_W / 100.0)),
        );
        let y_control = inspector_pill_slider(
            t, font, "Vertical", format!("{}%", percent(y / CANVAS_H)),
            0, 100, percent(y / CANVAS_H), None,
            move |v| adjust(PlacementEdit::Y(v as f32 * CANVAS_H / 100.0)),
        );
        controls = controls.push(detail.wrap().vertical_spacing(4))
            .push(row![info("Mount"), mount].spacing(12).align_y(Alignment::Center))
            .push(hairline_divider(t)).push(x_control).push(y_control);
        let point = matches!(zone.layout, ZoneLayout::Strip { leds: 1, .. });
        let single_fan = matches!(zone.layout, ZoneLayout::Fans { fans: 1, .. });
        if !point && !single_fan {
            let rotate = inspector_pill_slider(
                t, font, "Angle", format!("{:.0}°", angle),
                0, 359, angle.round().min(359.0) as u16, None,
                move |v| adjust(PlacementEdit::Angle(v as f32)),
            );
            controls = controls.push(
                row![
                    rotate,
                    button(text("+90°").font(ui_medium(t.design)).size(12))
                        .padding([7, 11]).class(theme::btn_secondary_cls(false))
                        .on_press(adjust(PlacementEdit::Turn90)),
                ].align_y(Alignment::Center).spacing(12),
            );
        }
        if !point {
            let span = zone.layout.span_factor();
            let size = size * span;
            let (label, max) = match zone.layout {
                ZoneLayout::Fans { fans: 1, .. } => ("Fan diameter", 45),
                ZoneLayout::Fans { .. } => ("Fan row length", 160),
                ZoneLayout::Strip { .. } => ("Strip length", 160),
                ZoneLayout::Matrix { rows, cols, .. } if rows > cols => ("Matrix height", 160),
                ZoneLayout::Matrix { .. } => ("Matrix width", 160),
            };
            controls = controls.push(inspector_pill_slider(
                t, font, label, format!("{}%", percent(size)),
                2, max.max(percent(size)), percent(size), None,
                move |v| adjust(PlacementEdit::Size(v as f32 / (100.0 * span))),
            ));
        }
    } else {
        controls = controls.push(info("Choose a zone above or click its lights to adjust it."));
    }
    let inspector = container(controls)
        .padding([14, 16])
        .width(if wide { Length::Fixed(295.0) } else { Length::Fill })
        .style(theme::bento_stage_well_style(t));
    let preview = column![
        container(stage).width(Length::Fill).clip(true).style(theme::bento_stage_well_style(t)),
        info("Drag to move a zone. Use the arrow keys to fine-tune its position."),
    ].spacing(10).width(Length::Fill);
    let body: Element<'a, Message> = if wide {
        row![preview, inspector].spacing(16).into()
    } else {
        column![preview, inspector].spacing(14).into()
    };
    let editor = container(column![
        header,
        info("Choosing a layout moves the zones together. Wiring and LED counts stay the same."),
        body,
    ].spacing(14).width(Length::Fill))
        .padding(t.pad(if wide { 18 } else { 14 }))
        .width(Length::Fill)
        .style(theme::hero_panel_style(t));
    container(theme::styled_scrollable(
        container(editor).width(Length::Fill).padding(Padding { right: 10.0, ..Padding::ZERO }), t,
    ).height(Length::Fill))
        .padding(if wide { [18, 26] } else { [12, 14] })
        .width(Length::Fill).height(Length::Fill).into()
}

pub fn view_lighting<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let mono = theme::mono_font();
    let eff = &app.snapshot.effective_scene;
    let scene = &app.snapshot.config.scene;
    let appr = &app.snapshot.config.appearance;
    let unit = app.snapshot.config.settings.temp_unit;

    let window_h = app.window_size.height;
    let (active_effect, active_params) = app.active_lighting_target();

    // Rough inner widths of the gallery and inspector cards (the row splits 7:4 after the
    // sidebar, page padding and column gap; each card loses its padding and scroll gutter),
    // so glass layouts can size labels and the colour studio without wrapping.
    let side_w = if crate::shell::rail_mode(app) {
        crate::shell::RAIL_W
    } else {
        crate::shell::SIDEBAR_W
    };
    let stacked_layout = app.window_size.width < 960.0;
    let content_w =
        (app.window_size.width - side_w - 52.0 - if stacked_layout { 0.0 } else { 16.0 })
            .max(260.0);
    let gallery_inner_w = if stacked_layout {
        content_w - 32.0 - 10.0
    } else {
        content_w * 7.0 / 11.0 - 32.0 - 10.0
    };
    let inspector_inner_w = if stacked_layout {
        content_w - 32.0 - 10.0
    } else {
        content_w * 4.0 / 11.0 - 32.0 - 10.0
    };
    // Profiles have the same scroll gutter as the inspector.
    let profile_tile_w = (inspector_inner_w - 8.0) / 2.0;
    // Lighting changes pop and glow the selected tiles (see `lighting_pulse`).
    let pulse = lighting_pulse(app);
    let accent = theme::rgb(p.brass_hi);

    // -----------------------------------------------------------------------
    // 1. LEFT/CENTER MAIN STAGE (`FillPortion(7)`)
    // -----------------------------------------------------------------------
    // A lighting change sends a soft band of light across the rig in the new colour (a bloom
    // only, on Reduced motion).
    let stage_flare = StageFlare {
        level: if eff.on {
            app.motion.flare_level()
        } else {
            0.0
        },
        color: primary_colour(active_effect, active_params),
        secondary: secondary_colour(active_effect, active_params),
        sweep: app.motion.level == MotionLevel::Full,
    };
    let wide_arrangement = content_w >= 798.0;
    let stage_h = if app.arrange_mode {
        if wide_arrangement {
            (window_h - 248.0).clamp(356.0, 730.0)
        } else {
            (content_w * 0.56).clamp(224.0, 425.0)
        }
    } else if t.chapters() {
        (window_h * 0.33 + (window_h - 1000.0).max(0.0) * 0.34).clamp(176.0, 740.0)
    } else {
        (window_h * 0.265).clamp(156.0, 295.0)
    };
    let stage = iced::widget::canvas(
        CaseStageCanvas {
            pc_layout: app.snapshot.config.pc_layout,
            frames: app.stage_frames(),
            zone_overrides: &scene.zone_overrides,
            palette: p,
            accent_override: t.accent_override,
            rig_style: appr.rig_style,
            airflow_lines: appr.airflow_lines,
            spinning_fans: appr.spinning_fans && app.stage_motion(),
            ambient_bloom: appr.ambient_bloom,
            lights_on: eff.on,
            show_labels: app.arrange_mode,
            arrange_mode: app.arrange_mode,
            selected_zone: app.selected_zone.as_deref(),
            active_effect: eff.effect,
            temp_unit: unit,
            anim_t: if app.stage_motion() { app.anim_t } else { 0.0 },
            fan_duty: app.snapshot.fan_duty,
            cpu_temp: app.snapshot.sensors.cpu_temp,
            gpu_temp: app.snapshot.sensors.gpu_temp,
            ambient_rgb: app.snapshot.average_rgb,
            eyebrow: None,
            animate_lighting: true,
        }
        .with_flare(stage_flare),
    )
    .width(Length::Fill)
    .height(Length::Fixed(stage_h));
    let stage_el = Element::from(stage).map(Message::Stage);
    if app.arrange_mode {
        return layout_editor(app, t, font, stage_el, wide_arrangement);
    }

    let active_zones = app.snapshot.frames.iter().filter(|f| f.enabled).count();
    let output = OutputState::new(
        app.snapshot.using_sample_zones,
        crate::views::has_rgb_controller(app),
        active_zones,
    );
    let total_leds: usize = app
        .snapshot
        .frames
        .iter()
        .filter(|f| f.enabled)
        .map(|f| f.colors.len())
        .sum();

    let arrange_icon_col = if t.glass {
        theme::rgb(p.ink_2)
    } else {
        theme::rgb(p.brass_hi)
    };
    let arrange_btn = button(
        row![
            icon_canvas(UiIcon::Customize, arrange_icon_col, 14.0),
            text("PC layout")
            .size(12.5)
            .font(if t.glass {
                ui_medium(t.design)
            } else {
                theme::ui_semibold(t.design)
            }),
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    )
    .padding(if t.glass { [7, 14] } else { [6, 14] })
    .class(theme::btn_secondary_cls(false))
    .on_press(Message::ToggleArrange);

    let stage_title = match output {
        OutputState::Preview => "Sample rig",
        OutputState::Disconnected => "Offline",
        OutputState::NoZones | OutputState::Connected => "Lighting",
    };
    let zones_label = if active_zones == 1 { "zone" } else { "zones" };
    let leds_label = if total_leds == 1 { "LED" } else { "LEDs" };
    let stage_stats = if active_zones == 0 {
        "No zones enabled".to_owned()
    } else if gallery_inner_w >= 640.0 && app.selected_zone.is_none() && app.snapshot.fps > 0.0 {
        format!(
            "{active_zones} {zones_label} · {total_leds} {leds_label} · {:.0} FPS",
            app.snapshot.fps
        )
    } else {
        format!("{active_zones} {zones_label} · {total_leds} {leds_label}")
    };
    let stage_title_row = row![
        icon_canvas(UiIcon::Lighting, theme::rgb(p.ink_2), 17.0),
        text(stage_title)
            .size(17)
            .font(theme::display_semibold(t.design))
            .color(theme::rgb(p.ink)),
        text(stage_stats)
            .size(12)
            .font(font)
            .color(theme::rgb(p.ink_3)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let mut stage_actions = row![]
        .spacing(if t.glass { 10 } else { 9 })
        .align_y(Alignment::Center);
    if matches!(output, OutputState::Preview | OutputState::Disconnected) {
        stage_actions = stage_actions.push(
            button(
                text(if crate::launch_flags().preview {
                    "Explore"
                } else {
                    "Connect lights"
                })
                .size(12)
                .font(ui_medium(t.design)),
            )
            .padding([7, 12])
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::OpenSetupGuide(crate::SetupGoal::Lighting)),
        );
    }
    if let Some(zone_cfg) = app.selected_zone_cfg() {
        let is_flashing = app.snapshot.identify_zone.as_deref() == Some(zone_cfg.id.as_str());
        let has_override = scene.zone_overrides.contains_key(&zone_cfg.id);
        if output == OutputState::Connected {
            stage_actions = stage_actions.push(
                button(
                    row![
                        icon_canvas(
                            UiIcon::Sparkle,
                            theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi }),
                            13.0
                        ),
                        text(if is_flashing {
                            "Blinking…"
                        } else {
                            "Identify"
                        })
                        .size(if t.glass { 12.0 } else { 11.5 })
                        .font(font),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding(if t.glass { [7, 12] } else { [5, 11] })
                .class(theme::btn_secondary_cls(is_flashing))
                .on_press(Message::IdentifyZone(zone_cfg.id.clone())),
            );
        }
        if has_override {
            stage_actions = stage_actions.push(
                button(
                    text("Follow rig")
                        .size(if t.glass { 12.0 } else { 11.5 })
                        .font(font),
                )
                .padding(if t.glass { [7, 12] } else { [5, 11] })
                .class(theme::btn_secondary_cls(false))
                .on_press(Message::ClearZoneOverride(zone_cfg.id.clone())),
            );
        }
    } else if !scene.zone_overrides.is_empty() && app.confirm_zone_reset {
        stage_actions = stage_actions
            .push(
                button(text("Cancel").size(12).font(font))
                    .padding([7, 10])
                    .class(theme::btn_secondary_cls(false))
                    .on_press(Message::ConfirmZoneReset(false)),
            )
            .push(
                button(
                    text("Clear all overrides")
                        .size(12)
                        .font(ui_medium(t.design)),
                )
                .padding([7, 12])
                .style(theme::btn_danger(t))
                .on_press(Message::ClearAllZoneOverrides),
            );
    } else if !scene.zone_overrides.is_empty() {
        stage_actions = stage_actions.push(
            button(
                row![
                    icon_canvas(UiIcon::Reset, theme::rgb(p.ink_2), 12.5),
                    text(if scene.zone_overrides.len() == 1 {
                        "Clear 1 override".to_string()
                    } else {
                        format!("Clear {} overrides", scene.zone_overrides.len())
                    })
                    .size(if t.glass { 12.0 } else { 11.5 })
                    .font(font),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding(if t.glass { [7, 12] } else { [5, 11] })
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::ConfirmZoneReset(true)),
        );
    }
    if !app.snapshot.config.zones.is_empty() {
        stage_actions = stage_actions.push(arrange_btn);
    }
    let stage_header: Element<'_, Message> = if gallery_inner_w < 480.0
        || (app.confirm_zone_reset && gallery_inner_w < 725.0)
        || (gallery_inner_w < 630.0
            && (app.selected_zone.is_some() || !scene.zone_overrides.is_empty()))
    {
        column![
            stage_title_row.wrap().vertical_spacing(4),
            stage_actions.wrap().vertical_spacing(6),
        ]
        .spacing(8)
        .into()
    } else {
        row![
            stage_title_row,
            Space::new().width(Length::Fill),
            stage_actions,
        ]
        .spacing(9)
        .align_y(Alignment::Center)
        .into()
    };

    // Clickable Zone Filter Pill Strip (`Whole Rig` + compact pills for key zones with live RGB dots)
    let whole_rig_active = app.selected_zone.is_none();
    // Glass: Medium marks the selected filter (the frosted pill already carries the state).
    let pill_font = |selected: bool| {
        if selected {
            if t.glass {
                ui_medium(t.design)
            } else {
                theme::ui_semibold(t.design)
            }
        } else {
            font
        }
    };
    let pill_size = if t.glass { 12.0 } else { 11.5 };
    let mut zone_strip = row![
        button(
            row![
                color_dot(app.snapshot.average_rgb, 8.5),
                text("Whole rig")
                    .size(pill_size)
                    .font(pill_font(whole_rig_active)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding(if t.glass { [6, 12] } else { [5, 11] })
        .class(theme::segmented_pill_cls(whole_rig_active))
        .on_press(Message::SelectWholeRig),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    let max_zone_pills = ((gallery_inner_w - 90.0) / 90.0).floor().clamp(2.0, 9.0) as usize;
    let enabled_zones: Vec<_> = app
        .snapshot
        .config
        .zones
        .iter()
        .filter(|z| z.enabled)
        .collect();
    let zone_pairs: Vec<(&str, &str)> = enabled_zones
        .iter()
        .map(|z| (z.id.as_str(), z.name.as_str()))
        .collect();
    let picked = pick_zone_pill_indices(&zone_pairs, app.selected_zone.as_deref(), max_zone_pills);
    for &idx in &picked {
        let z = enabled_zones[idx];
        let short_lbl = compact_zone_pill_name(&z.name);
        let is_selected = app.selected_zone.as_deref() == Some(z.id.as_str());
        let dot_rgb = live_zone_dot_rgb(app, &z.id, active_params.color);
        let has_ov = scene.zone_overrides.contains_key(&z.id);
        let zid = z.id.clone();
        let pill_text: Cow<'_, str> = if has_ov {
            Cow::Owned(format!("{short_lbl} •"))
        } else {
            short_lbl
        };

        let select = button(
            row![
                color_dot(dot_rgb, 8.0),
                text(pill_text).size(pill_size).font(pill_font(is_selected)),
            ]
            .spacing(if t.glass { 6 } else { 5 })
            .align_y(Alignment::Center),
        )
        .padding(if t.glass { [6, 11] } else { [5, 10] })
        .class(theme::segmented_pill_cls(is_selected))
        .on_press(Message::Stage(StageMessage::SelectZone(Some(zid))));
        zone_strip = zone_strip.push(tip(select, z.name.as_str(), t));
    }

    if picked.len() < enabled_zones.len() {
        zone_strip = zone_strip.push(all_zones_menu(&zone_pairs, t));
    }

    let zone_filter_bar = container(zone_strip.wrap().vertical_spacing(4))
        .padding(3)
        .width(Length::Fill)
        .style(theme::segmented_track_style(t));

    let mut hero_col = column![stage_header].spacing(if t.glass { 12 } else { 8 });
    if enabled_zones.is_empty() {
        let prompt = if app.snapshot.config.zones.is_empty() {
            "Add a zone in Devices to preview your lights."
        } else {
            "Enable a zone in Devices to see it here."
        };
        hero_col = hero_col.push(
            container(
                column![
                    text(prompt).font(font).size(13).color(theme::rgb(p.ink_2)),
                    button(text("Open Devices").font(ui_medium(t.design)).size(12.5))
                        .padding([7, 14])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::SelectTab(crate::Tab::Devices)),
                ]
                .align_x(Alignment::Center)
                .spacing(10),
            )
            .center_x(Length::Fill)
            .center_y(Length::Fixed(stage_h))
            .style(theme::bento_stage_well_style(t)),
        );
    } else {
        hero_col = hero_col.push(zone_filter_bar).push(
            container(stage_el)
                .width(Length::Fill)
                .clip(true)
                .style(theme::bento_stage_well_style(t)),
        );
    }

    let rig_hero_card = theme::shadow_wrap(
        container(hero_col)
            .padding(t.pad(if t.glass { 16 } else { 12 }))
            .width(Length::Fill)
            .style(theme::hero_panel_style(t)),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, true),
    )
    .width(Length::Fill);

    // -----------------------------------------------------------------------
    // Calm 3-Tab Browse Gallery (`Effects` | `Harmonies` | `Studio Looks`)
    // -----------------------------------------------------------------------
    let gallery_tab = app.lighting_gallery_tab.min(2);
    let mut gallery_tabs = row![].spacing(3).align_y(Alignment::Center);
    for (idx, label) in [(0u8, "Effects"), (1, "Harmonies"), (2, "Studio looks")] {
        let on = gallery_tab == idx;
        gallery_tabs = gallery_tabs.push(
            button(
                text(label)
                    .size(if t.glass { 12.5 } else { 12.0 })
                    .font(pill_font(on)),
            )
            .padding(if t.glass { [6, 14] } else { [5, 14] })
            .class(theme::segmented_pill_cls(on))
            .on_press(Message::SetLightingGalleryTab(idx)),
        );
    }
    let gallery_switcher = container(gallery_tabs)
        .padding(3)
        .style(theme::segmented_track_style(t));

    let mut gallery_header = row![gallery_switcher]
        .spacing(10)
        .align_y(Alignment::Center);
    if gallery_inner_w >= 425.0 {
        let label = if let Some(zone) = app.selected_zone_cfg() {
            format!("Editing {}", truncate_str(&zone.name, 16))
        } else if scene.zone_overrides.is_empty() {
            "Editing the whole rig".to_owned()
        } else {
            "Overrides stay separate".to_owned()
        };
        gallery_header = gallery_header
            .push(Space::new().width(Length::Fill))
            .push(text(label).size(12).font(font).color(theme::rgb(p.ink_2)));
    }

    let gallery_body: Element<'_, Message> = match gallery_tab {
        0 => {
            let effect_thumb_h = if t.glass {
                // Taller, media-style thumbnails: the gallery has the room for them.
                ((window_h - 860.0) * 0.06 + 54.0).clamp(42.0, 64.0)
            } else {
                ((window_h - 860.0) * 0.04 + 40.0).clamp(38.0, 48.0)
            };
            let gap = if t.glass { 12 } else { 8 };
            let effect_cols: usize = if gallery_inner_w < 210.0 {
                1
            } else if gallery_inner_w < 360.0 {
                2
            } else if gallery_inner_w < 500.0 {
                3
            } else {
                4
            };
            let effect_tile_w = (gallery_inner_w
                - (effect_cols.saturating_sub(1) as f32) * gap as f32)
                / (effect_cols as f32);
            // Narrow tiles take a hair smaller label so two-word names stay on one line.
            let tile_label = if effect_tile_w < 140.0 { 12.0 } else { 12.5 };
            let mut grid_rows: Vec<Element<'a, Message>> =
                Vec::with_capacity(EffectId::ALL.len().div_ceil(effect_cols));
            for (row_idx, chunk) in EffectId::ALL.chunks(effect_cols).enumerate() {
                let mut r_items: Vec<Element<'a, Message>> = Vec::with_capacity(effect_cols);
                for (col_idx, &e) in chunk.iter().enumerate() {
                    let active = active_effect == e
                        && (e != EffectId::Studio || scene.active_studio_effect.is_none());
                    let thumb = iced::widget::canvas(EffectThumbCanvas {
                        effect: e,
                        color: primary_colour(e, active_params),
                        secondary: secondary_colour(e, active_params),
                        palette: p,
                        accent_override: t.accent_override,
                        anim_t: app.anim_t,
                        // Glass: the tile alone carries the selection ring.
                        selected: active,
                        animated: active,
                    })
                    .width(Length::Fill)
                    .height(Length::Fixed(effect_thumb_h));

                    let wave = row_idx + col_idx;
                    let pop = if active { pulse.pop } else { 0.0 };
                    if t.glass {
                        r_items.push(tile_motion(
                            app,
                            button(
                                column![
                                    thumb,
                                    text(e.label())
                                        .size(tile_label)
                                        .font(if active {
                                            theme::ui_semibold(t.design)
                                        } else {
                                            ui_medium(t.design)
                                        })
                                        .color(theme::rgb(if active { p.ink } else { p.ink_2 })),
                                ]
                                .spacing(8)
                                .align_x(Alignment::Center),
                            )
                            .padding(Padding {
                                top: 6.0,
                                right: 6.0,
                                bottom: 8.0,
                                left: 6.0,
                            })
                            .width(Length::Fill)
                            .class(glass_gallery_tile_cls(active, accent, pulse))
                            .on_press(Message::SelectEffect(e)),
                            wave,
                            pop,
                        ));
                        continue;
                    }

                    r_items.push(tile_motion(
                        app,
                        button(
                            column![
                                container(thumb).width(Length::Fill).clip(true),
                                text(e.label())
                                    .size(12.5)
                                    .font(theme::ui_semibold(t.design))
                                    .color(theme::rgb(if active { p.brass_hi } else { p.ink })),
                            ]
                            .spacing(5)
                            .align_x(Alignment::Center),
                        )
                        .padding([6, 8])
                        .width(Length::Fill)
                        .class(card_tile_cls(active, accent, pulse))
                        .on_press(Message::SelectEffect(e)),
                        wave,
                        pop,
                    ));
                }
                for _ in chunk.len()..effect_cols {
                    r_items.push(Space::new().width(Length::Fill).into());
                }
                grid_rows.push(Row::with_children(r_items).spacing(gap).into());
            }
            Column::with_children(grid_rows).spacing(gap).into()
        }
        1 => lighting_harmony_grid(app, active_params, t),
        _ => lighting_studio_looks_grid(app, t, font, gallery_inner_w),
    };

    let effects_gallery_inner = container(
        column![
            gallery_header,
            theme::styled_scrollable(
                container(gallery_body)
                    .padding(Padding {
                        top: 0.0,
                        right: 10.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill),
                t,
            )
            .height(Length::Fill),
        ]
        .spacing(if t.glass { 14 } else { 10 })
        .height(Length::Fill),
    )
    .padding(t.pad(if t.glass { 16 } else { 13 }))
    .width(Length::Fill)
    .height(Length::Fill)
    // Glass: neutral frost so the thumbnails carry the colour.
    .class(theme::rich_instrument_card_cls(
        if t.glass { None } else { Some(t.pink_rose) },
        false,
    ));

    let effects_gallery_card = theme::shadow_wrap(
        effects_gallery_inner,
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill)
    .height(if stacked_layout {
        Length::Fixed(340.0)
    } else {
        Length::Fill
    });

    let left_col = column![rig_hero_card, effects_gallery_card]
        .spacing(t.sp(if t.glass { 16 } else { 12 }))
        .width(if stacked_layout {
            Length::Fill
        } else {
            Length::FillPortion(7)
        })
        .height(if stacked_layout {
            Length::Shrink
        } else {
            Length::Fill
        });

    // -----------------------------------------------------------------------
    // 2. RIGHT INSPECTOR DOCK (`FillPortion(4)`)
    // -----------------------------------------------------------------------
    // Understated 2-column compact Quick Profiles pill grid (symmetrical outer frames)
    let mut presets_grid = column![].spacing(8);
    if app.snapshot.config.presets.is_empty() {
        presets_grid = presets_grid.push(
            text("Save this lighting and fan curve as your first profile.")
                .font(font)
                .size(12)
                .color(theme::rgb(p.ink_2)),
        );
    }
    for chunk in app.snapshot.config.presets.chunks(2) {
        let mut r = row![].spacing(8);
        for preset in chunk {
            let active = app.snapshot.config.active_preset.as_deref() == Some(&preset.id);
            let can_delete =
                app.snapshot.config.presets.len() > 1 && !is_builtin_preset(&preset.id);
            let describe_profile = || {
                let name = truncate_str(&preset.name, 45);
                let curve = truncate_str(&preset.fan_curve, 30);
                format!(
                    "{name} · {} at {}%\nFan curve: {curve}",
                    preset.effect.label(),
                    preset.brightness
                )
            };
            let dot_col = crate::views::scene_dot_color(preset.effect, &preset.params);

            // Glass: the ring marks the active tile, so its name stays in ink.
            let (name_font, name_col, sub_size) = if t.glass {
                (
                    if active {
                        theme::ui_semibold(t.design)
                    } else {
                        ui_medium(t.design)
                    },
                    p.ink,
                    11.0,
                )
            } else {
                (
                    theme::ui_semibold(t.design),
                    if active { p.brass_hi } else { p.ink },
                    10.5,
                )
            };
            let delete_btn = |pad: [u16; 2]| {
                button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_3), 10.5))
                    .padding(pad)
                    .class(theme::btn_ghost_cls(false))
                    .on_press(Message::ConfirmDeletePreset(Some(preset.id.clone())))
            };
            // Narrow glass tiles: the delete cross moves onto the effect line so the profile
            // name keeps the full width (a nested button takes the click before the tile).
            let delete_inline = (t.glass || t.chapters()) && can_delete && profile_tile_w < 170.0;
            let label_chars = ((profile_tile_w - 59.0) / 7.0).clamp(7.0, 20.0) as usize;
            let name_text = text(truncate_str(&preset.name, label_chars))
                .size(12.5)
                .font(name_font)
                .color(theme::rgb(name_col));
            let sub_text = text(truncate_str(preset.effect.label(), label_chars + 2))
                .size(sub_size)
                .font(font)
                .color(theme::rgb(p.ink_3));
            let text_col = if delete_inline {
                column![
                    name_text,
                    row![
                        sub_text,
                        Space::new().width(Length::Fill),
                        delete_btn([0, 3])
                    ]
                    .align_y(Alignment::Center),
                ]
            } else {
                column![name_text, sub_text]
            };
            let mut pill_row = row![
                color_dot(dot_col, 10.0),
                text_col
                    .spacing(if t.glass { 2 } else { 1 })
                    .width(Length::Fill),
            ]
            .spacing(if t.glass { 10 } else { 8 })
            .align_y(Alignment::Center);

            if active {
                pill_row = pill_row.push(icon_canvas(UiIcon::Check, theme::rgb(p.brass_hi), 12.0));
            }

            // The profile that just became active pops and glows with the lighting change.
            let pop = if active { pulse.pop } else { 0.0 };
            if t.glass {
                // The whole tile is the button, so it lifts on hover like the gallery tiles.
                if can_delete && !delete_inline {
                    pill_row = pill_row.push(delete_btn([3, 5]));
                }
                let btn = button(pill_row)
                    .padding([9, 12])
                    .width(Length::Fill)
                    .class(glass_profile_tile_cls(active, accent, pulse))
                    .on_press(Message::ApplyPreset(preset.id.clone()));
                let btn = tip(btn, describe_profile(), t);
                r = r.push(if pop > 0.0 {
                    shift(btn, Vector::ZERO, 1.0 + 0.03 * pop)
                } else {
                    btn
                });
                continue;
            }

            let select_btn = button(pill_row)
                .padding(0)
                .width(Length::Fill)
                .style(theme::btn_frameless(t))
                .on_press(Message::ApplyPreset(preset.id.clone()));

            let card_body: Element<'_, Message> = if can_delete && !delete_inline {
                row![
                    select_btn,
                    button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_3), 10.5))
                        .padding([3, 5])
                        .class(theme::btn_ghost_cls(false))
                        .on_press(Message::ConfirmDeletePreset(Some(preset.id.clone()))),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
            } else {
                select_btn.into()
            };

            let card = container(card_body)
                .padding([7, 10])
                .width(Length::Fill)
                .class(profile_frame_cls(active, accent, pulse));
            let card = tip(card, describe_profile(), t);
            r = r.push(if pop > 0.0 {
                shift(card, Vector::ZERO, 1.0 + 0.03 * pop)
            } else {
                card
            });
        }
        if chunk.len() == 1 {
            let studio_btn = button(
                row![
                    icon_canvas(UiIcon::Studio, theme::rgb(p.ink_2), 14.0),
                    column![
                        text("Open Studio")
                            .size(12.5)
                            .font(ui_medium(t.design))
                            .color(theme::rgb(p.ink)),
                        text("Edit layers")
                            .size(11.0)
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(if t.glass { 2 } else { 1 })
                    .width(Length::Fill),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(if t.glass { [9, 12] } else { [7, 10] })
            .class(theme::btn_secondary_cls(false))
            .on_press(Message::SelectTab(crate::Tab::Studio));
            r = r.push(studio_btn);
        }
        presets_grid = presets_grid.push(r);
    }

    let profile_title = row![
        icon_canvas(UiIcon::Sparkle, theme::rgb(p.ink_2), 15.0),
        text(format!("Profiles ({})", app.snapshot.config.presets.len()))
            .size(15)
            .font(theme::display_semibold(t.design))
            .color(theme::rgb(p.ink)),
        Space::new().width(Length::Fill),
        text("All lights & fans")
            .size(12)
            .font(ui_medium(t.design))
            .color(theme::rgb(p.ink_2)),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    let grid = container(
        theme::styled_scrollable(
            container(presets_grid)
                .padding(Padding {
                    right: 9.0,
                    ..Padding::ZERO
                })
                .width(Length::Fill),
            t,
        )
        .height(Length::Shrink),
    )
    .max_height(profile_grid_height(
        app.window_size.height,
        stacked_layout,
        t.glass,
    ));
    let profiles_card = theme::shadow_wrap(
        container(
            column![profile_title, grid, profile_actions(app, t)].spacing(if t.glass {
                12
            } else {
                10
            }),
        )
        .padding(t.pad(if t.glass { 16 } else { 14 }))
        .width(Length::Fill)
        .class(theme::rich_instrument_card_cls(
            if t.glass { None } else { Some(p.brass) },
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill);

    let colour_controls = || colour_studio(app, t, inspector_inner_w);

    let (scope, scoped) = if let Some(zone) = app.selected_zone_cfg() {
        let own = scene.zone_overrides.contains_key(&zone.id);
        let target = truncate_str(&zone.name, 28);
        let qualifier = if own { "Custom" } else { "Follows rig" };
        (format!("{target} · {qualifier}"), own)
    } else {
        let scope = match scene.zone_overrides.len() {
            0 => "Whole rig".to_owned(),
            1 => "Whole rig · 1 zone has its own effect".to_owned(),
            n => format!("Whole rig · {n} zones have their own effects"),
        };
        (scope, false)
    };
    let description = match active_effect {
        EffectId::Heatmap => "CPU and GPU temperatures blend from mint to red.",
        EffectId::Temperature => "The selected sensor blends the cool and hot colours.",
        EffectId::Off if app.selected_zone.is_some() => "This zone stays dark.",
        EffectId::Off => "Zones following the rig stay dark.",
        EffectId::Solid => "One steady colour.",
        EffectId::Cycle => "All selected LEDs drift through the spectrum together.",
        EffectId::Rainbow => "Bands of colour sweep across the LEDs.",
        EffectId::Pulse => "The light flashes with the beat in your chosen colour.",
        EffectId::Studio if app.selected_zone.is_some() => {
            "Studio edits the whole rig. Pick a saved Studio look to change this zone."
        }
        _ => active_effect.description(),
    };
    let inspector_header = column![
        text(scope)
            .size(12)
            .font(ui_medium(t.design))
            .color(theme::rgb(if scoped { p.brass_hi } else { p.ink_2 })),
        text(active_effect.label())
            .size(21)
            .font(theme::display_semibold(t.design))
            .color(theme::rgb(p.ink)),
        text(description)
            .size(12.5)
            .font(font)
            .color(theme::rgb(p.ink_3)),
    ]
    .spacing(5)
    .width(Length::Fill);

    let mut inspector_col = column![inspector_header, hairline_divider(t)]
        .spacing(if window_h < 760.0 { 10 } else { 14 });

    // Live 24-band AudioVisualizerCanvas when audio effects are active
    if matches!(active_effect, EffectId::Spectrum | EffectId::Pulse) {
        let audio_viz = iced::widget::canvas(AudioVisualizerCanvas {
            bands: app.snapshot.audio_bands,
            bass: app.snapshot.audio_bass,
            beat: app.snapshot.audio_frame.beat,
            palette: p,
            accent_override: t.accent_override,
            active: eff.on,
        })
        .width(Length::Fill)
        .height(Length::Fixed(54.0));
        let viz = container(audio_viz)
            .padding(if t.glass { 8 } else { 7 })
            .width(Length::Fill);
        inspector_col = inspector_col.push(if t.glass {
            viz.style(glass_recess(0.18))
        } else {
            viz.style(theme::well_style(t))
        });
        if let Some(err) = app.snapshot.audio_last_error.as_deref() {
            inspector_col = inspector_col.push(
                container(
                    row![
                        status_dot(p.warm, 6.5),
                        text(format!("Audio capture: {err}"))
                            .size(11.5)
                            .font(font)
                            .color(theme::rgb(p.warm))
                            .width(Length::Fill),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::banner_style(t, p.warm)),
            );
        }
    }

    // Glass: more air between controls so the panel reads calm, not packed.
    let mut controls_col = column![].spacing(if t.glass { 20 } else { 12 });

    match active_effect {
        EffectId::Studio => {
            controls_col = controls_col.push(
                button(
                    row![
                        icon_canvas(UiIcon::Studio, theme::rgb(t.primary_ink), 15.0),
                        text("Edit layers in Studio")
                            .size(13)
                            .font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                )
                .padding([10, 16])
                .width(Length::Fill)
                .style(theme::btn_primary(t))
                .on_press(Message::SelectTab(crate::Tab::Studio)),
            );
        }
        EffectId::Screen => {
            if let Some(err) = app.snapshot.screen_last_error.as_deref() {
                controls_col = controls_col.push(
                    container(
                        row![
                            status_dot(p.warm, 6.5),
                            text(format!("Screen capture: {err}"))
                                .size(11.5)
                                .font(font)
                                .color(theme::rgb(p.warm))
                                .width(Length::Fill),
                        ]
                        .spacing(7)
                        .align_y(Alignment::Center),
                    )
                    .padding([7, 10])
                    .width(Length::Fill)
                    .style(theme::banner_style(t, p.warm)),
                );
            }
            controls_col = controls_col
                .push(
                    checkbox(active_params.mirror)
                        .label("Mirror screen left-to-right")
                        .style(theme::checkbox_style(t))
                        .on_toggle(|v| Message::PatchSceneParams(SceneParamPatch::Mirror(v))),
                )
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Colour boost (saturation)",
                    format!("{}%", active_params.saturation),
                    0,
                    100,
                    active_params.saturation as u16,
                    Some(t.pink_rose),
                    |v| Message::PatchSceneParams(SceneParamPatch::Saturation(v as u8)),
                ));
        }
        EffectId::Spectrum => {
            controls_col = controls_col
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Audio sensitivity",
                    format!("{}%", active_params.sensitivity),
                    10,
                    100,
                    active_params.sensitivity as u16,
                    Some(t.data_primary),
                    |v| Message::PatchSceneParams(SceneParamPatch::Sensitivity(v as u8)),
                ))
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Hue shift",
                    format!("{}°", active_params.hue_shift),
                    0,
                    359,
                    active_params.hue_shift,
                    Some(t.pink_rose),
                    |v| Message::PatchSceneParams(SceneParamPatch::HueShift(v)),
                ))
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Direction",
                    format!("{}°", active_params.angle),
                    0,
                    359,
                    active_params.angle,
                    None,
                    |v| Message::PatchSceneParams(SceneParamPatch::Angle(v)),
                ));
        }
        EffectId::Pulse => {
            inspector_col = inspector_col
                .push(colour_controls())
                .push(hairline_divider(t));
            controls_col = controls_col
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Beat sensitivity",
                    format!("{}%", active_params.sensitivity),
                    10,
                    100,
                    active_params.sensitivity as u16,
                    Some(t.pink_rose),
                    |v| Message::PatchSceneParams(SceneParamPatch::Sensitivity(v as u8)),
                ))
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Idle floor glow",
                    format!("{}%", active_params.floor),
                    0,
                    60,
                    active_params.floor as u16,
                    Some(t.data_secondary),
                    |v| Message::PatchSceneParams(SceneParamPatch::Floor(v as u8)),
                ));
        }
        EffectId::Temperature | EffectId::Heatmap => {
            let (reading, missing) = if app.engine_dead {
                ("Hardware engine stopped. Restart Airglow.".into(), true)
            } else {
                temperature_status(active_effect, active_params.temp_source, &app.snapshot.sensors, unit)
            };
            let mut sensor_line = row![
                text(reading)
                    .size(12)
                    .font(ui_medium(t.design))
                    .width(Length::Fill)
                    .color(theme::rgb(if missing { p.warm } else { p.ink_2 })),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if missing {
                sensor_line = sensor_line.push(
                    button(text("Devices").font(font).size(12))
                        .padding([5, 9])
                        .class(theme::btn_secondary_cls(false))
                        .on_press(Message::SelectTab(crate::Tab::Devices)),
                );
            }
            inspector_col = inspector_col.push(sensor_line);
            if active_effect == EffectId::Temperature {
                let mut src_btns = row![].spacing(3);
                for src in TempSource::ALL {
                    let short = match src {
                        TempSource::Max => "Hotter",
                        TempSource::Cpu => "CPU",
                        TempSource::Gpu => "GPU",
                        TempSource::Liquid => "Coolant",
                    };
                    let on = active_params.temp_source == src;
                    src_btns = src_btns.push(
                        button(
                            container(text(short).size(12).font(if on {
                                ui_medium(t.design)
                            } else {
                                font
                            }))
                            .center_x(Length::Fill),
                        )
                        .padding([6, 4])
                        .width(Length::Fill)
                        .class(theme::segmented_pill_cls(on))
                        .on_press(Message::PatchSceneParams(SceneParamPatch::TempSource(src))),
                    );
                }
                inspector_col = inspector_col
                    .push(
                        container(src_btns)
                            .padding(3)
                            .width(Length::Fill)
                            .style(theme::segmented_track_style(t)),
                    )
                    .push(colour_controls())
                    .push(hairline_divider(t));
            }
            let (cool_val, hot_val) =
                thermal_threshold_slider_values(active_params.cool_temp, active_params.hot_temp);
            controls_col = controls_col
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Cool threshold",
                    unit.format_temp(cool_val as f32),
                    20,
                    75,
                    cool_val as u16,
                    Some(t.data_primary),
                    |v| Message::PatchSceneParams(SceneParamPatch::CoolTemp(v as u8)),
                ))
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Hot threshold",
                    unit.format_temp(hot_val as f32),
                    40,
                    100,
                    hot_val as u16,
                    Some(p.hot),
                    |v| Message::PatchSceneParams(SceneParamPatch::HotTemp(v as u8)),
                ));
        }
        EffectId::Off => {}
        EffectId::CelestialOdyssey
        | EffectId::AbyssalReef
        | EffectId::TempestNocturne
        | EffectId::SolarGenesis => {
            if let Some(meta) = active_effect.journey_meta() {
                const ROMAN: [&str; 5] = ["I", "II", "III", "IV", "V"];
                let fmt_mmss = |secs: f32| -> String {
                    let s = secs.max(0.0).round() as u32;
                    format!("{}:{:02}", s / 60, s % 60)
                };
                let elapsed = match app.selected_zone.as_deref() {
                    Some(zid) => {
                        if let Some(ov) = eff.zone_overrides.get(zid) {
                            if ov.effect == active_effect {
                                app.snapshot
                                    .zone_effect_elapsed
                                    .get(zid)
                                    .copied()
                                    .unwrap_or(0.0)
                                    .rem_euclid(meta.duration_s)
                            } else {
                                0.0
                            }
                        } else if eff.effect == active_effect {
                            app.snapshot.effect_elapsed.rem_euclid(meta.duration_s)
                        } else {
                            0.0
                        }
                    }
                    None => {
                        if eff.effect == active_effect {
                            app.snapshot.effect_elapsed.rem_euclid(meta.duration_s)
                        } else {
                            0.0
                        }
                    }
                };
                let (act_idx, act, _) = meta.current_act(elapsed);
                let frac = (elapsed / meta.duration_s).clamp(0.0, 1.0);
                let fill_units = ((frac * 1000.0).round() as u16).clamp(1, 1000);
                let rem_units = 1000u16.saturating_sub(fill_units);

                let mut act_pills = row![].spacing(3);
                for (idx, a) in meta.acts.iter().enumerate() {
                    let is_cur = idx == act_idx;
                    let start_s = a.start_s;
                    act_pills = act_pills.push(
                        button(
                            container(
                                text(ROMAN[idx.min(4)])
                                    .size(if t.glass { 11.5 } else { 11.0 })
                                    .font(if is_cur {
                                        theme::ui_semibold(t.design)
                                    } else {
                                        font
                                    }),
                            )
                            .center_x(Length::Fill),
                        )
                        .padding(if t.glass { [5, 6] } else { [4, 6] })
                        .width(Length::Fill)
                        .class(theme::segmented_pill_cls(is_cur))
                        .on_press(Message::SeekEffect(start_s)),
                    );
                }

                let bar_accent = theme::rgb(p.brass_hi);
                let bar_track_bg = if t.glass {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.12)
                } else {
                    theme::rgba(p.line, 0.75)
                };
                let mut prog_row = row![
                    container(Space::new().height(3.5))
                        .width(Length::FillPortion(fill_units))
                        .style(move |_| iced::widget::container::Style {
                            background: Some(Background::Color(bar_accent)),
                            border: Border {
                                radius: Radius::from(2.0),
                                ..Default::default()
                            },
                            ..Default::default()
                        }),
                ];
                if rem_units > 0 {
                    prog_row = prog_row.push(Space::new().width(Length::FillPortion(rem_units)));
                }
                let progress_track = container(prog_row).width(Length::Fill).style(move |_| {
                    iced::widget::container::Style {
                        background: Some(Background::Color(bar_track_bg)),
                        border: Border {
                            radius: Radius::from(2.0),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                });

                let journey_header = row![
                    text(format!("Act {} · {}", ROMAN[act_idx.min(4)], act.name))
                        .size(12.5)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.ink))
                        .width(Length::Fill),
                    text(format!(
                        "{} / {}",
                        fmt_mmss(elapsed),
                        fmt_mmss(meta.duration_s)
                    ))
                    .size(11.5)
                    .font(mono)
                    .color(theme::rgb(p.ink_3)),
                    button(icon_canvas(UiIcon::Reset, theme::rgb(p.ink_2), 12.0))
                        .padding([4, 6])
                        .class(theme::btn_ghost_cls(false))
                        .on_press(Message::SeekEffect(0.0)),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let journey_body = column![
                    journey_header,
                    container(act_pills)
                        .padding(3)
                        .width(Length::Fill)
                        .style(theme::segmented_track_style(t)),
                    progress_track,
                    text(act.summary)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(9);

                let journey_card = container(journey_body)
                    .padding(if t.glass { [11, 12] } else { [9, 11] })
                    .width(Length::Fill);
                let journey_card = if t.glass {
                    journey_card.style(glass_recess(0.16))
                } else {
                    journey_card.style(theme::well_style(t))
                };

                inspector_col = inspector_col.push(journey_card).push(hairline_divider(t));

                let eff_dur = journeys::effective_duration_s(meta.duration_s, active_params.speed);
                controls_col = controls_col
                    .push(inspector_pill_slider(
                        t,
                        font,
                        "Speed",
                        format!("{}% · {}", active_params.speed, fmt_mmss(eff_dur)),
                        0,
                        100,
                        active_params.speed as u16,
                        Some(t.data_primary),
                        |v| Message::PatchSceneParams(SceneParamPatch::Speed(v as u8)),
                    ))
                    .push(inspector_pill_slider(
                        t,
                        font,
                        "Direction",
                        format!("{}°", active_params.angle),
                        0,
                        359,
                        active_params.angle,
                        Some(t.data_secondary),
                        |v| Message::PatchSceneParams(SceneParamPatch::Angle(v)),
                    ))
                    .push(inspector_pill_slider(
                        t,
                        font,
                        "Colour shift",
                        format!("{}°", active_params.hue_shift),
                        0,
                        359,
                        active_params.hue_shift,
                        Some(t.pink_rose),
                        |v| Message::PatchSceneParams(SceneParamPatch::HueShift(v)),
                    ));
            }
        }
        _ => {
            if uses_picker(active_effect) {
                inspector_col = inspector_col
                    .push(colour_controls())
                    .push(hairline_divider(t));
            }
        }
    }

    for &control in effect_controls(active_effect) {
        controls_col = controls_col.push(effect_control(t, active_effect, active_params, control));
    }
    inspector_col = inspector_col.push(controls_col);

    let inspector_body: Element<'_, Message> = if stacked_layout {
        container(inspector_col).width(Length::Fill).into()
    } else {
        theme::styled_scrollable(
            container(inspector_col)
                .padding(Padding {
                    top: 0.0,
                    right: 10.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
            t,
        )
        .height(Length::Fill)
        .into()
    };

    let inspector_footer = inspector_footer(app, t, output);

    let inspector_card = theme::shadow_wrap(
        container(
            column![inspector_body, inspector_footer]
                .spacing(if t.glass { 12 } else { 10 })
                .height(if stacked_layout {
                    Length::Shrink
                } else {
                    Length::Fill
                }),
        )
        .padding(t.pad(if t.glass { 16 } else { 15 }))
        .width(Length::Fill)
        .height(if stacked_layout {
            Length::Shrink
        } else {
            Length::Fill
        })
        .class(theme::rich_instrument_card_cls(
            if t.glass {
                None
            } else {
                Some(t.data_secondary)
            },
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill)
    .height(if stacked_layout {
        Length::Shrink
    } else {
        Length::Fill
    });

    let right_dock = column![profiles_card, inspector_card]
        .spacing(t.sp(if t.glass { 16 } else { 14 }))
        .width(if stacked_layout {
            Length::Fill
        } else {
            Length::FillPortion(4)
        })
        .height(if stacked_layout {
            Length::Shrink
        } else {
            Length::Fill
        });

    let root_content: Element<'_, Message> = if stacked_layout {
        theme::styled_scrollable(
            container(column![left_col, right_dock].spacing(t.sp(16)))
                .padding(Padding {
                    top: 0.0,
                    right: 10.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
            t,
        )
        .height(Length::Fill)
        .into()
    } else {
        row![left_col, right_dock]
            .spacing(t.sp(16))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };

    container(root_content)
        .padding([18, 26])
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn thermal_threshold_slider_values(cool_temp: u8, hot_temp: u8) -> (u8, u8) {
    (cool_temp.clamp(20, 75), hot_temp.clamp(40, 100))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harmonies_only_recolour_the_selected_zone() {
        let scene = SceneConfig::default();
        let before = scene.clone();
        let palette = &HARMONIES[2];
        let EngineCommand::SetZoneOverride {
            zone_id,
            override_cfg,
        } = harmony_command(&scene, Some("front"), 2, palette)
        else {
            panic!("a zone palette must not alter the whole rig");
        };
        assert_eq!(zone_id, "front");
        assert_eq!(override_cfg.effect, scene.effect);
        assert_eq!(override_cfg.params.colors, palette.colors);
        assert_eq!(override_cfg.params.hot_color, palette.colors[2]);
        assert_eq!(override_cfg.params.speed, scene.params.speed);
        assert_eq!(scene, before);
        assert!(matches!(
            harmony_command(&scene, None, 2, palette),
            EngineCommand::ApplyHarmony(2)
        ));
    }

    #[test]
    fn zone_harmony_preserves_zone_effect_speed_and_private_layers() {
        let mut scene = SceneConfig::default();
        let own = ZoneOverride {
            effect: EffectId::Studio,
            params: SceneParams {
                speed: 73,
                ..SceneParams::default()
            },
            studio_stack: Some(scene.studio_stack.clone()),
        };
        scene.zone_overrides.insert("back".into(), own);
        let before = scene.clone();
        let h = &HARMONIES[0];
        let EngineCommand::SetZoneOverride { override_cfg, .. } =
            harmony_command(&scene, Some("back"), 0, h)
        else {
            panic!("expected a zone override");
        };
        assert_eq!(override_cfg.effect, EffectId::Studio);
        assert_eq!(override_cfg.params.speed, 73);
        let layers = override_cfg.studio_stack.unwrap().layers;
        assert_eq!(layers[0].color, h.colors[0]);
        assert_eq!(layers[1].secondary, h.colors[2]);
        assert_eq!(scene, before);
    }

    #[test]
    fn colour_picker_reads_the_actual_gradient_stops_and_swaps_them() {
        let mut p = SceneParams::default();
        let original = p.colors.clone();
        assert_ne!(p.color, original[0]);
        assert_eq!(primary_colour(EffectId::Gradient, &p), original[0]);
        assert_eq!(secondary_colour(EffectId::Gradient, &p), original[1]);
        assert_eq!(primary_colour(EffectId::Solid, &p), p.color);
        swap_colours(EffectId::Gradient, &mut p);
        assert_eq!(p.color, original[1]);
        assert_eq!(p.secondary, original[0]);
        assert_eq!(p.colors, [original[1], original[0]]);
        set_primary_colour(EffectId::FireflySwarm, &mut p, [3, 5, 7]);
        assert_eq!(
            p.colors,
            [[3, 5, 7], FIREFLY_DEFAULT[1], FIREFLY_DEFAULT[2]]
        );
    }

    #[test]
    fn temperature_uses_hot_colour_and_hex_input_supports_short_form() {
        let mut p = SceneParams::default();
        let original = p.clone();
        set_secondary_colour(EffectId::Temperature, &mut p, [40, 50, 60]);
        assert_eq!(p.hot_color, [40, 50, 60]);
        assert_eq!(p.secondary, original.secondary);
        swap_colours(EffectId::Temperature, &mut p);
        assert_eq!(p.color, [40, 50, 60]);
        assert_eq!(p.hot_color, original.color);
        assert_eq!(
            primary_label(EffectId::Temperature, "#883430"),
            "Cool colour"
        );
        assert_eq!(primary_label(EffectId::Gradient, "#abc"), "Enter to apply");
        assert_eq!(primary_label(EffectId::Gradient, "#ff00gg"), "Use #RRGGBB");
    }

    #[test]
    fn effect_controls_match_the_renderer() {
        use EffectControl::*;
        assert!(effect_controls(EffectId::Solid).is_empty());
        assert_eq!(effect_controls(EffectId::Cycle), &[Speed, Saturation]);
        assert_eq!(effect_controls(EffectId::Comet), &[Speed, Tail, Reverse]);
        assert_eq!(effect_controls(EffectId::FireflySwarm), &[Speed, Size]);
        assert_eq!(effect_controls(EffectId::Heatmap), &[Speed]);
        assert!(!uses_picker(EffectId::Heatmap));
        assert!(!uses_picker(EffectId::Rainbow));
        assert!(uses_picker(EffectId::Temperature));
        assert_eq!(secondary_label(EffectId::Temperature), Some("Hot colour"));
    }

    #[test]
    fn temperature_labels_report_missing_cached_and_demo_readings() {
        use airglow_core::{config::TempUnit, sensors::SensorSnapshot};
        let mut sensors = SensorSnapshot::default();
        let status = |effect, snapshot: &SensorSnapshot| {
            temperature_status(effect, TempSource::Cpu, snapshot, TempUnit::F)
        };
        let (text, missing) = status(EffectId::Temperature, &sensors);
        assert!(text.contains("unavailable") && missing);
        sensors.cpu_temp = Some(0.0);
        sensors.online = true;
        let (text, missing) = status(EffectId::Heatmap, &sensors);
        assert!(text.contains("32°F") && text.contains("sample") && missing);
        assert!(text.contains("Simulated"));
        sensors.lhm_connected = true;
        sensors.is_cached_fallback = true;
        let (text, missing) = status(EffectId::Temperature, &sensors);
        assert!(text.contains("Last reading") && !missing);
    }

    #[test]
    fn partial_telemetry_heatmap_discloses_a_missing_lhm_gpu_despite_a_live_peer() {
        use airglow_core::{config::TempUnit, sensors::SensorSnapshot};
        let mut s = SensorSnapshot {
            online: true,
            lhm_connected: true,
            cpu_temp: Some(53.0),
            gpu_temp: Some(58.0),
            ..Default::default()
        };
        s.lhm_thermal.gpu_missing = true;
        let summary = |s: &SensorSnapshot| {
            temperature_status(EffectId::Heatmap, TempSource::Max, s, TempUnit::C)
        };
        let (heatmap, warning) = summary(&s);
        assert!(warning && heatmap.contains("Partial") && heatmap.contains("58°C"));
        s.is_cached_fallback = true;
        assert!(summary(&s).0.contains("Last reading"));
        s.is_cached_fallback = false;
        s.online = false;
        s.lhm_connected = false;
        let (dead, warning) = summary(&s);
        assert!(warning && !dead.contains("58°C") && !dead.contains("Partial"));
    }

    #[test]
    fn linux_hwmon_temperature_effects_use_real_readings_and_warn_on_loss() {
        use airglow_core::{config::TempUnit, sensors::{NativeSensorStatus, SensorSnapshot}};
        let mut sensors = SensorSnapshot {
            online: true,
            native: Some(NativeSensorStatus::default()),
            cpu_temp: Some(53.0),
            gpu_temp: Some(58.0),
            ..Default::default()
        };
        let (heatmap, warning) = temperature_status(
            EffectId::Heatmap, TempSource::Max, &sensors, TempUnit::C,
        );
        assert_eq!(heatmap, "CPU 53°C · GPU 58°C");
        assert!(!warning);
        sensors.native.as_mut().unwrap().gpu_missing = true;
        let (effect, warning) = temperature_status(
            EffectId::Temperature, TempSource::Max, &sensors, TempUnit::C,
        );
        assert!(warning && effect.contains("unavailable"));
    }

    #[test]
    fn preview_and_disconnected_rigs_never_claim_live_output() {
        assert_eq!(OutputState::new(true, true, 4), OutputState::Preview);
        assert_eq!(OutputState::new(false, false, 4), OutputState::Disconnected);
        assert_eq!(OutputState::new(false, true, 0), OutputState::NoZones);
        assert_eq!(OutputState::new(false, true, 1), OutputState::Connected);
        assert_eq!(
            OutputState::Preview.status(true, 90, false),
            "Sample preview"
        );
        assert_eq!(
            OutputState::Connected.status(false, 90, false),
            "Lights off"
        );
        assert_eq!(
            OutputState::Connected.status(true, 0, false),
            "Brightness at 0%"
        );
        assert_eq!(
            OutputState::Connected.status(true, 50, true),
            "Automation active"
        );
    }

    #[test]
    fn long_profiles_leave_room_for_the_inspector() {
        for height in [600.0, 720.0, 900.0, 1440.0] {
            let grid = profile_grid_height(height, false, true);
            assert!((110.0..=175.0).contains(&grid));
            assert!(grid + 150.0 < height * 0.5);
        }
    }

    #[test]
    fn duplicate_zone_labels_keep_selection_and_menu_shows_channel_suffix() {
        let zones = [
            ("a", "Front fan: outer"),
            ("b", "Front fan: inner"),
            ("c", "Rear fan"),
        ];
        assert_eq!(pick_zone_pill_indices(&zones, Some("b"), 2), [1, 2]);
        let entry = ZoneChoice {
            index: 3,
            id: "z3",
            name: "Very long keyboard name with symbols áéî: Strip 22",
        };
        let label = entry.to_string();
        assert!(label.starts_with("4 · "));
        assert!(label.ends_with("Strip 22"));
    }

    #[test]
    fn compact_zone_pill_name_maps_hardware_zones_cleanly() {
        assert_eq!(compact_zone_pill_name("CPU cooler ring"), "CPU");
        assert_eq!(compact_zone_pill_name("Motherboard"), "Mobo");
        assert_eq!(compact_zone_pill_name("Bottom F420"), "Bottom");
        assert_eq!(
            compact_zone_pill_name("Top radiator (2×140mm)"),
            "Top radiator"
        );
        assert_eq!(compact_zone_pill_name("Front F420"), "Front");
        assert_eq!(compact_zone_pill_name("Rear F120 (case)"), "Rear");
        assert_eq!(compact_zone_pill_name("RTX 5080 Gaming OC"), "GPU");
        assert_eq!(compact_zone_pill_name("ARGB header 2"), "ARGB 2");
        assert_eq!(compact_zone_pill_name("ARGB header 3"), "ARGB 3");
    }

    #[test]
    fn zone_pill_selection_keeps_active_zone_even_past_cap() {
        let zones = [
            ("z0", "CPU cooler ring"),
            ("z1", "Motherboard"),
            ("z2", "Bottom F420"),
            ("z3", "Front F420"),
            ("z4", "Rear F120"),
            ("z5", "K2 HE"),
            ("z6", "RTX 5080 Gaming OC"),
        ];
        let picked = pick_zone_pill_indices(&zones, Some("z6"), 5);
        assert_eq!(picked.len(), 5);
        assert!(
            picked.contains(&6),
            "selected zone z6 must appear in {picked:?}"
        );
    }

    #[test]
    fn thermal_threshold_slider_values_clamp_to_fixed_ranges() {
        assert_eq!(thermal_threshold_slider_values(35, 75), (35, 75));
        assert_eq!(thermal_threshold_slider_values(10, 30), (20, 40));
        assert_eq!(thermal_threshold_slider_values(85, 110), (75, 100));
        assert_eq!(thermal_threshold_slider_values(50, 50), (50, 50));
        assert_eq!(thermal_threshold_slider_values(85, 90), (75, 90));
    }
}
