//! Full-viewport Widescreen Lighting Atelier (Uncluttered Interactive Rig Hero Stage with
//! clickable Zone Filter Pill Strip, calm 3-tab Browse Gallery for Effects / Harmonies / Studio
//! Looks, understated 2-column Quick Profiles pill grid, and airy Effect Inspector with 156px
//! ColorWheel + hairline-separated Colour Studio and Controls).
//!
//! Motion: gallery tiles rise into place in a diagonal wave on page entry; when the lighting
//! changes (profile, effect, colour, lights on) the selected tiles pop and glow, a soft band of
//! light sweeps across the rig, and the colour wheel's knob slides to the new colour.

use std::f32::consts::FRAC_PI_2;

use airglow_core::config::{DesignId, TempSource};
use airglow_core::effects::{BlendMode, EffectId, HARMONIES, LayerKind};
use airglow_core::journeys;
use iced::border::Radius;
use iced::gradient::Linear;
use iced::widget::{
    Space, button, checkbox, column, container, row, slider, text, text_input,
};
use iced::{
    Alignment, Background, Border, Color, Element, Gradient, Length, Padding, Radians, Shadow,
    Vector,
};

use crate::canvas_ambient::{AudioVisualizerCanvas, UiIcon, icon_canvas};
use crate::canvas_colorwheel::{ColorWheelMessage, color_wheel_view, color_wheel_view_eased};
use crate::canvas_stage::{CaseStageCanvas, StageFlare, StageMessage};
use crate::canvas_widgets::EffectThumbCanvas;
use crate::motion::MotionLevel;
use crate::theme::{self, DesignTokens};
use crate::views::{
    CURATED_SWATCHES, color_dot, pill_toggle, truncate_str,
};
use crate::views_palette::{FlarePulse, flare_pulse, mix, shift, watch_text_input};
use crate::{AirglowApp, Message};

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

/// A tile's button style with the flare applied when the tile is the selected one.
fn tile_style<'a, S>(
    base: S,
    active: bool,
    accent: Color,
    pulse: FlarePulse,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style + 'a
where
    S: Fn(&iced::Theme, button::Status) -> button::Style + 'a,
{
    move |theme, status| {
        let mut style = base(theme, status);
        if active {
            flare_frame(&mut style.border, &mut style.shadow, accent, pulse);
        }
        style
    }
}

/// A profile card frame (outside glass) with the flare applied when it is the active one.
fn profile_frame_style(
    t: DesignTokens,
    active: bool,
    accent: Color,
    pulse: FlarePulse,
) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |theme| {
        let mut style = theme::profile_card_frame(t, active)(theme);
        if active {
            flare_frame(&mut style.border, &mut style.shadow, accent, pulse);
        }
        style
    }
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

/// Frosted media tile (glass only): a faint haze at rest, a brighter top-lit sheet on hover
/// so the tile reads as lifted, and a crisp ring in the live accent when selected.
fn glass_tile_btn(
    t: DesignTokens,
    active: bool,
    radius: f32,
    ring: f32,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |_, status| {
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
}

/// Soft smoky recess on glass (secondary colour tray, status strip): darker than the card,
/// no hard rim, so it sinks into the frost instead of sitting on it as a patch.
fn glass_recess(alpha: f32) -> impl Fn(&iced::Theme) -> iced::widget::container::Style {
    move |_| iced::widget::container::Style {
        background: Some(Background::Color(theme::glass_shade(alpha))),
        border: theme::glass_edge(0.04, 12.0),
        ..Default::default()
    }
}

/// Swatch grid in fixed rows of `per_row` (glass inspector): even rows instead of a ragged wrap.
fn glass_swatch_grid<'a>(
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

/// Glass colour studio: the wheel beside its hex field and an even swatch grid (two rows of
/// six). Narrow inspectors shrink the wheel and fold the swatches into three rows of four,
/// so the block keeps the wheel's height instead of growing the panel.
fn glass_color_picker<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    params: &airglow_core::effects::SceneParams,
    inner_w: f32,
) -> Element<'a, Message> {
    let pick = |col: [u8; 3]| {
        let mut next = params.clone();
        next.color = col;
        if let Some(first) = next.colors.first_mut() {
            *first = col;
        }
        Message::UpdateSceneParams(next)
    };
    let wide = inner_w >= 156.0 + 20.0 + (6.0 * 24.0 + 5.0 * 8.0);
    let (wheel_d, sw, gap, per_row, col_gap) = if wide {
        (156.0, 24.0, 8.0, 6, 20.0)
    } else {
        let grid_w = 4.0 * 22.0 + 3.0 * 6.0;
        let wheel = (inner_w - 14.0 - grid_w).clamp(112.0, 140.0);
        (wheel, 22.0, 6.0, 4, 14.0)
    };

    let wheel = color_wheel_view_eased(
        params.color,
        t.p,
        t.accent_override,
        wheel_d,
        app.motion.level,
    )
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
            .width(Length::Fill),
    );
    // The wheel's puck already shows the colour; the dot only earns its room when wide.
    let hex_field: Element<'a, Message> = if wide {
        row![color_dot(params.color, 12.0), hex_input]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
    } else {
        hex_input
    };
    let swatches = glass_swatch_grid(t, &CURATED_SWATCHES, params.color, sw, gap, per_row, pick);

    let mut side = column![section_label(t, "Primary colour"), hex_field]
        .spacing(8)
        .width(Length::Fill);
    if wide {
        side = side
            .push(Space::new().height(4))
            .push(section_label(t, "Swatches"));
    } else {
        side = side.push(Space::new().height(2));
    }
    row![wheel, side.push(swatches)]
        .spacing(col_gap)
        .align_y(Alignment::Center)
        .into()
}

