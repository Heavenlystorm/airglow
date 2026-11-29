//! Overlays: the command palette (`Ctrl+K`), the keyboard shortcuts sheet (`?` / `Ctrl+/`),
//! the Overview control center drawer and the floating toast.
//!
//! In Aurora (glass) the palette, the shortcuts sheet and the toast are floating frosted
//! sheets: a near-opaque tinted base that carries the shadow, under a light haze that catches
//! the top edge. Keys render as quiet Geist Mono caps; colour is kept for the things that are
//! colours (profiles, effects, designs, accents).

use std::f32::consts::PI;

use airglow_core::config::{ACCENT_SWATCHES, DesignId, RigStyle, UI_SCALE_PRESETS};
use airglow_core::effects::{EffectId, HARMONIES};
use iced::border::Radius;
use iced::font::Weight;
use iced::gradient::Linear;
use iced::widget::{Space, button, column, container, mouse_area, row, text, text_input};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians,
    Shadow, Theme, Vector,
};

use crate::canvas_ambient::{UiIcon, icon_canvas};
use crate::theme::{self, DesignTokens};
use crate::views::{color_dot, pill_toggle, preset_dot_color, status_dot, truncate_str};
use crate::{AirglowApp, Message, Tab};

pub const PALETTE_INPUT_ID: &str = "airglow_command_palette_input";

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub title: String,
    pub subtitle: String,
    pub category: &'static str,
    pub icon: UiIcon,
    pub swatch: Option<[u8; 3]>,
    pub message: Message,
}

fn tab_ui_icon(tab: Tab) -> UiIcon {
    match tab {
        Tab::Overview => UiIcon::Overview,
        Tab::Lighting => UiIcon::Lighting,
        Tab::Studio => UiIcon::Studio,
        Tab::Fans => UiIcon::Fans,
        Tab::Automations => UiIcon::Automations,
        Tab::Devices => UiIcon::Devices,
        Tab::Settings => UiIcon::Settings,
    }
}

fn token_score(token: &str, title: &str, category: &str, subtitle: &str) -> Option<i32> {
    if title == token {
        return Some(1000);
    }
    if title.starts_with(token) {
        return Some(860 - title.len() as i32);
    }
    if title
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(token))
    {
        return Some(760 - title.len() as i32);
    }
    if let Some(idx) = title.find(token) {
        return Some(640 - idx as i32 * 3);
    }
    if category == token || category.starts_with(token) {
        return Some(520);
    }
    if subtitle
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(token))
    {
        return Some(440);
    }
    if let Some(idx) = subtitle.find(token) {
        return Some(340 - (idx as i32).min(80));
    }
    None
}

fn palette_match_score(query: &str, title: &str, category: &str, subtitle: &str) -> Option<i32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(100);
    }
    let t = title.to_ascii_lowercase();
    let c = category.to_ascii_lowercase();
    let s = subtitle.to_ascii_lowercase();

    let phrase_bonus = if t.contains(&q) {
        260
    } else if s.contains(&q) {
        100
    } else {
        0
    };

    let mut total = phrase_bonus;
    let mut matched_any = false;
    for tok in q.split_whitespace() {
        matched_any = true;
        let sc = token_score(tok, &t, &c, &s)?;
        total += sc;
    }
    if matched_any { Some(total) } else { Some(100) }
}

