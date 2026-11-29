//! App shell for every design: a grouped navigation sidebar (Light / Air / Rig) with the
//! profile switcher, search, live readouts and the lights switch. It folds to an icon rail in
//! narrow windows (or when the user pins it), and the rail can "peek" the full sidebar as an
//! overlay without reflowing the page.
//!
//! Aurora (glass) draws a few treatments of its own here: the active destination is a lit
//! frosted pill with a glowing accent bar, Settings sections hang off a fine guide line, and the
//! footer gathers the readouts (Geist Light numerals) and the lights switch into one frosted
//! module. Every other design keeps the theme's shared row, button and well styles.

use std::f32::consts::PI;

use airglow_core::sensors;
use iced::border::Radius;
use iced::font::Weight;
use iced::gradient::Linear;
use iced::widget::{Space, button, column, container, mouse_area, row, stack, text, tooltip};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Gradient, Length, Padding, Radians,
    Shadow, Theme, Vector,
};

use crate::canvas_ambient::{UiIcon, icon_canvas};
use crate::canvas_widgets::BrandMarkCanvas;
use crate::theme::{self, DesignTokens};
use crate::views;
use crate::views_palette::{self, keycap};
use crate::{AirglowApp, Message, SettingsSection, Tab};

/// Full sidebar width (logical px).
pub const SIDEBAR_W: f32 = 224.0;
/// Icon rail width (logical px).
pub const RAIL_W: f32 = 64.0;
/// Below this logical window width the sidebar folds to the rail automatically.
pub const AUTO_RAIL_BELOW: f32 = 1180.0;

/// Corner radius of sidebar rows on glass.
const ROW_R: f32 = 9.0;
/// The caller anchors the profile menu just under the switcher; this opens a small gap.
const MENU_NUDGE: f32 = 4.0;

/// Navigation groups, in sidebar order.
pub const GROUPS: [(&str, &[Tab]); 3] = [
    ("Light", &[Tab::Overview, Tab::Lighting, Tab::Studio]),
    ("Air", &[Tab::Fans, Tab::Automations]),
    ("Rig", &[Tab::Devices, Tab::Settings]),
];

pub fn tab_icon(tab: Tab) -> UiIcon {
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

/// True when the window is too narrow for the full sidebar.
pub fn is_narrow(app: &AirglowApp) -> bool {
    app.window_size.width < AUTO_RAIL_BELOW
}

/// True when the inline sidebar renders as the icon rail.
pub fn rail_mode(app: &AirglowApp) -> bool {
    is_narrow(app) || app.snapshot.config.appearance.sidebar_collapsed
}

fn update_available(app: &AirglowApp) -> bool {
    matches!(
        app.snapshot.update_status,
        airglow_core::updates::UpdateStatus::Available { .. }
            | airglow_core::updates::UpdateStatus::ReadyToRestart { .. }
    )
}

/// Accent ink that reads on the design's ground.
fn accent_ink(t: DesignTokens) -> u32 {
    if t.p.is_light {
        t.p.brass
    } else {
        t.p.brass_hi
    }
}

/// Geist Medium (period face on retro designs).
fn medium(t: DesignTokens) -> Font {
    Font {
        weight: Weight::Medium,
        ..theme::ui_font(t.design)
    }
}

fn font_regular(t: DesignTokens) -> Font {
    theme::ui_font(t.design)
}

/// Splits a formatted reading into its figure and unit ("49°C" -> "49", "°C"; "136 W" -> "136",
/// "W"). Readings without a leading figure ("—") come back whole.
fn split_unit(value: &str) -> (String, String) {
    let cut = value
        .char_indices()
        .find(|&(_, c)| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '−'))
        .map(|(i, _)| i)
        .unwrap_or(value.len());
    if cut == 0 {
        return (value.to_string(), String::new());
    }
    (
        value[..cut].to_string(),
        value[cut..].trim_start().to_string(),
    )
}

fn flat(radius: f32) -> Border {
    Border {
        color: Color::TRANSPARENT,
        width: 0.0,
        radius: Radius::from(radius),
    }
}

fn brand_mark<'a>(t: DesignTokens, size: f32) -> Element<'a, Message> {
    container(
        iced::widget::canvas(BrandMarkCanvas {
            palette: t.p,
            accent_override: t.accent_override,
        })
        .width(Length::Fixed(size))
        .height(Length::Fixed(size)),
    )
    .padding(4)
    .style(theme::brand_badge_style(t))
    .into()
}