/// Glass secondary colour tray: label, swap and nine swatches on one line in a soft recess.
fn glass_secondary_tray<'a>(
    t: DesignTokens,
    params: &airglow_core::effects::SceneParams,
    inner_w: f32,
) -> Element<'a, Message> {
    let p = t.p;
    let pick = |col: [u8; 3]| {
        let mut next = params.clone();
        next.secondary = col;
        if next.colors.len() >= 2 {
            next.colors[1] = col;
        }
        Message::UpdateSceneParams(next)
    };
    // Nine swatches must fit one row inside the tray's 12px padding.
    let (sw, gap) = if inner_w - 24.0 >= 9.0 * 22.0 + 8.0 * 7.0 {
        (22.0, 7.0)
    } else {
        (20.0, 5.0)
    };
    let colors: Vec<[u8; 3]> = CURATED_SWATCHES.iter().take(9).copied().collect();
    container(
        column![
            row![
                color_dot(params.secondary, 10.0),
                text("Secondary colour")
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
                .style(theme::btn_secondary(t, false))
                .on_press(Message::SwapLightingColors),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            glass_swatch_grid(t, &colors, params.secondary, sw, gap, 9, pick),
        ]
        .spacing(12),
    )
    .padding(12)
    .width(Length::Fill)
    .style(glass_recess(0.16))
    .into()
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
            .style(theme::chip_style(t, Some(accent.unwrap_or(p.brass)))),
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
        let mut best = frame.colors[0];
        let mut best_sum = 0u32;
        let mut r_acc = 0u32;
        let mut g_acc = 0u32;
        let mut b_acc = 0u32;
        for &c in &frame.colors {
            let s = c[0] as u32 + c[1] as u32 + c[2] as u32;
            if s > best_sum {
                best_sum = s;
                best = c;
            }
            r_acc += c[0] as u32;
            g_acc += c[1] as u32;
            b_acc += c[2] as u32;
        }
        let n = frame.colors.len() as u32;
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
fn compact_zone_pill_name(raw: &str) -> String {
    let base = raw.split(':').next().unwrap_or(raw).trim();
    let lower = base.to_ascii_lowercase();
    if lower.contains("cpu") {
        return "CPU".to_string();
    }
    if lower.contains("motherboard") || lower == "mobo" {
        return "Mobo".to_string();
    }
    if lower.starts_with("bottom") {
        return "Bottom".to_string();
    }
    if lower.starts_with("front") {
        return "Front".to_string();
    }
    if lower.starts_with("rear") {
        return "Rear".to_string();
    }
    if lower.contains("rtx")
        || lower.contains("radeon")
        || lower.contains("geforce")
        || lower.contains("gpu")
    {
        return "GPU".to_string();
    }
    if let Some(rest) = lower.strip_prefix("argb header ") {
        let suffix = rest.trim();
        if !suffix.is_empty() {
            return format!("ARGB {}", suffix.to_uppercase());
        }
        return "ARGB".to_string();
    }
    if lower.contains("ram") || lower.contains("dimm") || lower.contains("memory") {
        return "RAM".to_string();
    }
    let cleaned = base
        .replace(" Gaming OC", "")
        .replace(" RGB Core", "")
        .replace(" RGB", "")
        .replace("header ", "");
    truncate_str(cleaned.trim(), 14)
}

/// Multi-stop gradient swatch pills (`height: 36px` tactile buttons) for 1-click Colour Harmonies.
fn harmony_palette_grid<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    _font: iced::Font,
    per_row: usize,
) -> Element<'a, Message> {
    let p = t.p;
    let mut grid = column![].spacing(5);
    for (row_idx, chunk) in HARMONIES.chunks(per_row).enumerate() {
        let mut r = row![].spacing(6);
        for (col_idx, h) in chunk.iter().enumerate() {
            let idx = row_idx * per_row + col_idx;
            let grad_strip = iced::widget::canvas(
                EffectThumbCanvas {
                    effect: EffectId::Gradient,
                    color: h.colors[0],
                    secondary: h.colors[2],
                    palette: p,
                    accent_override: t.accent_override,
                    anim_t: app.anim_t,
                    selected: false,
                    animated: false,
                }
                .with_custom_colors(h.colors[0], h.colors[2]),
            )
            .width(Length::Fixed(30.0))
            .height(Length::Fixed(16.0));

            let swatch_badge = container(grad_strip).clip(true);

            r = r.push(
                button(
                    row![
                        swatch_badge,
                        color_dot(h.colors[1], 7.0),
                        text(truncate_str(h.name, 16))
                            .size(11.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink)),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([5, 9])
                .height(Length::Fixed(34.0))
                .width(Length::Fill)
                .style(theme::card_button(t, false))
                .on_press(Message::ApplyHarmony(idx)),
            );
        }
        for _ in chunk.len()..per_row {
            r = r.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(r);
    }
    grid.into()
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
    for (row_idx, chunk) in HARMONIES.chunks(2).enumerate() {
        let mut r = row![].spacing(gap);
        for (col_idx, h) in chunk.iter().enumerate() {
            let idx = row_idx * 2 + col_idx;
            let active = active_params.color == h.colors[0]
                && active_params.secondary == h.colors[1];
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

            let grad_bar = container(Space::new().width(Length::Fill).height(Length::Fixed(bar_h)))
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
                        .style(tile_style(
                            glass_tile_btn(t, active, GLASS_TILE_R, GLASS_TILE_RING),
                            active,
                            accent,
                            pulse,
                        ))
                        .on_press(Message::ApplyHarmony(idx)),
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
                info_row = info_row.push(icon_canvas(
                    UiIcon::Check,
                    theme::rgb(p.brass_hi),
                    12.0,
                ));
            }

            r = r.push(tile_motion(
                app,
                button(column![grad_bar, info_row].spacing(6))
                    .padding([8, 12])
                    .height(Length::Fixed(56.0))
                    .width(Length::Fill)
                    .style(tile_style(theme::card_button(t, active), active, accent, pulse))
                    .on_press(Message::ApplyHarmony(idx)),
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
    // Three tiles share the gallery width with two 12px gaps.
    let looks_tile_w = (gallery_inner_w - 24.0) / 3.0;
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

    let gap = if t.glass { 12 } else { 10 };
    let pulse = lighting_pulse(app);
    let accent = theme::rgb(p.brass_hi);
    let mut grid = column![].spacing(gap);
    for (row_idx, chunk) in looks.chunks(3).enumerate() {
        let mut r = row![].spacing(gap);
        for (col_idx, saved) in chunk.iter().enumerate() {
            let active = active_effect == EffectId::Studio
                && scene.active_studio_effect.as_deref() == Some(saved.id.as_str())
                && app.selected_zone.is_none();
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
                        .style(tile_style(
                            glass_tile_btn(t, active, GLASS_TILE_R, GLASS_TILE_RING),
                            active,
                            accent,
                            pulse,
                        ))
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
                        container(thumb).width(Length::Fill).clip(true).style(move |_| {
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
                            .style(theme::chip_style(t, None)),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                    ]
                    .spacing(6),
                )
                .padding([8, 9])
                .width(Length::Fill)
                .style(tile_style(theme::card_button(t, active), active, accent, pulse))
                .on_press(Message::ApplyStudioEffect(saved.id.clone())),
                row_idx + col_idx,
                if active { pulse.pop } else { 0.0 },
            ));
        }
        for _ in chunk.len()..3 {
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
        .style(glass_tile_btn(t, false, GLASS_TILE_R, GLASS_TILE_RING))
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
            .style(theme::chip_style(t, Some(t.data_secondary))),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([11, 14])
    .width(Length::Fill)
    .style(theme::card_button(t, false))
    .on_press(Message::SelectTab(crate::Tab::Studio));

    grid.push(workbench_card).into()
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

    let window_h = app.window_size.height.max(760.0);
    let stage_h = (window_h * 0.27).clamp(225.0, 295.0);
    let (active_effect, active_params) = app.active_lighting_target();

    // Rough inner widths of the gallery and inspector cards (the row splits 7:4 after the
    // sidebar, page padding and column gap; each card loses its padding and scroll gutter),
    // so glass layouts can size labels and the colour studio without wrapping.
    let side_w = if crate::shell::rail_mode(app) {
        crate::shell::RAIL_W
    } else {
        crate::shell::SIDEBAR_W
    };
    let content_w = (app.window_size.width - side_w - 52.0 - 16.0).max(320.0);
    let gallery_inner_w = content_w * 7.0 / 11.0 - 32.0 - 10.0;
    let inspector_inner_w = content_w * 4.0 / 11.0 - 32.0 - 10.0;
    // Profiles card has no scroll gutter; two tiles share its width with an 8px gap.
    let profile_tile_w = (inspector_inner_w + 10.0 - 8.0) / 2.0;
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
        color: active_params.color,
        secondary: active_params.secondary,
        sweep: app.motion.level == MotionLevel::Full,
    };
    let stage = iced::widget::canvas(CaseStageCanvas {
        frames: app.stage_frames(),
        zone_overrides: &scene.zone_overrides,
        palette: p,
        accent_override: t.accent_override,
        rig_style: appr.rig_style,
        airflow_lines: appr.airflow_lines,
        spinning_fans: appr.spinning_fans,
        ambient_bloom: appr.ambient_bloom,
        lights_on: eff.on,
        show_labels: app.arrange_mode,
        arrange_mode: app.arrange_mode,
        selected_zone: app.selected_zone.as_deref(),
        active_effect: eff.effect,
        temp_unit: unit,
        anim_t: app.anim_t,
        fan_duty: app.snapshot.fan_duty,
        cpu_temp: app.snapshot.sensors.cpu_temp,
        gpu_temp: app.snapshot.sensors.gpu_temp,
        ambient_rgb: app.snapshot.average_rgb,
        eyebrow: None,
        animate_lighting: true,
    }
    .with_flare(stage_flare))
    .width(Length::Fill)
    .height(Length::Fixed(stage_h));
    let stage_el = Element::from(stage).map(Message::Stage);

    let active_zones = app.snapshot.frames.iter().filter(|f| f.enabled).count();
    let total_leds: usize = app
        .snapshot
        .frames
        .iter()
        .filter(|f| f.enabled)
        .map(|f| f.colors.len())
        .sum();

    let arrange_icon_col = if app.arrange_mode {
        theme::rgb(t.primary_ink)
    } else if t.glass {
        theme::rgb(p.ink_2)
    } else {
        theme::rgb(p.brass_hi)
    };
    let arrange_btn = button(
        row![
            icon_canvas(UiIcon::Customize, arrange_icon_col, 14.0),
            text(if app.arrange_mode {
                "Done arranging"
            } else {
                "Arrange"
            })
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
    .style(move |th, st| {
        if app.arrange_mode {
            theme::btn_primary(t)(th, st)
        } else {
            theme::btn_secondary(t, false)(th, st)
        }
    })
    .on_press(Message::ToggleArrange);

    let stage_stats = format!(
        "{active_zones} zones · {total_leds} LEDs · {:.0} FPS",
        app.snapshot.fps.max(1.0)
    );
    let mut stage_header = if t.glass {
        // Title and a quiet caption on one baseline; no badge competing with the rig.
        row![
            icon_canvas(UiIcon::Lighting, theme::rgb(p.ink_2), 17.0),
            text("Stage")
                .size(17)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            // 2px drop seats the 12px caption on the 17px title's baseline.
            container(
                text(stage_stats)
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            )
            .padding(Padding {
                top: 2.0,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            }),
            Space::new().width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
    } else {
        row![
            icon_canvas(UiIcon::Lighting, theme::rgb(p.brass_hi), 18.0),
            text("Stage")
                .size(18)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            container(text(stage_stats).size(10.5).font(mono).color(theme::rgb(t.data_primary)))
                .padding([3, 9])
                .style(theme::chip_style(t, Some(t.data_primary))),
            Space::new().width(Length::Fill),
        ]
        .spacing(9)
        .align_y(Alignment::Center)
    };

    if let Some(zone_cfg) = app.selected_zone_cfg() {
        let is_flashing = app.snapshot.identify_zone.as_deref() == Some(zone_cfg.id.as_str());
        let has_override = scene.zone_overrides.contains_key(&zone_cfg.id);
        stage_header = stage_header.push(
            button(
                row![
                    icon_canvas(
                        UiIcon::Sparkle,
                        theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi }),
                        13.0
                    ),
                    text(if is_flashing { "Blinking…" } else { "Identify" })
                        .size(if t.glass { 12.0 } else { 11.5 })
                        .font(font),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding(if t.glass { [7, 12] } else { [5, 11] })
            .style(theme::btn_secondary(t, is_flashing))
            .on_press(Message::IdentifyZone(zone_cfg.id.clone())),
        );
        if has_override {
            stage_header = stage_header.push(
                button(
                    text("Clear override")
                        .size(if t.glass { 12.0 } else { 11.5 })
                        .font(font),
                )
                .padding(if t.glass { [7, 12] } else { [5, 11] })
                    .style(theme::btn_danger(t))
                    .on_press(Message::ClearZoneOverride(zone_cfg.id.clone())),
            );
        }
    } else if !scene.zone_overrides.is_empty() {
        stage_header = stage_header.push(
            button(
                row![
                    icon_canvas(UiIcon::Reset, theme::rgb(p.ink_2), 12.5),
                    text(format!("Clear {} override(s)", scene.zone_overrides.len()))
                        .size(if t.glass { 12.0 } else { 11.5 })
                        .font(font),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding(if t.glass { [7, 12] } else { [5, 11] })
            .style(theme::btn_secondary(t, false))
            .on_press(Message::ClearAllZoneOverrides),
        );
    }
    stage_header = stage_header.push(arrange_btn);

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
        .style(theme::segmented_pill_style(t, whole_rig_active))
        .on_press(Message::SelectWholeRig),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    let max_zone_pills = if app.window_size.width >= 1420.0 {
        9usize
    } else if app.window_size.width >= 1200.0 {
        7
    } else {
        5
    };
    let mut shown_labels: Vec<String> = Vec::with_capacity(max_zone_pills);
    for z in app.snapshot.config.zones.iter().filter(|z| z.enabled) {
        if shown_labels.len() >= max_zone_pills {
            break;
        }
        let short_lbl = compact_zone_pill_name(&z.name);
        let is_selected = app.selected_zone.as_deref() == Some(z.id.as_str());
        // Deduplicate multi-strip device sub-zones (unless this exact sub-zone is currently selected)
        if !is_selected && shown_labels.iter().any(|prev| prev == &short_lbl) {
            continue;
        }
        shown_labels.push(short_lbl.clone());

        let dot_rgb = live_zone_dot_rgb(app, &z.id, active_params.color);
        let has_ov = scene.zone_overrides.contains_key(&z.id);
        let zid = z.id.clone();
        let pill_text = if has_ov {
            format!("{short_lbl} •")
        } else {
            short_lbl
        };

        zone_strip = zone_strip.push(
            button(
                row![
                    color_dot(dot_rgb, 8.0),
                    text(pill_text).size(pill_size).font(pill_font(is_selected)),
                ]
                .spacing(if t.glass { 6 } else { 5 })
                .align_y(Alignment::Center),
            )
            .padding(if t.glass { [6, 11] } else { [5, 10] })
            .style(theme::segmented_pill_style(t, is_selected))
            .on_press(Message::Stage(StageMessage::SelectZone(Some(zid)))),
        );
    }

    let zone_filter_bar = container(zone_strip)
        .padding(3)
        .width(Length::Fill)
        .style(theme::segmented_track_style(t));

    let rig_hero_card = theme::shadow_wrap(
        container(
            column![
                stage_header,
                zone_filter_bar,
                container(stage_el)
                    .width(Length::Fill)
                    .clip(true)
                    .style(theme::bento_stage_well_style(t)),
            ]
            .spacing(if t.glass { 12 } else { 8 }),
        )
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
            .style(theme::segmented_pill_style(t, on))
            .on_press(Message::SetLightingGalleryTab(idx)),
        );
    }
    let gallery_switcher = container(gallery_tabs)
        .padding(3)
        .style(theme::segmented_track_style(t));

    let gallery_right: Element<'_, Message> = match gallery_tab {
        // Glass: a quiet caption, not another badge.
        0 | 1 if t.glass => text(if gallery_tab == 0 {
            "350 ms crossfade"
        } else {
            "10 curated blends"
        })
        .size(12)
        .font(font)
        .color(theme::rgb(p.ink_3))
        .into(),
        _ if t.glass => button(
            row![
                text("Open Studio").size(12.5).font(ui_medium(t.design)),
                icon_canvas(UiIcon::ArrowUpRight, theme::rgb(p.ink_2), 12.0),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([6, 12])
        .style(theme::btn_ghost(t, false))
        .on_press(Message::SelectTab(crate::Tab::Studio))
        .into(),
        0 => container(
            text("350ms crossfade")
                .size(10.5)
                .font(mono)
                .color(theme::rgb(p.ink_3)),
        )
        .padding([3, 10])
        .style(theme::chip_style(t, None))
        .into(),
        1 => container(
            text("10 curated blends")
                .size(10.5)
                .font(mono)
                .color(theme::rgb(p.ink_3)),
        )
        .padding([3, 10])
        .style(theme::chip_style(t, None))
        .into(),
        _ => button(
            text("Open Studio →")
                .size(11.5)
                .font(theme::ui_semibold(t.design)),
        )
        .padding([5, 12])
        .style(theme::btn_ghost(t, false))
        .on_press(Message::SelectTab(crate::Tab::Studio))
        .into(),
    };

    let gallery_header = row![
        gallery_switcher,
        Space::new().width(Length::Fill),
        gallery_right,
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let gallery_body: Element<'_, Message> = match gallery_tab {
        0 => {
            let effect_thumb_h = if t.glass {
                // Taller, media-style thumbnails: the gallery has the room for them.
                ((window_h - 860.0) * 0.06 + 54.0).clamp(50.0, 64.0)
            } else {
                ((window_h - 860.0) * 0.04 + 40.0).clamp(38.0, 48.0)
            };
            let gap = if t.glass { 12 } else { 8 };
            // Narrow tiles take a hair smaller label so two-word names stay on one line.
            let tile_label = if (gallery_inner_w - 36.0) / 4.0 < 140.0 {
                12.0
            } else {
                12.5
            };
            let mut effects_grid = column![].spacing(gap);
            for (row_idx, chunk) in EffectId::ALL.chunks(4).enumerate() {
                let mut r = row![].spacing(gap);
                for (col_idx, &e) in chunk.iter().enumerate() {
                    let active = active_effect == e
                        && (e != EffectId::Studio || scene.active_studio_effect.is_none());
                    let thumb = iced::widget::canvas(EffectThumbCanvas {
                        effect: e,
                        color: active_params.color,
                        secondary: active_params.secondary,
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
                        r = r.push(tile_motion(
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
                            .style(tile_style(
                                glass_tile_btn(t, active, GLASS_TILE_R, GLASS_TILE_RING),
                                active,
                                accent,
                                pulse,
                            ))
                            .on_press(Message::SelectEffect(e)),
                            wave,
                            pop,
                        ));
                        continue;
                    }

                    r = r.push(tile_motion(
                        app,
                        button(
                            column![
                                container(thumb).width(Length::Fill).clip(true).style(move |_| {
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
                        .style(tile_style(theme::card_button(t, active), active, accent, pulse))
                        .on_press(Message::SelectEffect(e)),
                        wave,
                        pop,
                    ));
                }
                effects_grid = effects_grid.push(r);
            }
            effects_grid.into()
        }
        1 => lighting_harmony_grid(app, active_params, t),
        _ => lighting_studio_looks_grid(app, t, font, gallery_inner_w),
    };

    let effects_gallery_card = theme::shadow_wrap(
        container(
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
        .style(theme::rich_instrument_card_style(
            t,
            if t.glass { None } else { Some(t.pink_rose) },
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill)
    .height(Length::Fill);

    let left_col = column![rig_hero_card, effects_gallery_card]
        .spacing(t.sp(if t.glass { 16 } else { 12 }))
        .width(Length::FillPortion(7))
        .height(Length::Fill);

    // -----------------------------------------------------------------------
    // 2. RIGHT INSPECTOR DOCK (`FillPortion(4)`)
    // -----------------------------------------------------------------------
    // Understated 2-column compact Quick Profiles pill grid (symmetrical outer frames)
    let mut presets_grid = column![].spacing(8);
    for chunk in app.snapshot.config.presets.chunks(2) {
        let mut r = row![].spacing(8);
        for preset in chunk {
            let active = app.snapshot.config.active_preset.as_deref() == Some(&preset.id);
            let can_delete = app.snapshot.config.presets.len() > 1
                && !matches!(
                    preset.id.as_str(),
                    "silent" | "balanced" | "gaming" | "night" | "heatmap"
                );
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
                    .style(theme::btn_ghost(t, false))
                    .on_press(Message::DeletePreset(preset.id.clone()))
            };
            // Narrow glass tiles: the delete cross moves onto the effect line so the profile
            // name keeps the full width (a nested button takes the click before the tile).
            let delete_inline = t.glass && can_delete && profile_tile_w < 170.0;
            let name_text = text(truncate_str(&preset.name, 14))
                .size(12.5)
                .font(name_font)
                .color(theme::rgb(name_col));
            let sub_text = text(truncate_str(preset.effect.label(), 16))
                .size(sub_size)
                .font(font)
                .color(theme::rgb(p.ink_3));
            let text_col = if delete_inline {
                column![
                    name_text,
                    row![sub_text, Space::new().width(Length::Fill), delete_btn([0, 3])]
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
                pill_row = pill_row.push(icon_canvas(
                    UiIcon::Check,
                    theme::rgb(p.brass_hi),
                    12.0,
                ));
            }

            // The profile that just became active pops and glows with the lighting change.
            let pop = if active { pulse.pop } else { 0.0 };
            if t.glass {
                // The whole tile is the button, so it lifts on hover like the gallery tiles.
                if can_delete && !delete_inline {
                    pill_row = pill_row.push(delete_btn([3, 5]));
                }
                r = r.push(shift(
                    button(pill_row)
                        .padding([9, 12])
                        .width(Length::Fill)
                        .style(tile_style(
                            glass_tile_btn(t, active, 12.0, 1.5),
                            active,
                            accent,
                            pulse,
                        ))
                        .on_press(Message::ApplyPreset(preset.id.clone())),
                    Vector::ZERO,
                    1.0 + 0.03 * pop,
                ));
                continue;
            }

            let select_btn = button(pill_row)
                .padding(0)
                .width(Length::Fill)
                .style(theme::btn_frameless(t))
                .on_press(Message::ApplyPreset(preset.id.clone()));

            let card_body: Element<'_, Message> = if can_delete {
                row![
                    select_btn,
                    button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_3), 10.5))
                        .padding([3, 5])
                        .style(theme::btn_ghost(t, false))
                        .on_press(Message::DeletePreset(preset.id.clone())),
                ]
                .spacing(4)
                .align_y(Alignment::Center)
                .into()
            } else {
                select_btn.into()
            };

            r = r.push(shift(
                container(card_body)
                    .padding([7, 10])
                    .width(Length::Fill)
                    .style(profile_frame_style(t, active, accent, pulse)),
                Vector::ZERO,
                1.0 + 0.03 * pop,
            ));
        }
        if chunk.len() == 1 {
            let is_custom = app.snapshot.config.active_preset.is_none();
            let (custom_font, custom_col) = if t.glass {
                (
                    if is_custom {
                        theme::ui_semibold(t.design)
                    } else {
                        ui_medium(t.design)
                    },
                    if is_custom { p.ink } else { p.ink_2 },
                )
            } else {
                (
                    theme::ui_semibold(t.design),
                    if is_custom { p.brass_hi } else { p.ink_2 },
                )
            };
            let studio_btn = button(
                row![
                    color_dot(app.snapshot.average_rgb, 10.0),
                    column![
                        text(if is_custom {
                            "Custom live"
                        } else {
                            "Open Studio"
                        })
                        .size(12.5)
                        .font(custom_font)
                        .color(theme::rgb(custom_col)),
                        text(format!("{}% · Studio", scene.brightness))
                            .size(if t.glass { 11.0 } else { 10.5 })
                            .font(font)
                            .color(theme::rgb(p.ink_3)),
                    ]
                    .spacing(if t.glass { 2 } else { 1 })
                    .width(Length::Fill),
                ]
                .spacing(if t.glass { 10 } else { 8 })
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .on_press(Message::SelectTab(crate::Tab::Studio));

            let custom_tile: Element<'_, Message> = if t.glass {
                Element::from(studio_btn.padding([9, 12]).style(tile_style(
                    glass_tile_btn(t, is_custom, 12.0, 1.5),
                    is_custom,
                    accent,
                    pulse,
                )))
            } else {
                container(studio_btn.padding(0).style(theme::btn_frameless(t)))
                    .padding([7, 10])
                    .width(Length::Fill)
                    .style(profile_frame_style(t, is_custom, accent, pulse))
                    .into()
            };
            r = r.push(shift(
                custom_tile,
                Vector::ZERO,
                1.0 + 0.03 * if is_custom { pulse.pop } else { 0.0 },
            ));
        }
        presets_grid = presets_grid.push(r);
    }

    let active_preset_name = app
        .snapshot
        .config
        .active_preset
        .as_deref()
        .and_then(|id| app.snapshot.config.presets.iter().find(|pr| pr.id == id))
        .map(|pr| pr.name.as_str())
        .unwrap_or("Custom");

    let profiles_title = if t.glass {
        // The active tile's ring already says which profile is live: caption, not badge.
        row![
            icon_canvas(UiIcon::Sparkle, theme::rgb(p.ink_2), 15.0),
            text("Profiles")
                .size(15)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            Space::new().width(Length::Fill),
            text(truncate_str(active_preset_name, 18))
                .size(12)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
    } else {
        row![
            icon_canvas(UiIcon::Sparkle, theme::rgb(p.brass_hi), 15.0),
            text("Profiles")
                .size(15)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            Space::new().width(Length::Fill),
            container(
                text(truncate_str(active_preset_name, 16))
                    .size(10.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.brass_hi)),
            )
            .padding([2, 9])
            .style(theme::chip_style(t, Some(p.brass))),
        ]
        .spacing(7)
        .align_y(Alignment::Center)
    };

    // Glass: Save stays a quiet glass button until there is a name to save.
    let save_ready = !t.glass || !app.preset_name_draft.trim().is_empty();
    let save_btn = button(
        row![
            icon_canvas(
                UiIcon::Plus,
                theme::rgb(if save_ready { t.primary_ink } else { p.ink_2 }),
                12.5
            ),
            text("Save")
                .size(if t.glass { 12.5 } else { 12.0 })
                .font(if t.glass {
                    ui_medium(t.design)
                } else {
                    theme::ui_semibold(t.design)
                }),
        ]
        .spacing(5)
        .align_y(Alignment::Center),
    )
    .padding(if t.glass { [8, 14] } else { [7, 14] })
    .style(move |th, st| {
        if save_ready {
            theme::btn_primary(t)(th, st)
        } else {
            theme::btn_secondary(t, false)(th, st)
        }
    })
    .on_press(Message::SaveCurrentPreset);

    let profiles_card = theme::shadow_wrap(
        container(
            column![
                profiles_title,
                presets_grid,
                row![
                    watch_text_input(
                        text_input("New profile name…", &app.preset_name_draft)
                            .size(12.5)
                            .padding(if t.glass { 8 } else { 5 })
                            .style(theme::text_input_style(t))
                            .on_input(Message::PresetNameDraftChanged)
                            .on_submit(Message::SaveCurrentPreset)
                            .width(Length::Fill),
                    ),
                    save_btn,
                ]
                .spacing(if t.glass { 8 } else { 7 })
                .align_y(Alignment::Center),
            ]
            .spacing(if t.glass { 12 } else { 10 }),
        )
        .padding(t.pad(if t.glass { 16 } else { 14 }))
        .width(Length::Fill)
        .style(theme::rich_instrument_card_style(
            t,
            if t.glass { None } else { Some(p.brass) },
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill);

    // Airy Unified Effect Inspector Card: 156px ColorWheel + #HEX + 2×6 curated swatches + Swap + pill sliders
    // Swatches wrap onto as many rows as the inspector width allows (narrow windows).
    let mut swatch_row = row![].spacing(7);
    {
        for &col in CURATED_SWATCHES.iter() {
            let selected = active_params.color == col;
            let mut next = active_params.clone();
            next.color = col;
            if let Some(first) = next.colors.first_mut() {
                *first = col;
            }
            swatch_row = swatch_row.push(
                button(Space::new().width(23).height(23))
                    .padding(0)
                    .width(Length::Fixed(23.0))
                    .height(Length::Fixed(23.0))
                    .style(theme::swatch_btn(col, selected, t))
                    .on_press(Message::UpdateSceneParams(next)),
            );
        }
    }
    let swatches_col = swatch_row.wrap().vertical_spacing(7);

    let color_wheel_el = color_wheel_view_eased(
        active_params.color,
        p,
        t.accent_override,
        156.0,
        app.motion.level,
    )
    .map(|msg| match msg {
        ColorWheelMessage::PickRgb(rgb) => Message::LightingColorPicked(rgb),
    });

    let color_picker_block: Element<'_, Message> = if t.glass {
        glass_color_picker(app, t, active_params, inspector_inner_w)
    } else {
        row![
            color_wheel_el,
            column![
                text("Primary colour")
                    .size(10.5)
                    .font(theme::ui_semibold(t.design))
                    .color(theme::rgb(p.ink_3)),
                row![
                    color_dot(active_params.color, 13.0),
                    watch_text_input(
                        text_input("#F48FB1", &app.lighting_hex_draft)
                            .size(12.5)
                            .font(mono)
                            .style(theme::text_input_style(t))
                            .on_input(Message::LightingHexDraftChanged)
                            .width(Length::Fill),
                    ),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                text("Swatches")
                    .size(11)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
                swatches_col,
            ]
            .spacing(8)
            .width(Length::Fill),
        ]
        .spacing(14)
        .align_y(Alignment::Center)
        .into()
    };

    let is_multi_color = matches!(
        active_effect,
        EffectId::Gradient
            | EffectId::Comet
            | EffectId::Aurora
            | EffectId::FireflySwarm
            | EffectId::MeteorShower
            | EffectId::Heatmap
            | EffectId::Temperature
    );

    let secondary_row: Option<Element<'_, Message>> = if is_multi_color && t.glass {
        Some(glass_secondary_tray(t, active_params, inspector_inner_w))
    } else if is_multi_color {
        let mut sec_swatches = row![].spacing(7);
        for &col in CURATED_SWATCHES.iter().take(9) {
            let selected = active_params.secondary == col;
            let mut next = active_params.clone();
            next.secondary = col;
            if next.colors.len() >= 2 {
                next.colors[1] = col;
            }
            sec_swatches = sec_swatches.push(
                button(Space::new().width(21).height(21))
                    .padding(0)
                    .width(Length::Fixed(21.0))
                    .height(Length::Fixed(21.0))
                    .style(theme::swatch_btn(col, selected, t))
                    .on_press(Message::UpdateSceneParams(next)),
            );
        }
        Some(
            container(
                column![
                    row![
                        color_dot(active_params.secondary, 10.0),
                        text("Secondary colour")
                            .size(12)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink_2)),
                        Space::new().width(Length::Fill),
                        button(
                            row![
                                icon_canvas(UiIcon::Swap, theme::rgb(p.brass_hi), 13.0),
                                text("Swap")
                                    .size(11.5)
                                    .font(theme::ui_semibold(t.design)),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 11])
                        .style(theme::btn_secondary(t, false))
                        .on_press(Message::SwapLightingColors),
                    ]
                    .spacing(7)
                    .align_y(Alignment::Center),
                    sec_swatches.wrap().vertical_spacing(7),
                ]
                .spacing(7),
            )
            .padding([9, 11])
            .width(Length::Fill)
            .style(theme::well_style(t))
            .into(),
        )
    } else {
        None
    };

    let color_studio_block: Element<'_, Message> = if let Some(sec) = secondary_row {
        column![color_picker_block, sec]
            .spacing(if t.glass { 16 } else { 10 })
            .into()
    } else {
        color_picker_block
    };

    let target_badge = if let Some(zone_cfg) = app.selected_zone_cfg() {
        if scene.zone_overrides.contains_key(&zone_cfg.id) {
            format!("Override · {}", truncate_str(&zone_cfg.name, 15))
        } else {
            format!("Zone · {}", truncate_str(&zone_cfg.name, 16))
        }
    } else {
        "Whole rig".to_string()
    };

    let inspector_header = if t.glass {
        // Scope as a quiet eyebrow above the title; the switch is the card's one accent.
        let scope_col = match app.selected_zone_cfg() {
            Some(z) if scene.zone_overrides.contains_key(&z.id) => p.brass_hi,
            Some(_) => p.ink_2,
            None => p.ink_3,
        };
        column![
            row![
                column![
                    text(target_badge)
                        .size(11.5)
                        .font(ui_medium(t.design))
                        .color(theme::rgb(scope_col)),
                    text(active_effect.label())
                        .size(21)
                        .font(theme::display_semibold(t.design))
                        .color(theme::rgb(p.ink)),
                ]
                .spacing(2)
                .width(Length::Fill),
                pill_toggle(t, eff.on, Message::TogglePower),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
            text(active_effect.description())
                .size(12.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(8)
    } else {
        column![
        row![
            icon_canvas(UiIcon::Sliders, theme::rgb(t.data_primary), 16.0),
            // The title takes what is left after the scope chip and the switch, so a long
            // effect name wraps instead of pushing the switch out of a narrow panel.
            text(active_effect.label())
                .size(20)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink))
                .width(Length::Fill),
            container(
                text(target_badge)
                    .size(11)
                    .font(theme::ui_semibold(t.design)),
            )
            .padding([4, 10])
            .style(theme::chip_style(
                t,
                if app.selected_zone.is_some() {
                    Some(p.brass_hi)
                } else {
                    Some(t.data_primary)
                },
            )),
            pill_toggle(t, eff.on, Message::TogglePower),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
        text(active_effect.description())
            .size(12)
            .font(font)
            .color(theme::rgb(p.ink_3)),
        ]
        .spacing(6)
    };

    let mut inspector_col = column![inspector_header, hairline_divider(t)]
        .spacing(if t.glass { 16 } else { 12 });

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
            let p_mirror = active_params.clone();
            let p_sat = active_params.clone();
            controls_col = controls_col
                .push(
                    checkbox(active_params.mirror)
                        .label("Mirror screen left-to-right")
                        .style(theme::checkbox_style(t))
                        .on_toggle(move |v| {
                            let mut n = p_mirror.clone();
                            n.mirror = v;
                            Message::UpdateSceneParams(n)
                        }),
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
                    move |v| {
                        let mut n = p_sat.clone();
                        n.saturation = v as u8;
                        Message::UpdateSceneParams(n)
                    },
                ));
        }
        EffectId::Spectrum => {
            let p_sens = active_params.clone();
            let p_hue = active_params.clone();
            let p_ang = active_params.clone();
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
                    move |v| {
                        let mut n = p_sens.clone();
                        n.sensitivity = v as u8;
                        Message::UpdateSceneParams(n)
                    },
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
                    move |v| {
                        let mut n = p_hue.clone();
                        n.hue_shift = v;
                        Message::UpdateSceneParams(n)
                    },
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
                    move |v| {
                        let mut n = p_ang.clone();
                        n.angle = v;
                        Message::UpdateSceneParams(n)
                    },
                ));
        }
        EffectId::Pulse => {
            let p_sens = active_params.clone();
            let p_floor = active_params.clone();
            inspector_col = inspector_col
                .push(color_studio_block)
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
                    move |v| {
                        let mut n = p_sens.clone();
                        n.sensitivity = v as u8;
                        Message::UpdateSceneParams(n)
                    },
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
                    move |v| {
                        let mut n = p_floor.clone();
                        n.floor = v as u8;
                        Message::UpdateSceneParams(n)
                    },
                ));
        }
        EffectId::Temperature | EffectId::Heatmap => {
            let p_cool = active_params.clone();
            let p_hot = active_params.clone();
            let mut src_btns = row![].spacing(3);
            for src in TempSource::ALL {
                let mut n = active_params.clone();
                n.temp_source = src;
                let short = match src {
                    TempSource::Max => "Hotter",
                    TempSource::Cpu => "CPU",
                    TempSource::Gpu => "GPU",
                    TempSource::Liquid => "Coolant",
                };
                let on = active_params.temp_source == src;
                src_btns = src_btns.push(
                    button(
                        container(
                            text(short)
                                .size(if t.glass { 12.0 } else { 11.5 })
                                .font(if t.glass && on { ui_medium(t.design) } else { font }),
                        )
                        .center_x(Length::Fill),
                    )
                    .padding(if t.glass { [6, 8] } else { [5, 8] })
                        .width(Length::Fill)
                        .style(theme::segmented_pill_style(
                            t,
                            active_params.temp_source == src,
                        ))
                        .on_press(Message::UpdateSceneParams(n)),
                );
            }
            inspector_col = inspector_col
                .push(color_studio_block)
                .push(hairline_divider(t));
            controls_col = controls_col
                .push(
                    container(src_btns)
                        .padding(3)
                        .width(Length::Fill)
                        .style(theme::segmented_track_style(t)),
                )
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Cool threshold",
                    unit.format_temp(active_params.cool_temp as f32),
                    20,
                    75,
                    active_params.cool_temp as u16,
                    Some(t.data_primary),
                    move |v| {
                        let mut n = p_cool.clone();
                        n.cool_temp = v as u8;
                        Message::UpdateSceneParams(n)
                    },
                ))
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Hot threshold",
                    unit.format_temp(active_params.hot_temp as f32),
                    40,
                    100,
                    active_params.hot_temp as u16,
                    Some(p.hot),
                    move |v| {
                        let mut n = p_hot.clone();
                        n.hot_temp = v as u8;
                        Message::UpdateSceneParams(n)
                    },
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
                        .style(theme::segmented_pill_style(t, is_cur))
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
                let progress_track = container(prog_row)
                    .width(Length::Fill)
                    .style(move |_| iced::widget::container::Style {
                        background: Some(Background::Color(bar_track_bg)),
                        border: Border {
                            radius: Radius::from(2.0),
                            ..Default::default()
                        },
                        ..Default::default()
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
                        .style(theme::btn_ghost(t, false))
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

                inspector_col = inspector_col
                    .push(journey_card)
                    .push(hairline_divider(t));

                let eff_dur = journeys::effective_duration_s(meta.duration_s, active_params.speed);
                let p_spd = active_params.clone();
                let p_ang = active_params.clone();
                let p_hue = active_params.clone();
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
                        move |v| {
                            let mut n = p_spd.clone();
                            n.speed = v as u8;
                            Message::UpdateSceneParams(n)
                        },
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
                        move |v| {
                            let mut n = p_ang.clone();
                            n.angle = v;
                            Message::UpdateSceneParams(n)
                        },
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
                        move |v| {
                            let mut n = p_hue.clone();
                            n.hue_shift = v;
                            Message::UpdateSceneParams(n)
                        },
                    ));
            }
        }
        _ => {
            let p_spd = active_params.clone();
            let p_ang = active_params.clone();
            inspector_col = inspector_col
                .push(color_studio_block)
                .push(hairline_divider(t));
            controls_col = controls_col
                .push(inspector_pill_slider(
                    t,
                    font,
                    "Speed",
                    format!("{}%", active_params.speed),
                    0,
                    100,
                    active_params.speed as u16,
                    Some(t.data_primary),
                    move |v| {
                        let mut n = p_spd.clone();
                        n.speed = v as u8;
                        Message::UpdateSceneParams(n)
                    },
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
                    move |v| {
                        let mut n = p_ang.clone();
                        n.angle = v;
                        Message::UpdateSceneParams(n)
                    },
                ));
        }
    }

    // Master brightness slider with luminous pill badge
    controls_col = controls_col.push(inspector_pill_slider(
        t,
        font,
        "Master brightness",
        format!("{}%", scene.brightness),
        0,
        100,
        scene.brightness as u16,
        Some(p.brass_hi),
        |v| Message::SetBrightness(v as u8),
    ));

    inspector_col = inspector_col.push(controls_col);

    let inspector_scroll = theme::styled_scrollable(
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
    .height(Length::Fill);

    let overrides = scene.zone_overrides.len();
    let status_text = if t.glass {
        match (eff.on, overrides) {
            (false, _) => "Lights off".to_string(),
            (true, 0) => "Live output".to_string(),
            (true, 1) => "Live output · 1 zone override".to_string(),
            (true, n) => format!("Live output · {n} zone overrides"),
        }
    } else if eff.on {
        format!("Live output · {overrides} override(s)")
    } else {
        "Blackout standby (lights off)".to_string()
    };
    let inspector_footer = container(
        row![
            color_dot(app.snapshot.average_rgb, 8.0),
            text(status_text)
                .size(if t.glass { 12.0 } else { 11.0 })
                .font(font)
                .color(theme::rgb(p.ink_3)),
            Space::new().width(Length::Fill),
            button(
                row![
                    icon_canvas(
                        UiIcon::Expand,
                        theme::rgb(if t.glass { p.ink_2 } else { p.brass_hi }),
                        12.0
                    ),
                    text("Theater")
                        .size(if t.glass { 12.0 } else { 11.0 })
                        .font(if t.glass {
                            ui_medium(t.design)
                        } else {
                            theme::ui_semibold(t.design)
                        }),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(if t.glass { [5, 10] } else { [3, 10] })
            .style(theme::btn_ghost(t, app.theater_rig))
            .on_press(Message::ToggleTheaterRig),
        ]
        .spacing(if t.glass { 8 } else { 7 })
        .align_y(Alignment::Center),
    )
    .padding(if t.glass { [6, 12] } else { [7, 10] })
    .width(Length::Fill);
    let inspector_footer = if t.glass {
        inspector_footer.style(glass_recess(0.14))
    } else {
        inspector_footer.style(theme::well_style(t))
    };

    let inspector_card = theme::shadow_wrap(
        container(
            column![inspector_scroll, inspector_footer]
                .spacing(if t.glass { 12 } else { 10 })
                .height(Length::Fill),
        )
        .padding(t.pad(if t.glass { 16 } else { 15 }))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::rich_instrument_card_style(
            t,
            if t.glass { None } else { Some(t.data_secondary) },
            false,
        )),
        t,
        theme::panel_radius_for(t),
        theme::card_shadow(t, false),
    )
    .width(Length::Fill)
    .height(Length::Fill);

    let right_dock = column![profiles_card, inspector_card]
        .spacing(t.sp(if t.glass { 16 } else { 14 }))
        .width(Length::FillPortion(4))
        .height(Length::Fill);

    container(
        row![left_col, right_dock]
            .spacing(t.sp(16))
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .padding([18, 26])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[allow(dead_code)]
pub fn view_studio<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let appr = &app.snapshot.config.appearance;
    let unit = app.snapshot.config.settings.temp_unit;
    let stack_cfg = &app.snapshot.config.scene.studio_stack;
    let is_live = app.snapshot.config.scene.effect == EffectId::Studio;

    let can_undo = !app.studio_undo.is_empty();
    let can_redo = !app.studio_redo.is_empty();

    let mut speed_mult_row = row![].spacing(3);
    for (mult, label) in [(0.5_f32, "0.5×"), (1.0_f32, "1×"), (2.0_f32, "2×")] {
        let active = (app.snapshot.studio_speed_mult - mult).abs() < 0.05;
        speed_mult_row = speed_mult_row.push(
            button(text(label).size(11.5).font(font))
                .padding([5, 10])
                .style(theme::segmented_pill_style(t, active))
                .on_press(Message::SetStudioSpeedMult(mult)),
        );
    }

    let mut undo_btn = button(text("Undo").size(12).font(font))
        .padding([6, 12])
        .style(theme::btn_secondary(t, false));
    if can_undo {
        undo_btn = undo_btn.on_press(Message::StudioUndo);
    }

    let mut redo_btn = button(text("Redo").size(12).font(font))
        .padding([6, 12])
        .style(theme::btn_secondary(t, false));
    if can_redo {
        redo_btn = redo_btn.on_press(Message::StudioRedo);
    }

    let top_bar = container(
        row![
            icon_canvas(UiIcon::Studio, theme::rgb(p.brass_hi), 18.0),
            text(format!("Studio · {}", stack_cfg.name))
                .size(18)
                .font(theme::display_semibold(t.design)),
            Space::new().width(8),
            button(
                row![
                    icon_canvas(UiIcon::Sparkle, theme::rgb(t.pink_rose), 13.0),
                    text("Surprise me").size(12).font(font),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .style(theme::btn_secondary(t, false))
            .on_press(Message::StudioSurpriseMe),
            undo_btn,
            redo_btn,
            Space::new().width(Length::Fill),
            row![
                pill_toggle(
                    t,
                    app.snapshot.studio_test_beat,
                    Message::ToggleStudioTestBeat(!app.snapshot.studio_test_beat),
                ),
                text("Test beat")
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_2)),
            ]
            .spacing(7)
            .align_y(Alignment::Center),
            button(
                text(if app.snapshot.studio_paused {
                    "Play"
                } else {
                    "Pause"
                })
                .size(12)
                .font(font),
            )
            .padding([6, 12])
            .style(theme::btn_secondary(t, app.snapshot.studio_paused))
            .on_press(Message::ToggleStudioPaused),
            container(speed_mult_row)
                .padding(3)
                .style(theme::segmented_track_style(t)),
            button(
                text(if is_live {
                    "Live on lights ✓"
                } else {
                    "Use on my lights"
                })
                .size(12)
                .font(theme::ui_semibold(t.design)),
            )
            .padding([7, 15])
            .style(theme::btn_primary(t))
            .on_press(Message::SelectEffect(EffectId::Studio)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([12, 16])
    .style(theme::panel_style(t));

    let mut layer_cards = column![
        text("Layers")
            .size(13.5)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink)),
    ]
    .spacing(6);

    for layer in &stack_cfg.layers {
        let selected = app.selected_layer == Some(layer.id);
        let mut toggled = layer.clone();
        toggled.enabled = !toggled.enabled;

        let meta = if layer.react > 0 {
            format!(
                "{}% · {} · ♪{}%",
                layer.opacity,
                layer.blend.label(),
                layer.react
            )
        } else {
            format!("{}% · {}", layer.opacity, layer.blend.label())
        };

        layer_cards = layer_cards.push(
            row![
                button(
                    row![
                        color_dot(layer.color, 11.0),
                        column![
                            text(layer.kind.label())
                                .size(12.5)
                                .font(theme::ui_semibold(t.design)),
                            text(meta)
                                .size(10.5)
                                .font(font)
                                .color(theme::rgb(p.ink_3)),
                        ]
                        .spacing(1),
                        Space::new().width(Length::Fill),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .width(Length::Fill)
                .padding([8, 10])
                .style(theme::card_button(t, selected))
                .on_press(Message::SelectLayer(layer.id)),
                button(text(if layer.enabled { "On" } else { "Off" }).size(10.5).font(font))
                    .padding([8, 8])
                    .style(theme::btn_secondary(t, layer.enabled))
                    .on_press(Message::UpdateSelectedLayer(toggled)),
                button(text("↑").size(10.5).font(font))
                    .padding([8, 7])
                    .style(theme::btn_secondary(t, false))
                    .on_press(Message::MoveLayer(layer.id, true)),
                button(text("↓").size(10.5).font(font))
                    .padding([8, 7])
                    .style(theme::btn_secondary(t, false))
                    .on_press(Message::MoveLayer(layer.id, false)),
                button(text("×").size(10.5).font(font))
                    .padding([8, 8])
                    .style(theme::btn_secondary(t, false))
                    .on_press(Message::RemoveLayer(layer.id)),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        );
    }

    let add_row = |kinds: &[LayerKind]| {
        let mut r = row![].spacing(5);
        for &kind in kinds {
            r = r.push(
                button(
                    container(text(format!("+ {}", kind.label())).size(11).font(font))
                        .center_x(Length::Fill),
                )
                .padding([5, 7])
                .width(Length::Fill)
                .style(theme::btn_secondary(t, false))
                .on_press(Message::AddLayer(kind)),
            );
        }
        r
    };

    let add_visual_1 = add_row(&[
        LayerKind::Gradient,
        LayerKind::Plasma,
        LayerKind::Sparkles,
        LayerKind::Comet,
    ]);
    let add_visual_2 = add_row(&[
        LayerKind::Chase,
        LayerKind::Scanner,
        LayerKind::Wave,
        LayerKind::Rainbow,
    ]);
    let add_visual_3 = add_row(&[LayerKind::Solid, LayerKind::Breathing]);
    let add_music = add_row(&[LayerKind::Beat, LayerKind::Spectrum, LayerKind::Bass]);

    let mut library_col = column![
        text("Saved effects")
            .size(13.5)
            .font(theme::ui_semibold(t.design))
            .color(theme::rgb(t.p.ink)),
        row![
            watch_text_input(
                text_input("Effect name", &app.studio_save_name)
                    .style(theme::text_input_style(t))
                    .on_input(Message::StudioSaveNameChanged)
                    .width(Length::Fill),
            ),
            button(text("Save").size(11.5).font(theme::ui_semibold(t.design)))
                .padding([7, 13])
                .style(theme::btn_primary(t))
                .on_press(Message::SaveStudioEffect),
        ]
        .spacing(6),
    ]
    .spacing(7);

    for saved in &app.snapshot.config.studio_effects {
        let active = app.snapshot.config.scene.active_studio_effect.as_deref()
            == Some(saved.id.as_str());
        library_col = library_col.push(
            row![
                button(text(&saved.name).size(12).font(font))
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(theme::card_button(t, active))
                    .on_press(Message::LoadStudioEffect(saved.id.clone())),
                button(text("Dup").size(10.5).font(font))
                    .padding([6, 8])
                    .style(theme::btn_secondary(t, false))
                    .on_press(Message::DuplicateStudioEffect(saved.id.clone())),
                button(icon_canvas(UiIcon::Close, theme::rgb(p.ink_2), 11.0))
                    .padding([6, 7])
                    .style(theme::btn_secondary(t, false))
                    .on_press(Message::DeleteStudioEffect(saved.id.clone())),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        );
    }

    let left_panel = column![
        container(
            theme::styled_scrollable(
                container(
                    column![
                        layer_cards,
                        Space::new().height(4),
                        text("Add visual layer")
                            .size(10.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(p.ink_3)),
                        add_visual_1,
                        add_visual_2,
                        add_visual_3,
                        text("Add music layer")
                            .size(10.5)
                            .font(theme::ui_semibold(t.design))
                            .color(theme::rgb(t.pink_rose)),
                        add_music,
                    ]
                    .spacing(6),
                )
                .padding(Padding {
                    top: 0.0,
                    right: 12.0,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
                t,
            )
            .height(Length::Fill),
        )
        .padding(t.pad(14))
        .height(Length::FillPortion(6))
        .style(theme::panel_style(t)),
        container(
            theme::styled_scrollable(
                container(library_col)
                    .padding(Padding {
                        top: 0.0,
                        right: 12.0,
                        bottom: 0.0,
                        left: 0.0,
                    })
                    .width(Length::Fill),
                t,
            )
            .height(Length::Fill),
        )
        .padding(t.pad(14))
        .height(Length::FillPortion(4))
        .style(theme::panel_style(t)),
    ]
    .spacing(t.sp(14))
    .width(Length::FillPortion(4))
    .height(Length::Fill);

    let preview_frames = if !app.snapshot.studio_preview_frames.is_empty()
        && app.snapshot.effective_scene.effect != EffectId::Studio
    {
        app.snapshot.studio_preview_frames.as_slice()
    } else {
        app.snapshot.frames.as_slice()
    };
    let active_zones = preview_frames.iter().filter(|f| f.enabled).count();
    let total_leds: usize = preview_frames
        .iter()
        .filter(|f| f.enabled)
        .map(|f| f.colors.len())
        .sum();
    let stage = iced::widget::canvas(CaseStageCanvas {
        frames: preview_frames,
        zone_overrides: &app.snapshot.config.scene.zone_overrides,
        palette: p,
        accent_override: t.accent_override,
        rig_style: appr.rig_style,
        airflow_lines: appr.airflow_lines,
        spinning_fans: appr.spinning_fans,
        ambient_bloom: appr.ambient_bloom,
        lights_on: true,
        show_labels: false,
        arrange_mode: false,
        selected_zone: None,
        active_effect: EffectId::Studio,
        temp_unit: unit,
        anim_t: app.anim_t,
        fan_duty: app.snapshot.fan_duty,
        cpu_temp: app.snapshot.sensors.cpu_temp,
        gpu_temp: app.snapshot.sensors.gpu_temp,
        ambient_rgb: app.snapshot.average_rgb,
        eyebrow: None,
        animate_lighting: true,
    })
    .width(Length::Fill)
    .height(Length::Fill);
    let stage_el = Element::from(stage).map(Message::Stage);

    let audio_active = app.snapshot.studio_test_beat
        || app.snapshot.audio_bass > 0.03
        || stack_cfg.layers.iter().any(|l| {
            l.enabled
                && (l.react > 0
                    || matches!(l.kind, LayerKind::Beat | LayerKind::Spectrum | LayerKind::Bass))
        });

    let audio_eq = iced::widget::canvas(AudioVisualizerCanvas {
        bands: app.snapshot.audio_bands,
        bass: app.snapshot.audio_bass,
        beat: app.snapshot.audio_frame.beat,
        palette: p,
        accent_override: t.accent_override,
        active: audio_active,
    })
    .width(Length::Fill)
    .height(Length::Fixed(52.0));

    let center_panel = container(
        column![
            row![
                text(format!(
                    "{:.0} fps · {active_zones} zones · {total_leds} LEDs",
                    app.snapshot.fps
                ))
                .size(11.5)
                .font(theme::mono_font())
                .color(theme::rgb(p.ink_3)),
                Space::new().width(Length::Fill),
                text(if is_live {
                    "Live on rig"
                } else if app.snapshot.studio_test_beat {
                    "Test beat active"
                } else {
                    "Real-rig preview"
                })
                .size(11)
                .font(font)
                .color(theme::rgb(if is_live || app.snapshot.studio_test_beat {
                    t.pink_rose
                } else {
                    t.data_primary
                })),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            container(stage_el)
                .width(Length::Fill)
                .height(Length::Fill)
                .clip(true)
                .style(theme::bento_stage_well_style(t)),
            container(audio_eq)
                .padding([6, 8])
                .style(theme::well_style(t)),
            inspector_pill_slider(
                t,
                font,
                "Master speed (all layers)",
                format!("{}%", stack_cfg.master_speed),
                10,
                200,
                stack_cfg.master_speed as u16,
                Some(p.brass_hi),
                Message::SetStudioMasterSpeed,
            ),
            text("Colour harmonies")
                .size(13.5)
                .font(theme::ui_semibold(t.design))
                .color(theme::rgb(t.p.ink)),
            harmony_palette_grid(app, t, font, 2),
        ]
        .spacing(10)
        .height(Length::Fill),
    )
    .padding(t.pad(15))
    .width(Length::FillPortion(5))
    .height(Length::Fill)
    .style(theme::panel_style(t));

    let inspector_body: Element<'_, Message> = if let Some(layer) = app
        .selected_layer
        .and_then(|id| stack_cfg.layers.iter().find(|l| l.id == id))
        .or_else(|| stack_cfg.layers.first())
    {
        let mut blend_row = row![].spacing(3);
        for b in BlendMode::ALL {
            let mut next = layer.clone();
            next.blend = b;
            blend_row = blend_row.push(
                button(container(text(b.label()).size(11.5).font(font)).center_x(Length::Fill))
                    .padding([5, 6])
                    .width(Length::Fill)
                    .style(theme::segmented_pill_style(t, layer.blend == b))
                    .on_press(Message::UpdateSelectedLayer(next)),
            );
        }

        let studio_wheel = color_wheel_view(layer.color, p, t.accent_override, 132.0)
            .map(|msg| match msg {
            ColorWheelMessage::PickRgb(rgb) => Message::StudioColorPicked(rgb),
        });

        let mut swatches_primary_a = row![].spacing(6);
        for col in CURATED_SWATCHES.iter().take(6) {
            let mut next = layer.clone();
            next.color = *col;
            swatches_primary_a = swatches_primary_a.push(
                button(Space::new().width(20).height(20))
                    .padding(0)
                    .width(Length::Fixed(21.0))
                    .height(Length::Fixed(21.0))
                    .style(theme::swatch_btn(*col, layer.color == *col, t))
                    .on_press(Message::UpdateSelectedLayer(next)),
            );
        }
        let mut swatches_primary_b = row![].spacing(6);
        for col in CURATED_SWATCHES.iter().skip(6).take(6) {
            let mut next = layer.clone();
            next.color = *col;
            swatches_primary_b = swatches_primary_b.push(
                button(Space::new().width(20).height(20))
                    .padding(0)
                    .width(Length::Fixed(21.0))
                    .height(Length::Fixed(21.0))
                    .style(theme::swatch_btn(*col, layer.color == *col, t))
                    .on_press(Message::UpdateSelectedLayer(next)),
            );
        }

        let mut swatches_secondary = row![].spacing(6);
        for col in CURATED_SWATCHES.iter().take(9) {
            let mut next = layer.clone();
            next.secondary = *col;
            swatches_secondary = swatches_secondary.push(
                button(Space::new().width(20).height(20))
                    .padding(0)
                    .width(Length::Fixed(21.0))
                    .height(Length::Fixed(21.0))
                    .style(theme::swatch_btn(*col, layer.secondary == *col, t))
                    .on_press(Message::UpdateSelectedLayer(next)),
            );
        }

        let mut rev_next = layer.clone();
        rev_next.reverse = !rev_next.reverse;

        theme::styled_scrollable(
            container(
                column![
                    text(format!("{} layer", layer.kind.label()))
                        .size(12)
                        .font(theme::ui_semibold(t.design))
                        .color(theme::rgb(p.brass_hi)),
                    text("Blend mode").size(12).font(font),
                    container(blend_row)
                        .padding(3)
                        .width(Length::Fill)
                        .style(theme::segmented_track_style(t)),
                    text("Primary colour").size(12).font(font),
                    row![
                        studio_wheel,
                        column![
                        row![
                            color_dot(layer.color, 12.0),
                            watch_text_input(
                                text_input("#F48FB1", &app.studio_hex_draft)
                                    .size(12)
                                    .font(theme::mono_font())
                                    .style(theme::text_input_style(t))
                                    .on_input(Message::StudioHexDraftChanged)
                                    .width(Length::Fill),
                            ),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        swatches_primary_a,
                        swatches_primary_b,
                    ]
                    .spacing(7)
                    .width(Length::Fill),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                text("Secondary colour").size(12).font(font),
                swatches_secondary,
                inspector_pill_slider(
                    t,
                    font,
                    "Opacity",
                    format!("{}%", layer.opacity),
                    0,
                    100,
                    layer.opacity as u16,
                    Some(p.brass_hi),
                    |v| {
                        let mut n = layer.clone();
                        n.opacity = v as u8;
                        Message::UpdateSelectedLayer(n)
                    },
                ),
                inspector_pill_slider(
                    t,
                    font,
                    "Speed",
                    format!("{}%", layer.speed),
                    0,
                    100,
                    layer.speed as u16,
                    Some(t.data_primary),
                    |v| {
                        let mut n = layer.clone();
                        n.speed = v as u8;
                        Message::UpdateSelectedLayer(n)
                    },
                ),
                inspector_pill_slider(
                    t,
                    font,
                    "Scale / Tail",
                    format!("{}%", layer.scale),
                    5,
                    100,
                    layer.scale as u16,
                    None,
                    |v| {
                        let mut n = layer.clone();
                        n.scale = v as u8;
                        Message::UpdateSelectedLayer(n)
                    },
                ),
                inspector_pill_slider(
                    t,
                    font,
                    "Direction",
                    format!("{}°", layer.angle),
                    0,
                    359,
                    layer.angle,
                    Some(t.data_secondary),
                    |v| {
                        let mut n = layer.clone();
                        n.angle = v;
                        Message::UpdateSelectedLayer(n)
                    },
                ),
                inspector_pill_slider(
                    t,
                    font,
                    "Music reactivity",
                    format!("{}%", layer.react),
                    0,
                    100,
                    layer.react as u16,
                    Some(t.pink_rose),
                    |v| {
                        let mut n = layer.clone();
                        n.react = v as u8;
                        Message::UpdateSelectedLayer(n)
                    },
                ),
                    checkbox(layer.reverse)
                        .label("Reverse direction")
                        .style(theme::checkbox_style(t))
                        .on_toggle(move |_| Message::UpdateSelectedLayer(rev_next.clone())),
                ]
                .spacing(10),
            )
            .padding(Padding {
                top: 0.0,
                right: 12.0,
                bottom: 0.0,
                left: 0.0,
            })
            .width(Length::Fill),
            t,
        )
        .height(Length::Fill)
        .into()
    } else {
        text("Add a layer on the left or press Surprise me to start composing.")
            .size(13)
            .font(font)
            .color(theme::rgb(p.ink_3))
            .into()
    };

    let right_panel = container(inspector_body)
        .padding(t.pad(15))
        .width(Length::FillPortion(4))
        .height(Length::Fill)
        .style(theme::panel_style(t));

    container(
        column![
            top_bar,
            row![left_panel, center_panel, right_panel]
                .spacing(t.sp(14))
                .height(Length::Fill),
        ]
        .spacing(t.sp(14))
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .padding([18, 26])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::compact_zone_pill_name;

    #[test]
    fn compact_zone_pill_name_maps_hardware_zones_cleanly() {
        assert_eq!(compact_zone_pill_name("CPU cooler ring"), "CPU");
        assert_eq!(compact_zone_pill_name("Motherboard"), "Mobo");
        assert_eq!(compact_zone_pill_name("Bottom F420"), "Bottom");
        assert_eq!(compact_zone_pill_name("Front F420"), "Front");
        assert_eq!(compact_zone_pill_name("Rear F120 (case)"), "Rear");
        assert_eq!(compact_zone_pill_name("RTX 5080 Gaming OC"), "GPU");
        assert_eq!(compact_zone_pill_name("ARGB header 2"), "ARGB 2");
        assert_eq!(compact_zone_pill_name("ARGB header 3"), "ARGB 3");
    }
}