pub fn filtered_palette_items(app: &AirglowApp) -> Vec<PaletteItem> {
    let mut all = Vec::with_capacity(112);

    // Quick actions
    let lights_on = app.snapshot.effective_scene.on;
    all.push(PaletteItem {
        title: if lights_on {
            "Turn lights off".to_string()
        } else {
            "Turn lights on".to_string()
        },
        subtitle: "Toggle all RGB zones smoothly".to_string(),
        category: "Action",
        icon: UiIcon::Power,
        swatch: Some(if lights_on {
            [110, 100, 120]
        } else {
            [255, 195, 139]
        }),
        message: Message::TogglePower,
    });

    all.push(PaletteItem {
        title: if app.is_fullscreen {
            "Exit fullscreen (F11)".to_string()
        } else {
            "Toggle fullscreen (F11)".to_string()
        },
        subtitle: "Switch between crisp windowed mode and true fullscreen".to_string(),
        category: "Viewport",
        icon: UiIcon::Expand,
        swatch: Some([165, 222, 206]),
        message: Message::ToggleFullscreen,
    });

    all.push(PaletteItem {
        title: if app.theater_rig {
            "Exit theater rig mode (Shift+F11)".to_string()
        } else {
            "Theater rig mode (Shift+F11)".to_string()
        },
        subtitle: "Cinematic full-viewport living rig with a floating CPU, GPU and power HUD"
            .to_string(),
        category: "Viewport",
        icon: UiIcon::Lighting,
        swatch: Some([255, 195, 139]),
        message: Message::ToggleTheaterRig,
    });

    all.push(PaletteItem {
        title: if app.edit_tiles_mode {
            "Finish editing dashboard tiles".to_string()
        } else {
            "Customize dashboard tiles".to_string()
        },
        subtitle: "Drag-and-drop reorder, corner-drag resize or restyle Overview bento tiles"
            .to_string(),
        category: "Workshop",
        icon: UiIcon::Customize,
        swatch: Some([244, 143, 177]),
        message: Message::ToggleEditTilesMode,
    });

    all.push(PaletteItem {
        title: if app.snapshot.config.appearance.overview_stage_animated {
            "Lighting canvas animation: turn off".to_string()
        } else {
            "Lighting canvas animation: turn on".to_string()
        },
        subtitle:
            "Pause Overview lighting canvas animation while keeping the rig board and temps visible"
                .to_string(),
        category: "Performance",
        icon: UiIcon::Sparkle,
        swatch: Some([165, 222, 206]),
        message: Message::ToggleOverviewStageAnimation,
    });

    all.push(PaletteItem {
        title: "Add Overview tile".to_string(),
        subtitle: "Open the tile catalog (controls, 12 sensors and live LHM sensors)".to_string(),
        category: "Workshop",
        icon: UiIcon::Plus,
        swatch: Some([197, 155, 255]),
        message: Message::OpenAddTileFromPalette,
    });

    all.push(PaletteItem {
        title: "Check for updates".to_string(),
        subtitle: format!(
            "Check GitHub releases for newer Airglow builds (v{})",
            airglow_core::updates::current_version()
        ),
        category: "Updates",
        icon: UiIcon::Refresh,
        swatch: Some([107, 203, 247]),
        message: Message::CheckForUpdates,
    });

    all.push(PaletteItem {
        title: "Keyboard shortcuts".to_string(),
        subtitle: "View all quick keys and UI zoom shortcuts (? or Ctrl+/)".to_string(),
        category: "Action",
        icon: UiIcon::Sparkle,
        swatch: Some([209, 185, 240]),
        message: Message::ToggleShortcuts,
    });

    all.push(PaletteItem {
        title: if app.compact_window {
            "Expand full Airglow window".to_string()
        } else {
            "Switch to compact mini-mode".to_string()
        },
        subtitle: "430×404 desktop companion widget (Ctrl+M)".to_string(),
        category: "Viewport",
        icon: UiIcon::Minimize,
        swatch: Some([244, 143, 177]),
        message: Message::ToggleCompactMode,
    });

    all.push(PaletteItem {
        title: if app.customize_open {
            "Close control center drawer".to_string()
        } else {
            "Open control center drawer".to_string()
        },
        subtitle: "Accent colour, UI scale, rig style, FPS power mode and header pins".to_string(),
        category: "Action",
        icon: UiIcon::Sliders,
        swatch: Some([244, 143, 177]),
        message: Message::OpenCustomizeFromPalette,
    });

    all.push(PaletteItem {
        title: "Surprise me (Studio)".to_string(),
        subtitle: "Generate a fresh multi-layer Studio lighting scene".to_string(),
        category: "Studio",
        icon: UiIcon::Studio,
        swatch: Some([197, 155, 255]),
        message: Message::StudioSurpriseMe,
    });

    // UI Scale / HiDPI Zoom commands (`Ctrl + / Ctrl - / Ctrl 0`)
    for &(pct, raw_lbl) in UI_SCALE_PRESETS {
        let label = if pct == 0 {
            "UI scale: auto (HiDPI), Ctrl+0".to_string()
        } else {
            format!("UI scale: {raw_lbl} zoom")
        };
        let sub = if pct == 0 {
            "Automatic 1.25× on 1440p and 1.50× on 4K displays".to_string()
        } else {
            "Set manual crisp vector UI scale factor (Ctrl + / Ctrl -)".to_string()
        };
        all.push(PaletteItem {
            title: label,
            subtitle: sub,
            category: "Scale",
            icon: UiIcon::Expand,
            swatch: None,
            message: Message::SetUiScalePct(pct),
        });
    }

    if let Some(rem) = app.snapshot.sleep_timer_remaining_s {
        all.push(PaletteItem {
            title: "Cancel sleep timer".to_string(),
            subtitle: format!("Counting down ({}m {:02}s left)", rem / 60, rem % 60),
            category: "Sleep",
            icon: UiIcon::Reset,
            swatch: Some([255, 138, 117]),
            message: Message::CancelSleepTimer,
        });
    }
    for mins in [15u16, 30, 60] {
        all.push(PaletteItem {
            title: format!("Sleep timer: {mins} min"),
            subtitle: "Smoothly dim over the final 2 minutes, then turn lights off".to_string(),
            category: "Sleep",
            icon: UiIcon::Power,
            swatch: Some([209, 185, 240]),
            message: Message::StartSleepTimer(mins),
        });
    }

    all.push(PaletteItem {
        title: "Rescan hardware".to_string(),
        subtitle: "Refresh USB HID controllers, OpenRGB SDK and LHM fans".to_string(),
        category: "Devices",
        icon: UiIcon::Refresh,
        swatch: Some([165, 222, 206]),
        message: Message::RescanHardware,
    });

    // Tabs (all 7)
    for (idx, tab) in Tab::ALL.iter().enumerate() {
        all.push(PaletteItem {
            title: format!("Go to {}", tab.label()),
            subtitle: format!("Switch workspace view (shortcut {})", idx + 1),
            category: "Tab",
            icon: tab_ui_icon(*tab),
            swatch: None,
            message: Message::SelectTab(*tab),
        });
    }

    // Settings Sections
    for sec in crate::SettingsSection::ALL {
        all.push(PaletteItem {
            title: format!("Settings: {}", sec.label()),
            subtitle: sec.subtitle().to_string(),
            category: "Settings",
            icon: UiIcon::Settings,
            swatch: None,
            message: Message::JumpSettingsSection(sec),
        });
    }

    // Saved Looks
    for look in &app.snapshot.config.saved_looks {
        let swatch = look
            .accent_override
            .unwrap_or_else(|| theme::hex_to_rgb_arr(look.design.palette().brass));
        all.push(PaletteItem {
            title: format!("Look: {}", look.name),
            subtitle: format!("{} · {} rig", look.design.label(), look.rig_style.label()),
            category: "Look",
            icon: UiIcon::Customize,
            swatch: Some(swatch),
            message: Message::ApplyLook(look.id.clone()),
        });
    }

    // Profiles
    for preset in &app.snapshot.config.presets {
        all.push(PaletteItem {
            title: format!("Profile: {}", preset.name),
            subtitle: format!(
                "{} · {}% brightness",
                preset.effect.label(),
                preset.brightness
            ),
            category: "Profile",
            icon: UiIcon::Sparkle,
            swatch: Some(preset_dot_color(preset.effect, preset.params.color)),
            message: Message::ApplyPreset(preset.id.clone()),
        });
    }

    // All 16 Effects
    for eff in EffectId::ALL {
        all.push(PaletteItem {
            title: format!("Effect: {}", eff.label()),
            subtitle: eff.description().to_string(),
            category: "Effect",
            icon: UiIcon::Lighting,
            swatch: Some(preset_dot_color(
                eff,
                app.snapshot.config.scene.params.color,
            )),
            message: Message::SelectEffect(eff),
        });
    }

    // 10 Color Harmonies
    for (idx, h) in HARMONIES.iter().enumerate() {
        all.push(PaletteItem {
            title: format!("Palette: {}", h.name),
            subtitle: "Apply 3-colour lighting harmony".to_string(),
            category: "Harmony",
            icon: UiIcon::Sparkle,
            swatch: Some(h.colors[0]),
            message: Message::ApplyHarmony(idx),
        });
    }

    // Fan curves
    for (id, label, desc) in [
        ("silent", "Silent", "Whisper-quiet acoustic curve"),
        ("balanced", "Balanced", "Everyday quiet-to-cool ramp"),
        ("performance", "Performance", "Aggressive thermal headroom"),
    ] {
        all.push(PaletteItem {
            title: format!("Fan curve: {label}"),
            subtitle: desc.to_string(),
            category: "Fans",
            icon: UiIcon::Fans,
            swatch: Some([165, 222, 206]),
            message: Message::SelectFanCurve(id.to_string()),
        });
    }

    // All Designs
    for d in DesignId::ALL {
        all.push(PaletteItem {
            title: format!("Design: {}", d.label()),
            subtitle: d.tagline().to_string(),
            category: "Design",
            icon: UiIcon::Customize,
            swatch: Some(theme::hex_to_rgb_arr(d.palette().brass)),
            message: Message::SetDesign(d),
        });
    }

    // Accent swatches
    for (name, rgb) in ACCENT_SWATCHES {
        all.push(PaletteItem {
            title: format!("Accent: {name}"),
            subtitle: "Live accent colour override across all themes".to_string(),
            category: "Accent",
            icon: UiIcon::Sparkle,
            swatch: Some(*rgb),
            message: Message::SetAccentOverride(Some(*rgb)),
        });
    }
    all.push(PaletteItem {
        title: "Accent: design default".to_string(),
        subtitle: "Reset accent colour override".to_string(),
        category: "Accent",
        icon: UiIcon::Reset,
        swatch: None,
        message: Message::SetAccentOverride(None),
    });

    if app.palette_query.trim().is_empty() {
        all.truncate(16);
        return all;
    }

    let mut scored: Vec<(i32, PaletteItem)> = all
        .into_iter()
        .filter_map(|item| {
            palette_match_score(
                &app.palette_query,
                &item.title,
                item.category,
                &item.subtitle,
            )
            .map(|sc| (sc, item))
        })
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().take(16).map(|(_, it)| it).collect()
}

