//! An Airglow chapter is a palette for an existing workspace. The shell,
//! commands and editors stay put as the material of the page changes.
use crate::{
    AirglowApp, Message, Tab,
    theme::{self, DesignTokens, mix_hex, rgb},
};
use airglow_core::config::{DesignId, DesignPalette};
use iced::{
    Alignment, Element, Length,
    widget::{Space, button, row, text},
};

mod art;
mod automations;
pub(crate) mod channel;
pub(crate) use automations::recipe;
mod cooling;
mod devices;
mod telemetry;
mod traces;
pub(crate) use devices::devices;
mod reveal;
pub(crate) use art::{figure, mark, wordmark};
pub(crate) use cooling::{Cooling, channel_trace, fan_curve, heat_test};
pub(crate) use telemetry::readings;
pub(crate) use reveal::page;

pub(crate) fn is_wind(p: DesignPalette) -> bool {
    p.is_light && p.ground == DesignId::Chapters.palette().ground
}

/// Show the effect of display settings using the same rig and zones as Lighting.
/// A click on a light takes the user to its existing colour editor.
pub(crate) fn setup_preview(app: &AirglowApp) -> Element<'_, Message> {
    use crate::canvas_stage::{CaseStageCanvas, StageMessage};
    let s = &app.snapshot;
    let a = &s.config.appearance;
    let scene = &s.effective_scene;
    let night = tokens(Tab::Lighting, a.accent_override, a.compact_density);
    let stage = iced::widget::canvas(CaseStageCanvas {
        pc_layout: s.config.pc_layout,
        frames: app.stage_frames(),
        zone_overrides: &scene.zone_overrides,
        palette: night.p,
        accent_override: night.accent_override,
        rig_style: a.rig_style,
        airflow_lines: a.airflow_lines,
        spinning_fans: a.spinning_fans && app.stage_motion(),
        ambient_bloom: a.ambient_bloom,
        lights_on: scene.on,
        show_labels: false,
        arrange_mode: false,
        selected_zone: None,
        active_effect: scene.effect,
        temp_unit: s.config.settings.temp_unit,
        anim_t: if app.stage_motion() { app.anim_t } else { 0.0 },
        fan_duty: s.fan_duty,
        cpu_temp: s.sensors.cpu_temp,
        gpu_temp: s.sensors.gpu_temp,
        ambient_rgb: s.average_rgb,
        eyebrow: None,
        // LED colour is data. The fan and trace animation respect motion preferences above.
        animate_lighting: true,
    })
    .width(Length::FillPortion(2))
    .height(208);
    Element::from(stage).map(|event| match event {
        StageMessage::SelectZone(Some(zone)) => Message::EditZoneLighting(zone),
        _ => Message::Noop,
    })
}

pub(crate) fn tokens(tab: Tab, accent: Option<[u8; 3]>, compact: bool) -> DesignTokens {
    let mut t = DesignTokens::for_appearance(DesignId::Chapters, None, compact);
    let wind = t.p;
    let night = DesignPalette {
        is_light: false,
        ground: 0x100d0f,
        panel: 0x211c20,
        raised: 0x3d3337,
        well: 0x181417,
        line: 0x5c5056,
        ink: 0xfff3e1,
        ink_2: 0xe9d9cf,
        ink_3: 0xc3b3b0,
        brass: 0xffbe94,
        brass_hi: 0xffcfab,
        hot: 0xff9685,
        warm: 0xffc781,
        ok: 0x8be4c0,
        ..wind
    };

    let (p, secondary) = match tab {
        Tab::Overview | Tab::Fans => (wind, 0xb23513),
        Tab::Lighting => (night, 0xb0cbff),
        Tab::Studio => (
            DesignPalette {
                ground: 0x0f1019,
                panel: 0x1d1e2c,
                raised: 0x36374d,
                well: 0x161622,
                line: 0x53546b,
                ink: 0xf6f2ff,
                ink_2: 0xdcd9f1,
                ink_3: 0xb6b6d2,
                brass: 0xb9acff,
                brass_hi: 0xd0c8ff,
                ..night
            },
            0xffb694,
        ),
        Tab::Automations => (
            DesignPalette {
                ground: 0xe2efdf,
                panel: 0xf6faf2,
                raised: 0xd0e3ce,
                well: 0xe5f0e2,
                line: 0x9fbda5,
                ink: 0x103c32,
                ink_2: 0x305447,
                ink_3: 0x426554,
                brass: 0x00614c,
                brass_hi: 0x005143,
                ..wind
            },
            0xa53b16,
        ),
        Tab::Devices => (
            DesignPalette {
                ground: 0xf1e8cc,
                panel: 0xfffae9,
                raised: 0xe5ddbe,
                well: 0xf4eed7,
                line: 0xbab393,
                ink: 0x102e75,
                ink_2: 0x334671,
                ink_3: 0x455475,
                brass: 0x153994,
                brass_hi: 0x102c80,
                hot: 0xa52a0e,
                ..wind
            },
            0xa52a0e,
        ),
        Tab::Settings => (
            DesignPalette {
                ground: 0xf5efe4,
                panel: 0xfffcf5,
                raised: 0xeae0d2,
                well: 0xf4eee4,
                line: 0xc8b7a9,
                ink: 0x251a13,
                ink_2: 0x53463d,
                ink_3: 0x665950,
                brass: 0xb52e11,
                brass_hi: 0x9b240d,
                hot: 0xa51c20,
                ..wind
            },
            0x334c90,
        ),
    };

    t.p = p;
    t.line_soft = mix_hex(p.ground, p.line, 0.63);
    t.appbar_border = t.line_soft;
    t.appbar_left = p.ground;
    t.appbar_mid = mix_hex(p.panel, p.ground, 0.32);
    t.appbar_right = p.ground;
    t.data_primary = p.brass;
    t.data_secondary = secondary;
    t.pink_rose = if p.is_light { 0x962d54 } else { 0xffaccb };
    t.primary_ink = if p.is_light { 0xfffdf7 } else { 0x100f16 };
    if let Some(color) = accent {
        t.accent_override = Some(color);
        t.p.brass = theme::rgb_arr_to_hex(color);
        // Keep the user's swatch on solid controls. Text needs to hold up on
        // both paper and the dark lighting / studio backgrounds.
        t.p.brass_hi = text_accent(t.p.brass, p);
        t.primary_ink = theme::readable_ink_for_rgb(color, false);
    }
    t
}