fn active_profile(app: &AirglowApp) -> (String, String, [u8; 3]) {
    let cfg = &app.snapshot.config;
    let scene = &app.snapshot.effective_scene;
    match cfg
        .active_preset
        .as_deref()
        .and_then(|pid| cfg.presets.iter().find(|pr| pr.id == pid))
    {
        Some(pr) => (
            pr.name.clone(),
            pr.effect.label().to_string(),
            views::preset_dot_color(pr.effect, pr.params.color),
        ),
        None => (
            scene.effect.label().to_string(),
            "Custom lighting".to_string(),
            views::preset_dot_color(scene.effect, scene.params.color),
        ),
    }
}

fn hint<'a>(
    content: impl Into<Element<'a, Message>>,
    label: &'a str,
    t: DesignTokens,
    font: Font,
) -> Element<'a, Message> {
    tooltip(
        content,
        container(text(label).size(12).font(font).color(theme::rgb(t.p.ink)))
            .padding([5, 9])
            .style(theme::tooltip_style(t)),
        tooltip::Position::Right,
    )
    .gap(10)
    .into()
}

// ---------------------------------------------------------------------------
// Glass styles (Aurora). Each falls back to the shared theme style elsewhere.
// ---------------------------------------------------------------------------

/// Sidebar and rail destination. Glass: a lit frosted pill with a hairline edge when active,
/// a faint haze on hover.
fn nav_row_style(
    t: DesignTokens,
    active: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if !t.glass {
            return theme::sidebar_item_style(t, active)(theme, status);
        }
        let p = t.p;
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let (bg, edge, ink) = if active {
            let a = if pressed {
                0.09
            } else if hovered {
                0.15
            } else {
                0.12
            };
            (
                theme::glass_fill(a),
                Some(if hovered { 0.19 } else { 0.15 }),
                p.ink,
            )
        } else if pressed {
            (theme::glass_shade(0.20), None, p.ink)
        } else if hovered {
            (theme::glass_fill(0.06), None, p.ink)
        } else {
            (Color::TRANSPARENT, None, p.ink_2)
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: theme::rgb(ink),
            border: match edge {
                Some(a) => theme::glass_edge(a, ROW_R),
                None => flat(ROW_R),
            },
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Accent bar on the active destination. Glass gives it a soft glow.
fn nav_bar_style(t: DesignTokens, on: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        if !t.glass {
            return theme::nav_indicator_style(t, on)(theme);
        }
        if !on {
            return container::Style::default();
        }
        let c = theme::rgb(t.p.brass_hi);
        container::Style {
            background: Some(Background::Color(c)),
            border: flat(2.0),
            shadow: Shadow {
                color: Color { a: 0.8, ..c },
                offset: Vector::ZERO,
                blur_radius: 9.0,
            },
            ..Default::default()
        }
    }
}

/// Guide line that Settings sections hang from (glass only).
fn guide_style(t: DesignTokens, on: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let c = if on {
            theme::rgb(t.p.brass_hi)
        } else {
            theme::glass_fill(0.10)
        };
        container::Style {
            background: Some(Background::Color(c)),
            border: flat(1.0),
            shadow: if on {
                Shadow {
                    color: Color { a: 0.6, ..c },
                    offset: Vector::ZERO,
                    blur_radius: 6.0,
                }
            } else {
                Shadow::default()
            },
            ..Default::default()
        }
    }
}

/// Profile switcher plate. Glass: a frosted card that brightens while the menu is open.
fn switcher_style(t: DesignTokens, open: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if !t.glass {
            return theme::btn_secondary(t, open)(theme, status);
        }
        let hovered = matches!(status, button::Status::Hovered);
        let pressed = matches!(status, button::Status::Pressed);
        let (fill, edge) = if pressed {
            (0.05, 0.10)
        } else if open {
            (0.12, 0.22)
        } else if hovered {
            (0.10, 0.19)
        } else {
            (0.07, 0.13)
        };
        button::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(PI))
                    .add_stop(0.0, theme::glass_fill(fill + 0.025))
                    .add_stop(1.0, theme::glass_fill(fill - 0.02)),
            ))),
            text_color: theme::rgb(t.p.ink),
            border: theme::glass_edge(edge, 12.0),
            shadow: Shadow::default(),
            snap: true,
        }
    }
}