// ---------------------------------------------------------------------------
// Shared overlay pieces: key caps and floating sheets
// ---------------------------------------------------------------------------

/// Geist Medium (period face on retro designs).
fn medium(t: DesignTokens) -> Font {
    Font {
        weight: Weight::Medium,
        ..theme::ui_font(t.design)
    }
}

/// Accent ink that reads on the design's ground.
fn accent_ink(t: DesignTokens) -> u32 {
    if t.p.is_light {
        t.p.brass
    } else {
        t.p.brass_hi
    }
}

fn flat(radius: f32) -> Border {
    Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: Radius::from(radius),
    }
}

/// Quiet key-cap plate: a faint fill with a fine lit edge, never the accent.
fn keycap_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = t.p;
        let radius = if p.square_corners { 0.0 } else { 5.0 };
        let (bg, border) = if t.glass {
            (theme::glass_fill(0.07), theme::glass_edge(0.14, radius))
        } else if t.design == DesignId::Contrast {
            (
                theme::rgb(p.well),
                Border {
                    color: theme::rgb(p.line),
                    width: 1.0,
                    radius: Radius::from(radius),
                },
            )
        } else if p.is_light {
            (
                Color::from_rgba(0.10, 0.09, 0.07, 0.05),
                Border {
                    color: Color::from_rgba(0.10, 0.09, 0.07, 0.16),
                    width: 1.0,
                    radius: Radius::from(radius),
                },
            )
        } else {
            (
                Color::from_rgba(1.0, 1.0, 1.0, 0.05),
                Border {
                    color: Color::from_rgba(1.0, 1.0, 1.0, 0.12),
                    width: 1.0,
                    radius: Radius::from(radius),
                },
            )
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border,
            text_color: Some(theme::rgb(p.ink_2)),
            ..Default::default()
        }
    }
}