fn text_accent(hex: u32, p: DesignPalette) -> u32 {
    for step in 0..=10 {
        let c = mix_hex(hex, p.ink, step as f32 * 0.1);
        if [p.raised, p.panel, p.ground, p.well]
            .iter()
            .all(|bg| contrast(c, *bg) >= 4.5)
        {
            return c;
        }
    }
    p.ink
}

fn contrast(fg: u32, bg: u32) -> f32 {
    fn luma(hex: u32) -> f32 {
        let [r, g, b] = theme::hex_to_rgb_arr(hex).map(|v| {
            let channel = f32::from(v) / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    let (a, b) = (luma(fg), luma(bg));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// A persistent safety label that leaves the viewport to the instruments.
pub(crate) fn preview_line(app: &AirglowApp, t: DesignTokens) -> Element<'static, Message> {
    let narrow = app.window_size.width < 620.0;
    let label = if narrow {
        "Hardware off"
    } else if app.snapshot.sensors.is_simulated() {
        "Sample temperatures  /  Hardware off  /  Local profile"
    } else {
        "Hardware off  /  Local profile"
    };
    row![
        text("Preview")
            .size(12)
            .font(theme::ui_semibold(t.design))
            .color(rgb(t.p.brass_hi)),
        text(label).size(12).color(rgb(t.p.ink_2)),
        Space::new().width(Length::Fill),
        button(text("Exit preview").size(12))
            .padding([4, 6])
            .style(theme::btn_frameless(t))
            .on_press(Message::QuitApp),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn danger_text_and_icons_have_contrast_in_all_states() {
        use iced::widget::button::Status;
        let hex = |color: iced::Color| {
            theme::rgb_arr_to_hex([color.r, color.g, color.b].map(|v| (v * 255.0).round() as u8))
        };
        for tab in Tab::ALL {
            let t = tokens(tab, None, false);
            for state in [Status::Active, Status::Hovered, Status::Pressed] {
                let style = theme::btn_danger(t)(&iced::Theme::Light, state);
                let Some(iced::Background::Color(bg)) = style.background else {
                    panic!("Expected an opaque chapter control");
                };
                assert_eq!(style.text_color, theme::danger_ink(t));
                let ratio = contrast(hex(style.text_color), hex(bg));
                println!("{tab:?} {state:?} {ratio:.2}");
                assert!(ratio >= 4.5, "{tab:?} {state:?} {ratio:.2}");
            }
        }
    }

    #[test]
    fn text_remains_readable_in_each_world() {
        for tab in Tab::ALL {
            for accent in [
                None,
                Some([253, 243, 216]),
                Some([1, 5, 21]),
                Some([241, 69, 39]),
            ] {
                let t = tokens(tab, accent, false);
                for bg in [t.p.panel, t.p.ground, t.p.raised, t.p.well] {
                    for fg in [t.p.ink, t.p.ink_2, t.p.brass_hi] {
                        assert!(contrast(fg, bg) >= 4.5, "{tab:?} {fg:06x} on {bg:06x}");
                    }
                }
            }
        }
    }
}