/// Frosted footer module holding the readouts and the lights switch (glass only).
fn status_card_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Gradient(Gradient::Linear(
            Linear::new(Radians(PI))
                .add_stop(0.0, theme::glass_fill(0.065))
                .add_stop(1.0, theme::glass_fill(0.035)),
        ))),
        border: theme::glass_edge(0.11, 14.0),
        text_color: Some(theme::rgb(t.p.ink)),
        ..Default::default()
    }
}

/// Hairline inside the footer module.
fn card_rule<'a>(t: DesignTokens) -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(theme::rule_style(t))
        .into()
}

/// Solid backing behind the peeking sidebar so the page never shows through the glass. It
/// carries the drop shadow; `peek_glow_style` paints the backdrop's glow over it.
fn peek_backing_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(theme::rgb(t.p.ground))),
        text_color: Some(theme::rgb(t.p.ink)),
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.02, 0.6),
            offset: Vector::new(10.0, 0.0),
            blur_radius: 40.0,
        },
        ..Default::default()
    }
}

/// The live accent glowing down through the peeking sidebar, echoing the aurora backdrop the
/// inline sidebar sits on.
fn peek_glow_style(t: DesignTokens) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let accent = theme::rgb(t.p.brass);
        let cool = theme::rgb(t.data_secondary);
        container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(5.0 * PI / 6.0))
                    .add_stop(0.0, Color { a: 0.30, ..accent })
                    .add_stop(0.55, Color { a: 0.12, ..accent })
                    .add_stop(1.0, Color { a: 0.08, ..cool }),
            ))),
            ..Default::default()
        }
    }
}

/// Profile avatar: a small tile washed in the profile's colour with a glowing core.
fn profile_avatar<'a>(t: DesignTokens, c: [u8; 3], size: f32) -> Element<'a, Message> {
    let col = Color::from_rgb8(c[0], c[1], c[2]);
    let radius = if t.p.square_corners {
        0.0
    } else {
        (size * 0.32).round()
    };
    let (top, bot) = if t.p.is_light {
        (0.22, 0.10)
    } else {
        (0.30, 0.10)
    };
    let glass = t.glass;
    container(views::color_dot(c, (size * 0.32).round()))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .style(move |_| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                Linear::new(Radians(5.0 * PI / 6.0))
                    .add_stop(0.0, Color { a: top, ..col })
                    .add_stop(1.0, Color { a: bot, ..col }),
            ))),
            border: if glass {
                Border {
                    color: Color {
                        a: 0.34,
                        ..theme::mix_color(col, Color::WHITE, 0.35)
                    },
                    width: 1.0,
                    radius: Radius::from(radius),
                }
            } else {
                flat(radius)
            },
            ..Default::default()
        })
        .into()
}

struct Readout {
    label: &'static str,
    value: String,
    color: u32,
}

fn readouts(app: &AirglowApp, t: DesignTokens) -> Vec<Readout> {
    let p = t.p;
    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let mut out = Vec::new();
    let pins = &app.snapshot.config.appearance.header_pins;
    let pins: Vec<&str> = if pins.is_empty() {
        vec!["cpu_temp", "gpu_temp"]
    } else {
        pins.iter().map(String::as_str).collect()
    };
    for pin in pins {
        match pin {
            "cpu_temp" => out.push(Readout {
                label: "CPU",
                value: sensors::format_temp(s.cpu_temp, unit),
                color: views::thermal_temp_color(s.cpu_temp, t, p.ink),
            }),
            "gpu_temp" => out.push(Readout {
                label: "GPU",
                value: sensors::format_temp(s.gpu_temp, unit),
                color: views::thermal_temp_color(s.gpu_temp, t, p.ink),
            }),
            "total_power" => out.push(Readout {
                label: "Power",
                value: s
                    .total_power_w
                    .map(|v| format!("{v:.0} W"))
                    .unwrap_or_else(|| "—".to_string()),
                color: p.ink,
            }),
            "fan_duty" => out.push(Readout {
                label: "Fans",
                value: format!("{}%", app.snapshot.fan_duty),
                color: p.ink,
            }),
            "ram_load" => out.push(Readout {
                label: "Memory",
                value: format!("{:.0}%", s.ram_load),
                color: p.ink,
            }),
            _ => {}
        }
    }
    out
}