/// One key cap in Geist Mono (Consolas on retro designs). Single glyphs get a square cap.
pub(crate) fn keycap<'a>(t: DesignTokens, label: &'a str) -> Element<'a, Message> {
    let cap = container(
        text(label)
            .size(10.5)
            .font(theme::mono_font())
            .color(theme::rgb(t.p.ink_2)),
    )
    .style(keycap_style(t));
    if label.chars().count() == 1 {
        cap.center_x(Length::Fixed(19.0))
            .center_y(Length::Fixed(19.0))
            .into()
    } else {
        cap.padding([0, 6]).center_y(Length::Fixed(19.0)).into()
    }
}

/// A run of key caps; `"|"` separates alternatives with a quiet "or".
fn key_combo<'a>(t: DesignTokens, keys: &'a [&'a str], font: Font) -> Element<'a, Message> {
    let mut caps = row![].spacing(4).align_y(Alignment::Center);
    for k in keys {
        if *k == "|" {
            caps = caps.push(
                container(text("or").size(11).font(font).color(theme::rgb(t.p.ink_3)))
                    .padding([0, 3]),
            );
        } else {
            caps = caps.push(keycap(t, k));
        }
    }
    caps.into()
}

/// Clickable key cap (the Esc closers on sheets).
fn keycap_btn_style(t: DesignTokens) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if !t.glass {
            return theme::shortcut_badge_btn(t, false)(theme, status);
        }
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        button::Style {
            background: Some(Background::Color(if pressed {
                theme::glass_shade(0.2)
            } else if hovered {
                theme::glass_fill(0.13)
            } else {
                theme::glass_fill(0.07)
            })),
            text_color: theme::rgb(if hovered { t.p.ink } else { t.p.ink_2 }),
            border: theme::glass_edge(if hovered { 0.2 } else { 0.14 }, 6.0),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

fn esc_button<'a>(t: DesignTokens, on_press: Message) -> Element<'a, Message> {
    button(text("Esc").size(10.5).font(theme::mono_font()))
        .padding([3, 8])
        .style(keycap_btn_style(t))
        .on_press(on_press)
        .into()
}

/// Base of a floating glass sheet: an opaque, faintly accent-tinted plate that carries the
/// drop shadow. Without real blur, page text would read through any translucency.
pub(crate) fn sheet_base_style(
    t: DesignTokens,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let base = theme::mix_color(theme::rgb(0x15131e), theme::rgb(t.p.brass), 0.06);
        container::Style {
            background: Some(Background::Color(base)),
            border: flat(radius),
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.03, 0.62),
                offset: Vector::new(0.0, 18.0),
                blur_radius: 48.0,
            },
            snap: true,
            ..Default::default()
        }
    }
}

/// Face of a floating glass sheet: a light haze that catches the top edge, warmed a touch by
/// the live accent. Other designs keep the shared modal frame.
pub(crate) fn sheet_style(t: DesignTokens, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        if !t.glass {
            return theme::palette_modal_style(t)(theme);
        }
        let lit = theme::mix_color(Color::WHITE, theme::rgb(t.p.brass), 0.35);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, Color { a: 0.085, ..lit })
                    .add_stop(0.45, theme::glass_fill(0.045))
                    .add_stop(1.0, theme::glass_fill(0.03)),
            ))),
            border: theme::glass_edge(0.16, radius),
            text_color: Some(theme::rgb(t.p.ink)),
            ..Default::default()
        }
    }
}

/// Lifts a sheet face: the glass base on Aurora, the shared shadow shell elsewhere.
fn float_sheet<'a>(
    face: container::Container<'a, Message>,
    t: DesignTokens,
    radius: f32,
) -> container::Container<'a, Message> {
    if t.glass {
        container(face).style(sheet_base_style(t, radius))
    } else {
        theme::shadow_wrap(face, t, radius, theme::modal_shadow(t))
    }
}

/// Full-width hairline inside sheets.
fn sheet_rule<'a>(t: DesignTokens) -> Element<'a, Message> {
    let c = if t.glass {
        theme::glass_fill(0.08)
    } else {
        theme::rgba(t.line_soft, 0.75)
    };
    container(Space::new().width(Length::Fill).height(1))
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(c)),
            ..Default::default()
        })
        .into()
}

/// Borderless input for the palette's search line; the sheet itself is the field.
fn bare_input_style(t: DesignTokens) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, _| {
        let p = t.p;
        text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: flat(0.0),
            icon: theme::rgb(p.ink_3),
            placeholder: theme::rgb(p.ink_3),
            value: theme::rgb(p.ink),
            selection: theme::rgba(p.brass, 0.36),
        }
    }
}

/// Palette result row. Glass: a lit pill with a hairline edge for the selection.
fn result_row_style(
    t: DesignTokens,
    selected: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if !t.glass {
            return theme::palette_row_btn(t, selected)(theme, status);
        }
        let p = t.p;
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let (bg, edge, ink) = if selected {
            (
                theme::glass_fill(if hovered { 0.13 } else { 0.10 }),
                Some(0.15),
                p.ink,
            )
        } else if pressed {
            (theme::glass_shade(0.2), None, p.ink)
        } else if hovered {
            (theme::glass_fill(0.05), None, p.ink)
        } else {
            (Color::TRANSPARENT, None, p.ink_2)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: theme::rgb(ink),
            border: match edge {
                Some(a) => theme::glass_edge(a, 10.0),
                None => flat(10.0),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Leading tile on a palette row.
fn icon_tile_style(t: DesignTokens, selected: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let p = t.p;
        let radius = if p.square_corners { 0.0 } else { 8.0 };
        let bg = if t.glass {
            theme::glass_fill(if selected { 0.11 } else { 0.06 })
        } else if t.design == DesignId::Contrast {
            theme::rgb(p.well)
        } else if p.is_light {
            Color::from_rgba(0.10, 0.09, 0.07, if selected { 0.08 } else { 0.05 })
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, if selected { 0.08 } else { 0.05 })
        };
        container::Style {
            background: Some(Background::Color(bg)),
            border: if t.glass {
                theme::glass_edge(if selected { 0.14 } else { 0.08 }, radius)
            } else {
                flat(radius)
            },
            ..Default::default()
        }
    }
}

/// Categories whose swatch is the subject itself (a profile, effect, palette or design colour).
fn swatch_is_subject(category: &str) -> bool {
    matches!(
        category,
        "Profile" | "Effect" | "Harmony" | "Design" | "Accent" | "Look"
    )
}

const ROW_H: f32 = 46.0;
const ROW_GAP: f32 = 2.0;

pub fn view_command_palette<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let items = filtered_palette_items(app);
    let sel_idx = if items.is_empty() {
        0
    } else {
        app.palette_selected.min(items.len() - 1)
    };
    let compact = app.compact_window;

    let search_bar = row![
        icon_canvas(UiIcon::Search, theme::rgb(p.ink_3), 17.0),
        text_input(
            if compact {
                "Search commands"
            } else {
                "Search tabs, effects, profiles, designs and timers"
            },
            &app.palette_query
        )
        .id(iced::widget::Id::new(PALETTE_INPUT_ID))
        .size(16)
        .font(font)
        .padding([6, 0])
        .style(bare_input_style(t))
        .on_input(Message::PaletteQueryChanged)
        .on_submit(Message::PaletteExecuteSelected)
        .width(Length::Fill),
        esc_button(t, Message::CloseCommandPalette),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let sub_max = if compact { 34 } else { 74 };
    let mut list_col = column![].spacing(ROW_GAP);
    if items.is_empty() {
        list_col = list_col.push(
            container(
                text(format!("No commands match \"{}\"", app.palette_query))
                    .size(13)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            )
            .padding([22, 12])
            .center_x(Length::Fill),
        );
    } else {
        for (idx, item) in items.iter().enumerate() {
            let selected = idx == sel_idx;
            let leading: Element<'a, Message> =
                match item.swatch.filter(|_| swatch_is_subject(item.category)) {
                    Some(rgb) => color_dot(rgb, 10.0),
                    None => icon_canvas(
                        item.icon,
                        theme::rgb(if selected { accent_ink(t) } else { p.ink_2 }),
                        15.0,
                    ),
                };
            let tile = container(leading)
                .center_x(Length::Fixed(30.0))
                .center_y(Length::Fixed(30.0))
                .style(icon_tile_style(t, selected));

            let mut r = row![
                tile,
                column![
                    text(item.title.clone())
                        .size(13.5)
                        .font(if selected { med } else { font }),
                    text(truncate_str(&item.subtitle, sub_max))
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                ]
                .spacing(1)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            if !compact {
                r = r.push(
                    text(item.category)
                        .size(11.5)
                        .font(font)
                        .color(theme::rgb(p.ink_3)),
                );
            }
            if selected {
                r = r.push(keycap(t, "↵"));
            }

            list_col = list_col.push(
                button(container(r).center_y(Length::Fill))
                    .padding([0, 10])
                    .width(Length::Fill)
                    .height(Length::Fixed(ROW_H))
                    .style(result_row_style(t, selected))
                    .on_press(Message::PaletteExecuteIndex(idx)),
            );
        }
    }

    let modal_w = if compact { 404.0 } else { 640.0 };
    let top_pad = if compact {
        16.0
    } else {
        (app.window_size.height * 0.09).clamp(40.0, 96.0)
    };
    // Show as many rows as the window comfortably holds (search, rules, footer and margins
    // take about 150 px).
    let room = app.window_size.height - top_pad - 150.0 - 24.0;
    let max_rows = (((room + ROW_GAP) / (ROW_H + ROW_GAP)).floor().max(3.0) as usize).min(9);
    let visible_rows = items.len().clamp(1, max_rows);
    let scrolls = items.len() > visible_rows;
    let list_height = if items.is_empty() {
        76.0
    } else {
        (visible_rows as f32) * ROW_H + (visible_rows.saturating_sub(1) as f32) * ROW_GAP
    };

    let hint_label = |s: &'static str| text(s).size(11.5).font(font).color(theme::rgb(p.ink_3));
    let count = items.len();
    let mut footer = row![
        row![keycap(t, "↑"), keycap(t, "↓"), hint_label("Navigate")]
            .spacing(4)
            .align_y(Alignment::Center),
        row![keycap(t, "↵"), hint_label("Run")]
            .spacing(5)
            .align_y(Alignment::Center),
    ]
    .spacing(16)
    .align_y(Alignment::Center);
    if !compact {
        footer = footer.push(
            row![keycap(t, "Esc"), hint_label("Close")]
                .spacing(5)
                .align_y(Alignment::Center),
        );
    }
    footer = footer.push(Space::new().width(Length::Fill)).push(
        text(format!(
            "{count} {}",
            if count == 1 { "result" } else { "results" }
        ))
        .size(11.5)
        .font(font)
        .color(theme::rgb(p.ink_3)),
    );

    let face = container(
        column![
            container(search_bar).padding(Padding {
                top: 12.0,
                right: 14.0,
                bottom: 12.0,
                left: 18.0,
            }),
            sheet_rule(t),
            container(
                theme::styled_scrollable(
                    container(list_col)
                        .padding(Padding {
                            top: 0.0,
                            right: if scrolls { 10.0 } else { 0.0 },
                            bottom: 0.0,
                            left: 0.0,
                        })
                        .width(Length::Fill),
                    t,
                )
                .height(Length::Fixed(list_height)),
            )
            .padding(8),
            sheet_rule(t),
            container(footer).padding(Padding {
                top: 10.0,
                right: 18.0,
                bottom: 11.0,
                left: 18.0,
            }),
        ]
        .spacing(0),
    )
    .width(Length::Fixed(modal_w))
    .style(sheet_style(t, 16.0));

    let modal_card = mouse_area(float_sheet(face, t, 16.0).width(Length::Fixed(modal_w)))
        .on_press(Message::Noop);

    mouse_area(
        container(
            column![
                Space::new().height(Length::Fixed(top_pad)),
                container(modal_card).center_x(Length::Fill),
                Space::new().height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::CloseCommandPalette)
    .into()
}

/// Keyboard shortcuts sheet (`?` or `Ctrl+/`). `"|"` in a key list separates alternatives.
const SHORTCUTS_WINDOW: &[(&[&str], &str)] = &[
    (&["1–7", "|", "Ctrl", "1–7"], "Switch tabs"),
    (&["Ctrl", "B"], "Fold or show the sidebar"),
    (&["Ctrl", "+", "|", "Ctrl", "-"], "Zoom in or out"),
    (&["Ctrl", "0"], "Reset zoom to auto"),
    (&["F11"], "Full screen"),
    (&["Shift", "F11"], "Theater rig mode"),
    (&["Ctrl", "M"], "Mini window"),
    (&["Esc"], "Close the open overlay"),
];

const SHORTCUTS_SEARCH: &[(&[&str], &str)] = &[
    (&["Ctrl", "K"], "Command palette"),
    (&["?", "|", "Ctrl", "/"], "This sheet"),
    (&["↑", "↓", "Enter"], "Move through and run commands"),
    (&["Ctrl", "Z"], "Studio undo (30 steps)"),
    (&["Ctrl", "Y", "|", "Ctrl", "Shift", "Z"], "Studio redo"),
];

const SHORTCUTS_GLOBAL: &[(&[&str], &str)] = &[
    (&["Ctrl", "Alt", "Shift", "L"], "Lights on or off"),
    (&["Ctrl", "Alt", "Shift", "P"], "Next profile"),
    (&["Ctrl", "Alt", "Shift", "A"], "Open Airglow"),
];

pub fn view_shortcuts_modal<'a>(t: DesignTokens, font: iced::Font) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);

    let section = |title: &'static str,
                   rows: &'static [(&'static [&'static str], &'static str)]| {
        let mut col = column![
            container(text(title).size(12).font(med).color(theme::rgb(p.ink_3))).padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 4.0,
                left: 0.0,
            })
        ]
        .spacing(0)
        .width(Length::Fill);
        for (i, (keys, desc)) in rows.iter().enumerate() {
            if i > 0 {
                col = col.push(sheet_rule(t));
            }
            col = col.push(
                container(
                    row![
                        text(*desc)
                            .size(13)
                            .font(font)
                            .color(theme::rgb(p.ink_2))
                            .width(Length::Fill),
                        key_combo(t, keys, font),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding([7, 0])
                .width(Length::Fill),
            );
        }
        col
    };

    let left_col = section("Navigation and window", SHORTCUTS_WINDOW);
    let right_col = column![
        section("Search and Studio", SHORTCUTS_SEARCH),
        section("Anywhere in Windows", SHORTCUTS_GLOBAL),
    ]
    .spacing(20)
    .width(Length::Fill);

    let header = row![
        column![
            text("Keyboard shortcuts")
                .size(20)
                .font(theme::display_semibold(t.design))
                .color(theme::rgb(p.ink)),
            text("Keys that work across Airglow, plus a few that work anywhere in Windows.")
                .size(12.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
        ]
        .spacing(4)
        .width(Length::Fill),
        esc_button(t, Message::ToggleShortcuts),
    ]
    .spacing(12)
    .align_y(Alignment::Start);

    let modal_w = 720.0;
    let face = container(
        column![
            container(header).padding(Padding {
                top: 20.0,
                right: 18.0,
                bottom: 16.0,
                left: 24.0,
            }),
            sheet_rule(t),
            container(row![left_col, right_col].spacing(32)).padding(Padding {
                top: 18.0,
                right: 24.0,
                bottom: 20.0,
                left: 24.0,
            }),
        ]
        .spacing(0),
    )
    .width(Length::Fixed(modal_w))
    .style(sheet_style(t, 16.0));

    let modal_card = mouse_area(float_sheet(face, t, 16.0).width(Length::Fixed(modal_w)))
        .on_press(Message::Noop);

    mouse_area(
        container(
            column![
                Space::new().height(Length::Fixed(92.0)),
                container(modal_card).center_x(Length::Fill),
                Space::new().height(Length::Fill),
            ]
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::ToggleShortcuts)
    .into()
}

/// Elevated control-center panel. Glass: a brighter frosted card so it reads above the page.
fn drawer_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        if !t.glass {
            return theme::drawer_panel_style(t)(theme);
        }
        let lit = theme::mix_color(Color::WHITE, theme::rgb(t.p.brass), 0.25);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, Color { a: 0.12, ..lit })
                    .add_stop(1.0, theme::glass_fill(0.06)),
            ))),
            border: theme::glass_edge(0.17, 18.0),
            text_color: Some(theme::rgb(t.p.ink)),
            ..Default::default()
        }
    }
}