/// Lights switch row: power glyph, state label and the pill toggle.
fn lights_switch<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    padding: Padding,
) -> Element<'a, Message> {
    let p = t.p;
    let on = app.snapshot.effective_scene.on;
    let label_font = if t.glass {
        medium(t)
    } else {
        theme::ui_semibold(t.design)
    };
    button(
        row![
            icon_canvas(
                UiIcon::Power,
                theme::rgb(if on { accent_ink(t) } else { p.ink_3 }),
                15.0,
            ),
            text(if on { "Lights on" } else { "Lights off" })
                .size(13)
                .font(label_font)
                .color(theme::rgb(if on { p.ink } else { p.ink_2 })),
            Space::new().width(Length::Fill),
            views::pill_toggle(t, on, Message::TogglePower),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding(padding)
    .width(Length::Fill)
    .style(theme::btn_ghost(t, false))
    .on_press(Message::TogglePower)
    .into()
}

/// Window tools: mini window, full screen and the interface size cycle.
fn window_tools<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let scale_pct = (app.effective_scale_factor() * 100.0).round() as u16;
    let tool_ink = if t.glass { p.ink_3 } else { p.ink_2 };
    row![
        hint(
            button(icon_canvas(UiIcon::Minimize, theme::rgb(tool_ink), 14.0))
                .padding(7)
                .style(theme::btn_ghost(t, false))
                .on_press(Message::ToggleCompactMode),
            "Mini window (Ctrl+M)",
            t,
            font,
        ),
        hint(
            button(icon_canvas(
                UiIcon::Expand,
                theme::rgb(if app.is_fullscreen {
                    p.brass_hi
                } else {
                    tool_ink
                }),
                14.0,
            ))
            .padding(7)
            .style(theme::btn_ghost(t, app.is_fullscreen))
            .on_press(Message::ToggleFullscreen),
            "Full screen (F11)",
            t,
            font,
        ),
        Space::new().width(Length::Fill),
        hint(
            button(
                text(if app.snapshot.config.appearance.ui_scale_pct == 0 {
                    format!("Auto {scale_pct}%")
                } else {
                    format!("{scale_pct}%")
                })
                .size(11.5)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            )
            .padding([6, 8])
            .style(theme::btn_ghost(t, false))
            .on_press(Message::CycleUiScale),
            "Interface size (Ctrl + / Ctrl -)",
            t,
            font,
        ),
    ]
    .spacing(2)
    .align_y(Alignment::Center)
    .into()
}

/// Glass footer: readouts in Geist Light over the lights switch, in one frosted module.
fn glass_status_module<'a>(app: &'a AirglowApp, t: DesignTokens) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let numeral = theme::numeral_light(t.design);
    let rs = readouts(app, t);
    let mut grid = column![].spacing(10);
    for pair in rs.chunks(2) {
        let mut r = row![].spacing(10);
        for rd in pair {
            // Big light figure with a small quiet unit, like the readings on the page cards.
            let (figure, unit) = split_unit(&rd.value);
            let mut value = row![
                text(figure)
                    .size(22)
                    .font(numeral)
                    .color(theme::rgb(rd.color)),
            ]
            .spacing(2)
            .align_y(Alignment::End);
            if !unit.is_empty() {
                value = value.push(
                    container(
                        text(unit)
                            .size(12)
                            .font(font_regular(t))
                            .color(theme::rgb(p.ink_3)),
                    )
                    .padding(Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 4.0,
                        left: 0.0,
                    }),
                );
            }
            r = r.push(
                column![
                    text(rd.label).size(11).font(med).color(theme::rgb(p.ink_3)),
                    value,
                ]
                .spacing(0)
                .width(Length::Fill),
            );
        }
        if pair.len() == 1 {
            r = r.push(Space::new().width(Length::Fill));
        }
        grid = grid.push(r);
    }

    let mut col = column![].width(Length::Fill);
    if !rs.is_empty() {
        col = col
            .push(container(grid).padding(Padding {
                top: 12.0,
                right: 14.0,
                bottom: 10.0,
                left: 14.0,
            }))
            .push(card_rule(t));
    }
    col = col.push(container(lights_switch(app, t, Padding::from([7, 10]))).padding(4));

    container(col)
        .width(Length::Fill)
        .style(status_card_style(t))
        .into()
}