/// Interactive collapsible Control Center / Customize Drawer right on Overview.
pub fn view_customize_drawer<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: iced::Font,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let appr = &app.snapshot.config.appearance;
    let label = |s: &'static str| text(s).size(12).font(med).color(theme::rgb(p.ink_2));

    // Live Accent swatches
    let mut accent_row = row![].spacing(7).align_y(Alignment::Center);
    for (name, rgb) in ACCENT_SWATCHES {
        let selected = appr.accent_override == Some(*rgb);
        let _ = name;
        accent_row = accent_row.push(
            button(Space::new().width(20).height(20))
                .padding(0)
                .width(Length::Fixed(23.0))
                .height(Length::Fixed(23.0))
                .style(theme::swatch_btn(*rgb, selected, t))
                .on_press(Message::SetAccentOverride(Some(*rgb))),
        );
    }
    accent_row = accent_row.push(
        button(text("Default").size(11.5).font(font))
            .padding([4, 10])
            .style(theme::btn_secondary(t, appr.accent_override.is_none()))
            .on_press(Message::SetAccentOverride(None)),
    );

    // UI Scale segmented rail
    let mut scale_rail = row![].spacing(2);
    for &(pct, lbl) in UI_SCALE_PRESETS {
        scale_rail = scale_rail.push(
            button(text(lbl).size(11.5).font(font))
                .padding([4, 9])
                .style(theme::segmented_pill_style(t, appr.ui_scale_pct == pct))
                .on_press(Message::SetUiScalePct(pct)),
        );
    }

    // Rig Style segmented rail
    let mut rig_rail = row![].spacing(2);
    for style in RigStyle::ALL {
        rig_rail = rig_rail.push(
            button(text(style.label()).size(11.5).font(font))
                .padding([4, 9])
                .style(theme::segmented_pill_style(t, appr.rig_style == style))
                .on_press(Message::SetRigStyle(style)),
        );
    }

    // GPU Power Mode segmented rail
    let mut fps_rail = row![].spacing(2);
    for (fps, fps_label) in [(15u8, "15 fps"), (30, "30 fps"), (60, "60 fps")] {
        fps_rail = fps_rail.push(
            button(text(fps_label).size(11.5).font(font))
                .padding([4, 9])
                .style(theme::segmented_pill_style(t, appr.ui_fps_cap == fps))
                .on_press(Message::SetUiFpsCap(fps)),
        );
    }

    // Dashboard Tile Workshop quick actions
    let tile_row = row![
        button(
            row![
                icon_canvas(UiIcon::Customize, theme::rgb(accent_ink(t)), 12.5),
                text(if app.edit_tiles_mode {
                    "Done editing"
                } else {
                    "Edit tiles"
                })
                .size(12)
                .font(med),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .style(theme::btn_secondary(t, app.edit_tiles_mode))
        .on_press(Message::ToggleEditTilesMode),
        button(
            row![
                icon_canvas(UiIcon::Plus, theme::rgb(p.ink_2), 12.0),
                text("Add tile").size(12).font(med),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .style(theme::btn_secondary(t, false))
        .on_press(Message::ToggleAddTileCatalog),
        button(
            row![
                icon_canvas(UiIcon::Expand, theme::rgb(p.ink_2), 12.0),
                text("Theater").size(12).font(font),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 11])
        .style(theme::btn_secondary(t, app.theater_rig))
        .on_press(Message::ToggleTheaterRig),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    // Header pinned sensor chips (the active plate shows the state; no check marks)
    let mut pin_row = row![].spacing(6).align_y(Alignment::Center);
    for (key, pin_label) in [
        ("cpu_temp", "CPU °"),
        ("gpu_temp", "GPU °"),
        ("total_power", "Watts"),
        ("fan_duty", "Fans %"),
        ("ram_load", "RAM %"),
    ] {
        let pinned = appr.is_header_pinned(key);
        pin_row = pin_row.push(
            button(text(pin_label).size(11.5).font(font))
                .padding([4, 10])
                .style(theme::btn_secondary(t, pinned))
                .on_press(Message::ToggleHeaderPin(key.to_string())),
        );
    }

    let toggle = |on: bool, msg: Message, name: &'static str| {
        row![
            pill_toggle(t, on, msg),
            text(name).size(12).font(font).color(theme::rgb(p.ink)),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
    };
    let fill_width = app.snapshot.config.fullscreen_fill_width;
    let toggles_row = row![
        toggle(appr.airflow_lines, Message::ToggleAirflowLines, "Airflow"),
        toggle(
            appr.spinning_fans,
            Message::ToggleSpinningFans,
            "Spinning fans"
        ),
        toggle(appr.ambient_bloom, Message::ToggleAmbientBloom, "Bloom"),
        toggle(
            appr.firefly_particles,
            Message::ToggleFireflyParticles,
            "Motes"
        ),
        toggle(
            appr.overview_stage_animated,
            Message::ToggleOverviewStageAnimation,
            "Lighting canvas animation"
        ),
        toggle(
            appr.compact_density,
            Message::ToggleCompactDensity,
            "Compact"
        ),
        toggle(
            fill_width,
            Message::SetFullscreenFillWidth(!fill_width),
            "Full-bleed width"
        ),
    ]
    .spacing(18)
    .align_y(Alignment::Center)
    .wrap()
    .vertical_spacing(10);

    container(
        column![
            row![
                icon_canvas(UiIcon::Sliders, theme::rgb(accent_ink(t)), 15.0),
                text("Control center")
                    .size(15)
                    .font(theme::display_semibold(t.design))
                    .color(theme::rgb(p.ink)),
                Space::new().width(6),
                text("Changes preview live and save automatically")
                    .size(12)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
                Space::new().width(Length::Fill),
                button(
                    row![
                        icon_canvas(UiIcon::Check, theme::rgb(t.primary_ink), 12.0),
                        text("Done").size(12).font(theme::ui_semibold(t.design)),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([5, 13])
                .style(theme::btn_primary(t))
                .on_press(Message::ToggleCustomizeDrawer),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                column![label("Accent colour"), accent_row]
                    .spacing(8)
                    .width(Length::FillPortion(5)),
                column![
                    label("Interface size"),
                    container(scale_rail)
                        .padding(2)
                        .style(theme::segmented_track_style(t)),
                ]
                .spacing(8)
                .width(Length::FillPortion(4)),
                column![
                    label("Rig style and frame rate"),
                    row![
                        container(rig_rail)
                            .padding(2)
                            .style(theme::segmented_track_style(t)),
                        container(fps_rail)
                            .padding(2)
                            .style(theme::segmented_track_style(t)),
                    ]
                    .spacing(6),
                ]
                .spacing(8)
                .width(Length::FillPortion(5)),
            ]
            .spacing(16)
            .align_y(Alignment::End),
            toggles_row,
            row![
                column![label("Overview tiles"), tile_row]
                    .spacing(8)
                    .width(Length::FillPortion(7)),
                column![label("Sidebar readouts"), pin_row]
                    .spacing(8)
                    .width(Length::FillPortion(5)),
            ]
            .spacing(16),
        ]
        .spacing(16),
    )
    .padding(t.pad(18))
    .width(Length::Fill)
    .style(drawer_style(t))
    .into()
}

/// Floating bottom-right toast (auto-fades after 3.5 s). Glass: a small frosted sheet.
pub fn view_toast_overlay<'a>(
    message: &'a str,
    accent: u32,
    t: DesignTokens,
    _font: iced::Font,
) -> Element<'a, Message> {
    let content = row![
        status_dot(accent, 8.0),
        text(message)
            .size(13)
            .font(if t.glass {
                medium(t)
            } else {
                theme::ui_semibold(t.design)
            })
            .color(theme::rgb(t.p.ink)),
        button(icon_canvas(
            UiIcon::Close,
            theme::rgb(if t.glass { t.p.ink_3 } else { t.p.ink_2 }),
            11.0
        ))
        .padding(6)
        .style(theme::btn_ghost(t, false))
        .on_press(Message::DismissToast),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let pill: Element<'a, Message> = if t.glass {
        float_sheet(
            container(content)
                .padding(Padding {
                    top: 6.0,
                    right: 6.0,
                    bottom: 6.0,
                    left: 16.0,
                })
                .style(sheet_style(t, 14.0)),
            t,
            14.0,
        )
        .into()
    } else {
        theme::shadow_wrap(
            container(content)
                .padding(Padding {
                    top: 5.0,
                    right: 8.0,
                    bottom: 5.0,
                    left: 15.0,
                })
                .style(theme::toast_pill_style(t, accent)),
            t,
            if t.borderless { 12.0 } else { 999.0 },
            iced::Shadow {
                color: iced::Color::from_rgba(
                    0.02,
                    0.01,
                    0.06,
                    if t.p.is_light { 0.18 } else { 0.56 },
                ),
                offset: iced::Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
        )
        .into()
    };

    container(
        column![
            Space::new().height(Length::Fill),
            row![Space::new().width(Length::Fill), pill],
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .padding([20, 24])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::palette_match_score;

    #[test]
    fn palette_matcher_matches_pink_cleanly_without_scattered_noise() {
        assert!(
            palette_match_score("pink", "Accent: Rose Pink", "Accent", "Live accent").is_some()
        );
        assert!(
            palette_match_score("pink", "Look: Firefly Pink", "Look", "Firefly · Living rig")
                .is_some()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Spore",
                "Design",
                "Warm espresso and oyster pink"
            )
            .is_some()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Paper",
                "Design",
                "Daylight paper and dark ink"
            )
            .is_none()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Darkroom",
                "Design",
                "Print-black with amber safelight"
            )
            .is_none()
        );
        assert!(
            palette_match_score(
                "pink",
                "Design: Graphite",
                "Design",
                "Charcoal workshop, warm ivory and brass"
            )
            .is_none()
        );
        assert!(
            palette_match_score("firefly p", "Look: Firefly Pink", "Look", "Firefly").is_some()
        );
        assert!(palette_match_score("125%", "UI Scale: 125% Zoom", "Scale", "HiDPI").is_some());
    }
}