/// Full sidebar (also used as the narrow-window peek overlay).
pub fn view_sidebar<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let design = t.design;
    let glass = t.glass;
    let semibold = theme::ui_semibold(design);
    let med = medium(t);

    // Brand row + fold button
    let fold_btn = button(icon_canvas(UiIcon::PanelLeft, theme::rgb(p.ink_3), 15.0))
        .padding(6)
        .style(theme::btn_ghost(t, false))
        .on_press(Message::ToggleSidebar);
    let brand = row![
        brand_mark(t, 20.0),
        text("Airglow")
            .size(15)
            .font(semibold)
            .color(theme::rgb(p.ink)),
        Space::new().width(Length::Fill),
        hint(fold_btn, "Fold sidebar (Ctrl+B)", t, font),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    // Profile switcher
    let (prof_name, prof_sub, prof_dot) = active_profile(app);
    let profile_btn = button(
        row![
            profile_avatar(t, prof_dot, 30.0),
            column![
                text(views::truncate_str(&prof_name, 18))
                    .size(13)
                    .font(semibold)
                    .color(theme::rgb(p.ink)),
                text(views::truncate_str(&prof_sub, 22))
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(0)
            .width(Length::Fill),
            icon_canvas(
                if app.profile_menu_open {
                    UiIcon::ChevronUp
                } else {
                    UiIcon::ChevronDown
                },
                theme::rgb(p.ink_3),
                12.0,
            ),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 8.0,
        right: 12.0,
        bottom: 8.0,
        left: 8.0,
    })
    .width(Length::Fill)
    .style(switcher_style(t, app.profile_menu_open))
    .on_press(Message::ToggleProfileMenu);

    let search_btn = button(
        row![
            icon_canvas(UiIcon::Search, theme::rgb(p.ink_3), 14.0),
            text("Search")
                .size(13)
                .font(font)
                .color(theme::rgb(p.ink_3)),
            Space::new().width(Length::Fill),
            keycap(t, "Ctrl K"),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding(Padding {
        top: 6.0,
        right: 6.0,
        bottom: 6.0,
        left: 10.0,
    })
    .width(Length::Fill)
    .style(theme::search_field_btn(t))
    .on_press(Message::ToggleCommandPalette);

    // Navigation groups. Group labels sit on the icon column, quiet and small.
    let mut nav = column![].spacing(2);
    let upd = update_available(app);
    for (gi, (group, tabs)) in GROUPS.iter().enumerate() {
        nav = nav.push(
            container(text(*group).size(11).font(med).color(theme::rgb(p.ink_3))).padding(
                Padding {
                    top: if gi == 0 { 14.0 } else { 18.0 },
                    right: 10.0,
                    bottom: 6.0,
                    left: 16.0,
                },
            ),
        );
        for &tab in tabs.iter() {
            let active = app.tab == tab;
            let icon_col = theme::rgb(if active { accent_ink(t) } else { p.ink_3 });
            let label_font = if !active {
                font
            } else if glass {
                med
            } else {
                semibold
            };
            let mut item = row![
                container(Space::new())
                    .width(Length::Fixed(3.0))
                    .height(Length::Fixed(if glass { 14.0 } else { 16.0 }))
                    .style(nav_bar_style(t, active)),
                icon_canvas(tab_icon(tab), icon_col, 16.0),
                text(tab.label()).size(13.5).font(label_font),
                Space::new().width(Length::Fill),
            ]
            .spacing(9)
            .align_y(Alignment::Center);
            if tab == Tab::Settings && upd {
                item = item.push(views::status_dot(p.brass_hi, 6.0));
            }
            nav = nav.push(
                button(item)
                    .padding(Padding {
                        top: 8.0,
                        right: 10.0,
                        bottom: 8.0,
                        left: 4.0,
                    })
                    .width(Length::Fill)
                    .style(nav_row_style(t, active))
                    .on_press(Message::SelectTab(tab)),
            );

            // Settings sections nest under Settings while it is open.
            if tab == Tab::Settings && active {
                nav = nav.push(settings_sections(app, t, font, upd));
            }
        }
    }

    // Footer: live readouts + lights switch + window tools
    let footer: Element<'a, Message> = if glass {
        column![glass_status_module(app, t), window_tools(app, t, font)]
            .spacing(6)
            .into()
    } else {
        let numeral = theme::numeral_light(design);
        let mut readout_col = column![].spacing(5);
        for r in readouts(app, t) {
            readout_col = readout_col.push(
                row![
                    text(r.label).size(12).font(font).color(theme::rgb(p.ink_3)),
                    Space::new().width(Length::Fill),
                    text(r.value)
                        .size(15)
                        .font(numeral)
                        .color(theme::rgb(r.color)),
                ]
                .align_y(Alignment::Center),
            );
        }
        column![
            container(readout_col).padding([0, 12]),
            lights_switch(app, t, Padding::from([7, 10])),
            window_tools(app, t, font),
        ]
        .spacing(8)
        .into()
    };

    let body = column![
        container(brand).padding(Padding {
            top: 14.0,
            right: 4.0,
            bottom: 14.0,
            left: 8.0,
        }),
        profile_btn,
        Space::new().height(8),
        search_btn,
        theme::styled_scrollable(nav, t).height(Length::Fill),
        Space::new().height(if glass { 10 } else { 0 }),
        footer,
    ]
    .spacing(0)
    .height(Length::Fill);

    container(body)
        .padding(Padding {
            top: 0.0,
            right: 10.0,
            bottom: if glass { 10.0 } else { 12.0 },
            left: 10.0,
        })
        .width(Length::Fixed(SIDEBAR_W))
        .height(Length::Fill)
        .style(theme::sidebar_style(t))
        .into()
}

/// Settings sections under the open Settings destination. Glass hangs them off a guide line
/// on the icon column; other designs keep the indented text rows.
fn settings_sections<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    upd: bool,
) -> Element<'a, Message> {
    let p = t.p;
    let med = medium(t);
    let mut col = column![].spacing(0);
    for sec in SettingsSection::ALL {
        let sec_active = app.settings_section == sec;
        if t.glass {
            let mut label =
                text(sec.short_label())
                    .size(12.5)
                    .font(if sec_active { med } else { font });
            if sec_active {
                label = label.color(theme::rgb(p.ink));
            }
            let mut sec_row =
                row![label, Space::new().width(Length::Fill)].align_y(Alignment::Center);
            if sec == SettingsSection::Updates && upd {
                sec_row = sec_row.push(views::status_dot(p.brass_hi, 6.0));
            }
            // The guide sits on the icon's centre line (x = 26); labels line up with the
            // destination labels above (x = 41).
            let guide_w = if sec_active { 2.0 } else { 1.0 };
            col = col.push(
                row![
                    Space::new().width(Length::Fixed(26.0 - guide_w / 2.0)),
                    container(Space::new())
                        .width(Length::Fixed(guide_w))
                        .height(Length::Fixed(if sec_active { 18.0 } else { 28.0 }))
                        .style(guide_style(t, sec_active)),
                    Space::new().width(Length::Fixed(5.0 - guide_w / 2.0)),
                    button(container(sec_row).center_y(Length::Fixed(28.0)))
                        .padding(Padding {
                            top: 0.0,
                            right: 10.0,
                            bottom: 0.0,
                            left: 10.0,
                        })
                        .width(Length::Fill)
                        .style(theme::sidebar_sub_item_style(t, sec_active))
                        .on_press(Message::SelectSettingsSection(sec)),
                ]
                .align_y(Alignment::Center),
            );
        } else {
            let mut sec_row = row![
                text(sec.short_label()).size(12.5).font(if sec_active {
                    theme::ui_semibold(t.design)
                } else {
                    font
                }),
                Space::new().width(Length::Fill),
            ]
            .align_y(Alignment::Center);
            if sec == SettingsSection::Updates && upd {
                sec_row = sec_row.push(views::status_dot(p.brass_hi, 6.0));
            }
            col = col.push(
                button(sec_row)
                    .padding(Padding {
                        top: 5.0,
                        right: 10.0,
                        bottom: 5.0,
                        left: 41.0,
                    })
                    .width(Length::Fill)
                    .style(theme::sidebar_sub_item_style(t, sec_active))
                    .on_press(Message::SelectSettingsSection(sec)),
            );
        }
    }
    if t.glass {
        container(col)
            .padding(Padding {
                top: 2.0,
                right: 0.0,
                bottom: 4.0,
                left: 0.0,
            })
            .into()
    } else {
        col.spacing(2).into()
    }
}

/// Icon-only rail for narrow windows.
pub fn view_rail<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let p = t.p;
    let glass = t.glass;
    let upd = update_available(app);

    let expand_label = if is_narrow(app) {
        "Show sidebar (Ctrl+B)"
    } else {
        "Unfold sidebar (Ctrl+B)"
    };
    let mark = hint(
        button(brand_mark(t, 20.0))
            .padding(0)
            .style(theme::btn_frameless(t))
            .on_press(Message::ToggleSidebar),
        expand_label,
        t,
        font,
    );

    let (_, _, prof_dot) = active_profile(app);
    let profile = hint(
        button(
            container(profile_avatar(t, prof_dot, 26.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(38.0))
        .padding(0)
        .style(switcher_style(t, app.profile_menu_open))
        .on_press(Message::ToggleProfileMenu),
        "Switch profile",
        t,
        font,
    );

    let search = hint(
        button(
            container(icon_canvas(UiIcon::Search, theme::rgb(p.ink_2), 15.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .width(Length::Fixed(40.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(theme::btn_ghost(t, false))
        .on_press(Message::ToggleCommandPalette),
        "Search (Ctrl+K)",
        t,
        font,
    );

    let mut nav = column![]
        .spacing(4)
        .width(Length::Fill)
        .align_x(Alignment::Center);
    for (gi, (_, tabs)) in GROUPS.iter().enumerate() {
        if gi > 0 {
            nav = nav.push(
                container(
                    container(Space::new())
                        .width(Length::Fixed(20.0))
                        .height(Length::Fixed(1.0))
                        .style(theme::rule_style(t)),
                )
                .padding([if glass { 4 } else { 0 }, 0]),
            );
        }
        for &tab in tabs.iter() {
            let active = app.tab == tab;
            let icon_col = theme::rgb(if active {
                accent_ink(t)
            } else if glass {
                p.ink_3
            } else {
                p.ink_2
            });
            let mut glyph: Element<'a, Message> =
                container(icon_canvas(tab_icon(tab), icon_col, 17.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into();
            if tab == Tab::Settings && upd {
                glyph = stack![
                    glyph,
                    container(views::status_dot(p.brass_hi, 6.0))
                        .align_right(Length::Fill)
                        .padding([5, 6]),
                ]
                .into();
            }
            nav = nav.push(hint(
                button(glyph)
                    .width(Length::Fixed(40.0))
                    .height(Length::Fixed(38.0))
                    .padding(0)
                    .style(nav_row_style(t, active))
                    .on_press(Message::SelectTab(tab)),
                tab.label(),
                t,
                font,
            ));
        }
    }

    let s = &app.snapshot.sensors;
    let unit = app.snapshot.config.settings.temp_unit;
    let cpu = text(sensors::format_temp(s.cpu_temp, unit))
        .size(if glass { 14.0 } else { 12.5 })
        .font(theme::numeral_light(t.design))
        .color(theme::rgb(views::thermal_temp_color(
            s.cpu_temp,
            t,
            if glass { p.ink } else { p.ink_2 },
        )));

    let on = app.snapshot.effective_scene.on;
    let power = hint(
        button(
            container(icon_canvas(
                UiIcon::Power,
                theme::rgb(if on { t.primary_ink } else { p.ink_2 }),
                15.0,
            ))
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        )
        .width(Length::Fixed(36.0))
        .height(Length::Fixed(36.0))
        .padding(0)
        .style(theme::power_circle_btn(t, on))
        .on_press(Message::TogglePower),
        if on {
            "Turn lights off"
        } else {
            "Turn lights on"
        },
        t,
        font,
    );

    let body = column![
        Space::new().height(14),
        mark,
        Space::new().height(14),
        profile,
        Space::new().height(6),
        search,
        Space::new().height(10),
        theme::styled_scrollable(nav, t).height(Length::Fill),
        Space::new().height(6),
        cpu,
        Space::new().height(10),
        power,
    ]
    .spacing(0)
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .height(Length::Fill);

    container(body)
        .padding(Padding {
            top: 0.0,
            right: 0.0,
            bottom: 14.0,
            left: 0.0,
        })
        .width(Length::Fixed(RAIL_W))
        .height(Length::Fill)
        .style(theme::sidebar_style(t))
        .into()
}

/// Floating profile list opened from the sidebar switcher.
pub fn view_profile_menu<'a>(
    app: &'a AirglowApp,
    t: DesignTokens,
    font: Font,
    left: f32,
    top: f32,
) -> Element<'a, Message> {
    let p = t.p;
    let semibold = theme::ui_semibold(t.design);
    let med = medium(t);
    let cfg = &app.snapshot.config;

    let mut list = column![].spacing(2);
    for pr in &cfg.presets {
        let active = cfg.active_preset.as_deref() == Some(pr.id.as_str());
        let mut r = row![
            profile_avatar(t, views::preset_dot_color(pr.effect, pr.params.color), 26.0),
            column![
                text(views::truncate_str(&pr.name, 24))
                    .size(13)
                    .font(if active { med } else { font }),
                text(pr.effect.label())
                    .size(11.5)
                    .font(font)
                    .color(theme::rgb(p.ink_3)),
            ]
            .spacing(0)
            .width(Length::Fill),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        if active {
            r = r.push(icon_canvas(UiIcon::Check, theme::rgb(accent_ink(t)), 13.0));
        }
        list = list.push(
            button(r)
                .padding(Padding {
                    top: 6.0,
                    right: 10.0,
                    bottom: 6.0,
                    left: 6.0,
                })
                .width(Length::Fill)
                .style(nav_row_style(t, active))
                .on_press(Message::ApplyPreset(pr.id.clone())),
        );
    }

    let manage = button(
        row![
            icon_canvas(UiIcon::Sliders, theme::rgb(p.ink_3), 13.0),
            text("Manage profiles").size(12.5).font(font),
        ]
        .spacing(9)
        .align_y(Alignment::Center),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .style(theme::btn_ghost(t, false))
    .on_press(Message::SelectTab(Tab::Lighting));

    let header = row![
        text("Profiles")
            .size(12)
            .font(if t.glass { med } else { semibold })
            .color(theme::rgb(p.ink_3)),
        Space::new().width(Length::Fill),
        text(cfg.presets.len().to_string())
            .size(11)
            .font(theme::mono_font())
            .color(theme::rgb(p.ink_3)),
    ]
    .align_y(Alignment::Center);

    let face = container(
        column![
            container(header).padding(Padding {
                top: 6.0,
                right: 10.0,
                bottom: 2.0,
                left: 10.0,
            }),
            theme::styled_scrollable(list, t).height(Length::Shrink),
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fixed(1.0))
                .style(theme::rule_style(t)),
            manage,
        ]
        .spacing(6),
    )
    .padding(6)
    .width(Length::Fixed(264.0))
    .max_height(520.0)
    .style(views_palette::sheet_style(t, 14.0));
    // Glass floats on a near-opaque base so the sidebar never reads through the menu.
    let card = if t.glass {
        container(face).style(views_palette::sheet_base_style(t, 14.0))
    } else {
        face
    };

    let positioned = container(mouse_area(card).on_press(Message::Noop))
        .padding(Padding {
            top: top + MENU_NUDGE,
            right: 0.0,
            bottom: 0.0,
            left,
        })
        .width(Length::Fill)
        .height(Length::Fill);

    mouse_area(positioned)
        .on_press(Message::CloseProfileMenu)
        .into()
}

/// Narrow-window peek: the full sidebar floats over the page with a scrim.
pub fn view_peek<'a>(app: &'a AirglowApp, t: DesignTokens, font: Font) -> Element<'a, Message> {
    let scrim = mouse_area(
        container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::modal_backdrop_style(t)),
    )
    .on_press(Message::ToggleSidebar);
    let panel: Element<'a, Message> = if t.glass {
        row![
            container(
                container(view_sidebar(app, t, font))
                    .height(Length::Fill)
                    .style(peek_glow_style(t)),
            )
            .height(Length::Fill)
            .style(peek_backing_style(t)),
            container(Space::new())
                .width(Length::Fixed(1.0))
                .height(Length::Fill)
                .style(theme::rule_style(t)),
        ]
        .height(Length::Fill)
        .into()
    } else {
        theme::shadow_wrap(view_sidebar(app, t, font), t, 0.0, theme::modal_shadow(t)).into()
    };
    row![panel, scrim]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[cfg(test)]
mod tests {
    use super::split_unit;

    #[test]
    fn readings_split_into_figure_and_unit() {
        assert_eq!(split_unit("49°C"), ("49".into(), "°C".into()));
        assert_eq!(split_unit("136 W"), ("136".into(), "W".into()));
        assert_eq!(split_unit("45%"), ("45".into(), "%".into()));
        assert_eq!(split_unit("—"), ("—".into(), String::new()));
        assert_eq!(split_unit("72"), ("72".into(), String::new()));
    }
}
